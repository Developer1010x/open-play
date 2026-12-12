//! Showing the screen in a web browser, for boards and TVs on which no app can be
//! installed.
//!
//! The sender runs a small HTTPS server (`openplay-signaling::WebServer`). The
//! board opens its address, and the page in the browser is the receiver.
//!
//! Access has the same two gates as an OpenPlay receiver. First the person at
//! this computer presses Allow, naming the address which is asking. Then a
//! 6-digit code is shown here and typed into the browser, one try for each Allow.
//! Nothing is accepted by timeout.
//!
//! What this does not give: the browser cannot check this computer's certificate,
//! because it is self-made, so someone who controls the network could stand in the
//! middle and read the code. The gates stop a stranger from just opening the
//! address. They do not stop an attacker who sits on the network path.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Context as _;
use openplay_capture::CaptureSession;
use openplay_crypto::pairing;
use openplay_crypto::CertificateManager;
use openplay_pipeline::{
    system_audio_source, EncoderType, Role, SenderPipeline, StreamCounters, WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{SessionEndReason, SignalingMessage};
use openplay_signaling::{WebConnection, WebServer};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::casting::{
    drive_session, make_capture_config, select_encoder, CastSettings, SessionOutcome, StatsMeter,
};
use crate::control::CastControl;

/// The first port we try. The next ones are used if it is taken.
pub const FIRST_PORT: u16 = 7380;
const PORT_TRIES: u16 = 10;

/// How long a browser may wait for Allow. After this it is refused, never let in.
const ASK_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long the browser may take to type the code.
const CODE_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// What the gate reads when a browser arrives, and the cast uses once it is in.
#[derive(Clone)]
pub struct Options {
    pub settings: CastSettings,
    pub limit: Option<Duration>,
    /// Browsers which can still be let in before the screen limit.
    pub room: usize,
}

/// A cast which a browser started. The window adds it to its list.
pub struct NewCast {
    pub name: String,
    pub control: CastControl,
    pub status: std_mpsc::Receiver<String>,
}

/// What the window shows for a browser which is being let in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    None,
    Asking { id: u64, peer: IpAddr },
    Code { id: u64, peer: IpAddr, code: String },
}

enum Slot {
    Idle,
    Asking {
        id: u64,
        peer: IpAddr,
        decision: Option<bool>,
    },
    Code {
        id: u64,
        peer: IpAddr,
        code: String,
    },
}

impl Slot {
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        matches!(self, Slot::Idle)
    }
}

/// Only one browser is asked about at a time. The person deciding has only the
/// address on the screen, and it must not change under their finger.
struct Shared {
    slot: Mutex<Slot>,
    options: Mutex<Options>,
    next_id: AtomicU64,
    stopped: AtomicBool,
    name: String,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Clears the prompt when the browser's turn ends, however it ends.
struct SlotGuard<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        let mut slot = self.shared.slot();
        let mine = match &*slot {
            Slot::Asking { id, .. } | Slot::Code { id, .. } => *id == self.id,
            Slot::Idle => false,
        };
        if mine {
            *slot = Slot::Idle;
        }
    }
}

/// The running browser server.
pub struct WebShare {
    shared: Arc<Shared>,
    url: String,
    new_casts: std_mpsc::Receiver<NewCast>,
    task: tokio::task::JoinHandle<()>,
}

impl WebShare {
    /// Starts serving. Call it from outside the runtime, such as the UI thread.
    pub fn start(runtime: &Handle, name: String, options: Options) -> anyhow::Result<Self> {
        let certs = CertificateManager::load_or_generate(&openplay_common::data_dir().join("web"))
            .context("Could not load or make the certificate for the browser page")?;
        let tls = certs.server_config()?;

        let server = runtime.block_on(async {
            let mut last = None;
            for port in FIRST_PORT..FIRST_PORT + PORT_TRIES {
                // `[::]` takes IPv4 too on most systems, so try it first.
                for ip in [IpAddr::from([0u16; 8]), IpAddr::from([0u8; 4])] {
                    match WebServer::bind(SocketAddr::new(ip, port), Arc::clone(&tls)).await {
                        Ok(server) => return Ok(server),
                        Err(e) => last = Some(e),
                    }
                }
            }
            Err(last.unwrap_or_else(|| anyhow::anyhow!("no port")))
        })?;
        let port = server.local_addr().map_or(FIRST_PORT, |a| a.port());
        let host = local_address().map_or_else(|| "this-computer".to_string(), |ip| ip.to_string());

        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::Idle),
            options: Mutex::new(options),
            next_id: AtomicU64::new(1),
            stopped: AtomicBool::new(false),
            name,
        });
        let (launched, new_casts) = std_mpsc::channel();
        let (connections, mut arrivals) = mpsc::channel::<WebConnection>(8);

        let handle = runtime.clone();
        let gate_shared = Arc::clone(&shared);
        let task = runtime.spawn(async move {
            tokio::spawn(async move {
                if let Err(e) = server.run(connections).await {
                    warn!("Browser server stopped: {e}");
                }
            });
            while let Some(connection) = arrivals.recv().await {
                let shared = Arc::clone(&gate_shared);
                let launched = launched.clone();
                let handle = handle.clone();
                let launcher: Launcher = Arc::new(move |connection, options| {
                    launch(&handle, &launched, connection, options);
                });
                tokio::spawn(admit(connection, shared, launcher));
            }
        });

        info!(%host, port, "Browser sharing started");
        Ok(Self {
            shared,
            url: format!("https://{host}:{port}"),
            new_casts,
            task,
        })
    }

    /// The address to open on the board.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn prompt(&self) -> Prompt {
        match &*self.shared.slot() {
            Slot::Idle => Prompt::None,
            Slot::Asking { id, peer, .. } => Prompt::Asking {
                id: *id,
                peer: *peer,
            },
            Slot::Code { id, peer, code } => Prompt::Code {
                id: *id,
                peer: *peer,
                code: code.clone(),
            },
        }
    }

    /// Answers the prompt for browser `id`. An answer for an earlier browser, which
    /// has since gone, does nothing.
    pub fn decide(&self, id: u64, allow: bool) {
        if let Slot::Asking {
            id: asking,
            decision,
            ..
        } = &mut *self.shared.slot()
        {
            if *asking == id {
                *decision = Some(allow);
            }
        }
    }

    pub fn set_options(&self, options: Options) {
        *self
            .shared
            .options
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = options;
    }

    /// Casts which browsers started since the last call.
    pub fn take_new_casts(&self) -> Vec<NewCast> {
        self.new_casts.try_iter().collect()
    }
}

impl Drop for WebShare {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        self.task.abort();
    }
}

type Launcher = Arc<dyn Fn(WebConnection, Options) + Send + Sync>;

/// Messages to the page. The page is in `openplay-signaling/src/viewer.html`.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "lowercase")]
enum ToBrowser {
    Hello { name: String },
    Wait,
    Code,
    Wrong,
    Denied,
    Busy,
    Offer { sdp: String },
    Ice { candidate: String, mline: u32 },
    End,
}

/// Messages from the page.
#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum FromBrowser {
    Code {
        code: String,
    },
    Answer {
        sdp: String,
    },
    Ice {
        candidate: String,
        #[serde(default)]
        mline: u32,
    },
    Bye,
}

async fn tell(connection: &WebConnection, message: ToBrowser) {
    if let Ok(text) = serde_json::to_string(&message) {
        let _ = connection.outgoing.send(text).await;
    }
}

/// Lets one browser through Allow and the code, then starts its cast.
async fn admit(mut connection: WebConnection, shared: Arc<Shared>, launcher: Launcher) {
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    let peer = connection.peer.ip();
    tell(
        &connection,
        ToBrowser::Hello {
            name: shared.name.clone(),
        },
    )
    .await;

    let admitted = {
        let mut slot = shared.slot();
        let room = shared
            .options
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .room;
        let free = matches!(*slot, Slot::Idle) && room > 0;
        if free {
            *slot = Slot::Asking {
                id,
                peer,
                decision: None,
            };
        }
        free
    };
    if !admitted {
        warn!(%peer, "Browser refused: busy");
        tell(&connection, ToBrowser::Busy).await;
        return;
    }
    let guard = SlotGuard {
        shared: &shared,
        id,
    };
    info!(%peer, "A browser wants to see the screen — waiting for Allow");
    tell(&connection, ToBrowser::Wait).await;

    // Gate one: a person presses Allow.
    let waited = tokio::time::Instant::now();
    let allowed = loop {
        if shared.stopped.load(Ordering::Relaxed) || waited.elapsed() > ASK_TIMEOUT {
            break false;
        }
        if let Slot::Asking {
            decision: Some(decision),
            ..
        } = &*shared.slot()
        {
            break *decision;
        }
        tokio::select! {
            // The browser went away. Nothing more to ask.
            message = connection.incoming.recv() => if message.is_none() { return },
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    };
    if !allowed {
        info!(%peer, "Browser not allowed");
        tell(&connection, ToBrowser::Denied).await;
        return;
    }

    // Gate two: the code shown here is typed in the browser. One try.
    let code = pairing::generate_code();
    *shared.slot() = Slot::Code {
        id,
        peer,
        code: code.clone(),
    };
    tell(&connection, ToBrowser::Code).await;

    let given = tokio::time::timeout(CODE_TIMEOUT, async {
        while let Some(text) = connection.incoming.recv().await {
            if let Ok(FromBrowser::Code { code }) = serde_json::from_str(&text) {
                return Some(code);
            }
        }
        None
    })
    .await;
    let Ok(Some(given)) = given else {
        info!(%peer, "Browser gave no code");
        tell(&connection, ToBrowser::Denied).await;
        return;
    };
    if !same_code(code.as_bytes(), given.as_bytes()) {
        warn!(%peer, "Browser gave the wrong code");
        tell(&connection, ToBrowser::Wrong).await;
        return;
    }

    drop(guard);
    let options = shared
        .options
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    info!(%peer, "Browser let in");
    launcher(connection, options);
}

/// Compares without stopping at the first difference.
fn same_code(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |bits, (x, y)| bits | (x ^ y)) == 0
}

/// Starts the cast on its own thread and tells the window about it.
fn launch(
    runtime: &Handle,
    launched: &std_mpsc::Sender<NewCast>,
    connection: WebConnection,
    options: Options,
) {
    let control = CastControl::new(options.limit);
    let (status_tx, status) = std_mpsc::channel::<String>();
    let name = format!("Browser {}", connection.peer.ip());
    if launched
        .send(NewCast {
            name,
            control: control.clone(),
            status,
        })
        .is_err()
    {
        return;
    }
    let status = move |message: &str| {
        let _ = status_tx.send(message.to_string());
    };
    let runtime = runtime.clone();
    std::thread::spawn(move || {
        let settings = options.settings;
        runtime.block_on(run_session(
            connection,
            control,
            status,
            start_media(&settings),
        ));
    });
}

/// Everything the cast keeps alive. Dropping it stops the pipeline.
struct Media {
    peer: WebRtcPeer,
    events: mpsc::UnboundedReceiver<WebRtcEvent>,
    counters: Arc<StreamCounters>,
    encoder: &'static str,
    _hold: Box<dyn std::any::Any>,
}

struct PipelineGuard {
    pipeline: SenderPipeline,
    /// The screen capture, which must outlive the pipeline.
    _keep: Box<dyn std::any::Any>,
}

impl Drop for PipelineGuard {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.stop() {
            warn!(%e, "Could not stop the browser pipeline");
        }
    }
}

/// Takes the screen, with whatever the portal asks of the person, and starts the
/// browser pipeline on it.
async fn start_media(settings: &CastSettings) -> anyhow::Result<Media> {
    let capture = CaptureSession::start().await?;
    let mut config = make_capture_config(&capture, settings.framerate);
    config.crop = settings.crop;
    config.max_height = settings.max_height;

    let encoder = select_encoder(settings.force_sw_encode);
    // Browsers cannot all decode High profile, so ask for the plain one.
    let pipeline = SenderPipeline::new_with_profile(&config, encoder, settings.bitrate_kbps, true)?;
    play(pipeline, encoder, settings, Box::new(capture))
}

/// Adds sound if wanted, and starts `pipeline` so that it makes the offer.
fn play(
    pipeline: SenderPipeline,
    encoder: EncoderType,
    settings: &CastSettings,
    keep: Box<dyn std::any::Any>,
) -> anyhow::Result<Media> {
    if settings.share_audio {
        pipeline.add_audio(system_audio_source()?)?;
    }
    if let Err(e) = pipeline.setup_bus_watch(openplay_pipeline::log_bus_message) {
        warn!(%e, "Could not watch the browser pipeline bus");
    }

    let (events_tx, events) = mpsc::unbounded_channel();
    let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, events_tx);
    // Playing makes webrtcbin ask for negotiation, which gives the offer.
    pipeline.start()?;

    Ok(Media {
        peer,
        events,
        counters: pipeline.counters(),
        encoder: encoder.label(),
        _hold: Box::new(PipelineGuard {
            pipeline,
            _keep: keep,
        }),
    })
}

/// Runs the cast of one browser, with the media made by `media`.
async fn run_session(
    connection: WebConnection,
    control: CastControl,
    status: impl Fn(&str),
    media: impl std::future::Future<Output = anyhow::Result<Media>>,
) {
    status("Starting screen capture...");
    let media = match media.await {
        Ok(media) => media,
        Err(e) => {
            warn!(%e, "Could not start the browser cast");
            tell(&connection, ToBrowser::End).await;
            status(&format!("Casting failed: {e}"));
            return;
        }
    };

    let outcome = serve_media(connection, media, &control, &status).await;
    control.set_stats(None);
    match outcome {
        Ok(SessionOutcome::Ended | SessionOutcome::NotStarted(_)) => status("Casting ended"),
        Ok(SessionOutcome::Lost(reason)) => status(&format!("Casting ended: {reason}")),
        Err(e) if e.to_string().contains("stopped by user") => status("Casting stopped"),
        Err(e) => status(&format!("Casting failed: {e}")),
    }
}

/// Carries SDP and ICE between the page and the pipeline till the cast ends.
async fn serve_media(
    connection: WebConnection,
    mut media: Media,
    control: &CastControl,
    status: &impl Fn(&str),
) -> anyhow::Result<SessionOutcome> {
    let WebConnection {
        outgoing,
        mut incoming,
        ..
    } = connection;

    // The cast logic of OpenPlay receivers speaks `SignalingMessage`, so the page's
    // messages are translated to it and back.
    let (to_session, mut from_browser) = mpsc::channel::<SignalingMessage>(32);
    let (to_browser, mut from_session) = mpsc::channel::<SignalingMessage>(32);

    let reader = tokio::spawn(async move {
        while let Some(text) = incoming.recv().await {
            if let Some(message) = message_from_browser(&text) {
                if to_session.send(message).await.is_err() {
                    return;
                }
            }
        }
        // The browser has gone, which ends the cast.
        let _ = to_session
            .send(SignalingMessage::SessionEnd {
                reason: SessionEndReason::UserStopped,
            })
            .await;
    });
    let writer = tokio::spawn(async move {
        while let Some(message) = from_session.recv().await {
            if let Some(text) = message_to_browser(&message) {
                if outgoing.send(text).await.is_err() {
                    return;
                }
            }
        }
    });

    let (status_tx, mut status_rx) = mpsc::unbounded_channel::<&'static str>();
    let mut meter = StatsMeter::new(Arc::clone(&media.counters), media.encoder);
    let drive = async {
        let status_tx = status_tx;
        drive_session(
            &media.peer,
            &to_browser,
            &mut from_browser,
            &mut media.events,
            &mut meter,
            control,
            &status_tx,
        )
        .await
    };
    let forward = async {
        while let Some(message) = status_rx.recv().await {
            status(message);
        }
    };
    let (outcome, ()) = tokio::join!(drive, forward);

    // Tell the page, and give the writer a moment to send it.
    let _ = to_browser
        .send(SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        })
        .await;
    drop(to_browser);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
    reader.abort();
    outcome
}

/// Turns a message of the page into the one which the cast logic reads.
fn message_from_browser(text: &str) -> Option<SignalingMessage> {
    let message = match serde_json::from_str::<FromBrowser>(text).ok()? {
        FromBrowser::Answer { sdp } => SignalingMessage::SdpAnswer { sdp },
        FromBrowser::Ice { candidate, mline } => {
            // Browsers hide their address behind a name ending in `.local`, which
            // GStreamer cannot look up. The browser's real address is learned from
            // its connectivity checks, so this candidate is not needed.
            if candidate
                .split_whitespace()
                .nth(4)
                .is_some_and(|host| host.ends_with(".local"))
            {
                return None;
            }
            SignalingMessage::IceCandidate {
                candidate,
                sdp_mid: None,
                sdp_mline_index: Some(mline),
            }
        }
        FromBrowser::Bye => SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        },
        FromBrowser::Code { .. } => return None,
    };
    message.validate().ok()?;
    Some(message)
}

fn message_to_browser(message: &SignalingMessage) -> Option<String> {
    let page = match message {
        SignalingMessage::SdpOffer { sdp } => ToBrowser::Offer { sdp: sdp.clone() },
        SignalingMessage::IceCandidate {
            candidate,
            sdp_mline_index,
            ..
        } => ToBrowser::Ice {
            candidate: candidate.clone(),
            mline: sdp_mline_index.unwrap_or(0),
        },
        SignalingMessage::SessionEnd { .. } => ToBrowser::End,
        // The page has no use for the others (our pings, end of candidates).
        _ => return None,
    };
    serde_json::to_string(&page).ok()
}

/// This computer's address on the network. Connecting a UDP socket sends nothing,
/// it only makes the system choose the outgoing interface.
fn local_address() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(room: usize) -> Options {
        Options {
            settings: CastSettings {
                bitrate_kbps: 1000,
                framerate: 30,
                force_sw_encode: true,
                display_name: "Test".to_string(),
                share_audio: false,
                crop: Default::default(),
                max_height: None,
            },
            limit: None,
            room,
        }
    }

    fn shared(room: usize) -> Arc<Shared> {
        Arc::new(Shared {
            slot: Mutex::new(Slot::Idle),
            options: Mutex::new(options(room)),
            next_id: AtomicU64::new(1),
            stopped: AtomicBool::new(false),
            name: "Test PC".to_string(),
        })
    }

    /// A browser, as the gate sees it. `page` is what the real page would hold.
    struct Page {
        to_gate: mpsc::Sender<String>,
        from_gate: mpsc::Receiver<String>,
    }

    impl Page {
        fn new() -> (Self, WebConnection) {
            let (to_gate, incoming) = mpsc::channel(8);
            let (outgoing, from_gate) = mpsc::channel(8);
            let connection = WebConnection {
                peer: "192.168.1.20:5000".parse().unwrap(),
                outgoing,
                incoming,
            };
            (Self { to_gate, from_gate }, connection)
        }

        async fn next(&mut self) -> serde_json::Value {
            let text = tokio::time::timeout(Duration::from_secs(5), self.from_gate.recv())
                .await
                .expect("the gate answered")
                .expect("the gate is still there");
            serde_json::from_str(&text).unwrap()
        }

        async fn say(&self, text: &str) {
            self.to_gate.send(text.to_string()).await.unwrap();
        }
    }

    fn launcher() -> (Launcher, Arc<Mutex<u32>>) {
        let count = Arc::new(Mutex::new(0));
        let seen = Arc::clone(&count);
        let launcher: Launcher = Arc::new(move |_, _| *seen.lock().unwrap() += 1);
        (launcher, count)
    }

    async fn until_prompt(shared: &Shared) -> (u64, Option<String>) {
        for _ in 0..100 {
            match &*shared.slot() {
                Slot::Asking { id, .. } => return (*id, None),
                Slot::Code { id, code, .. } => return (*id, Some(code.clone())),
                Slot::Idle => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no prompt appeared");
    }

    fn answer(shared: &Shared, id: u64, allow: bool) {
        assert!(decide_for_test(shared, id, allow));
    }

    async fn wait_for_code(shared: &Shared) -> String {
        for _ in 0..100 {
            if let Slot::Code { code, .. } = &*shared.slot() {
                return code.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no code appeared");
    }

    #[tokio::test]
    async fn allow_then_the_right_code_starts_the_cast() {
        let shared = shared(3);
        let (mut page, connection) = Page::new();
        let (launcher, count) = launcher();
        let gate = tokio::spawn(admit(connection, Arc::clone(&shared), launcher));

        assert_eq!(page.next().await["t"], "hello");
        assert_eq!(page.next().await["t"], "wait");
        let (id, _) = until_prompt(&shared).await;
        answer(&shared, id, true);
        assert_eq!(page.next().await["t"], "code");

        let code = wait_for_code(&shared).await;
        assert_eq!(code.len(), 6);
        page.say(&format!(r#"{{"t":"code","code":"{code}"}}"#))
            .await;
        gate.await.unwrap();

        assert_eq!(*count.lock().unwrap(), 1);
        assert!(shared.slot().is_idle());
    }

    #[tokio::test]
    async fn a_wrong_code_gets_one_try_only() {
        let shared = shared(3);
        let (mut page, connection) = Page::new();
        let (launcher, count) = launcher();
        let gate = tokio::spawn(admit(connection, Arc::clone(&shared), launcher));

        page.next().await;
        page.next().await;
        let (id, _) = until_prompt(&shared).await;
        answer(&shared, id, true);
        assert_eq!(page.next().await["t"], "code");
        let code = wait_for_code(&shared).await;
        let wrong = if code == "000000" { "111111" } else { "000000" };
        page.say(&format!(r#"{{"t":"code","code":"{wrong}"}}"#))
            .await;

        assert_eq!(page.next().await["t"], "wrong");
        gate.await.unwrap();
        assert_eq!(*count.lock().unwrap(), 0);
        assert!(shared.slot().is_idle());
    }

    #[tokio::test]
    async fn deny_refuses_and_clears_the_prompt() {
        let shared = shared(3);
        let (mut page, connection) = Page::new();
        let (launcher, count) = launcher();
        let gate = tokio::spawn(admit(connection, Arc::clone(&shared), launcher));

        page.next().await;
        page.next().await;
        let (id, _) = until_prompt(&shared).await;
        answer(&shared, id, false);
        assert_eq!(page.next().await["t"], "denied");
        gate.await.unwrap();
        assert_eq!(*count.lock().unwrap(), 0);
        assert!(shared.slot().is_idle());
    }

    #[tokio::test]
    async fn a_second_browser_cannot_take_the_prompt() {
        let shared = shared(3);
        let (mut first, connection) = Page::new();
        let (launcher, _) = launcher();
        let gate = tokio::spawn(admit(
            connection,
            Arc::clone(&shared),
            Arc::clone(&launcher),
        ));
        first.next().await;
        first.next().await;
        let (id, _) = until_prompt(&shared).await;

        let (mut second, connection) = Page::new();
        admit(connection, Arc::clone(&shared), launcher).await;
        assert_eq!(second.next().await["t"], "hello");
        assert_eq!(second.next().await["t"], "busy");
        // The first one's prompt is still there.
        assert!(matches!(&*shared.slot(), Slot::Asking { id: asking, .. } if *asking == id));

        gate.abort();
    }

    #[tokio::test]
    async fn no_room_means_busy() {
        let shared = shared(0);
        let (mut page, connection) = Page::new();
        let (launcher, _) = launcher();
        admit(connection, Arc::clone(&shared), launcher).await;
        assert_eq!(page.next().await["t"], "hello");
        assert_eq!(page.next().await["t"], "busy");
        assert!(shared.slot().is_idle());
    }

    #[tokio::test]
    async fn a_browser_which_leaves_takes_its_prompt_away() {
        let shared = shared(3);
        let (mut page, connection) = Page::new();
        let (launcher, _) = launcher();
        let gate = tokio::spawn(admit(connection, Arc::clone(&shared), launcher));
        page.next().await;
        page.next().await;
        until_prompt(&shared).await;

        drop(page);
        tokio::time::timeout(Duration::from_secs(5), gate)
            .await
            .expect("the gate noticed")
            .unwrap();
        assert!(shared.slot().is_idle());
    }

    #[test]
    fn the_answer_to_an_old_prompt_does_nothing() {
        let shared = shared(3);
        *shared.slot() = Slot::Asking {
            id: 7,
            peer: "192.168.1.20".parse().unwrap(),
            decision: None,
        };
        assert!(
            !decide_for_test(&shared, 6, true),
            "a different browser's answer was taken"
        );
        assert!(decide_for_test(&shared, 7, true));
    }

    fn decide_for_test(shared: &Shared, id: u64, allow: bool) -> bool {
        match &mut *shared.slot() {
            Slot::Asking {
                id: asking,
                decision,
                ..
            } if *asking == id => {
                *decision = Some(allow);
                true
            }
            _ => false,
        }
    }

    #[test]
    fn codes_compare_exactly() {
        assert!(same_code(b"123456", b"123456"));
        assert!(!same_code(b"123456", b"123457"));
        assert!(!same_code(b"123456", b"12345"));
        assert!(!same_code(b"123456", b""));
    }

    #[test]
    fn page_messages_become_cast_messages_and_back() {
        let answer = message_from_browser(r#"{"t":"answer","sdp":"v=0"}"#);
        assert!(matches!(answer, Some(SignalingMessage::SdpAnswer { .. })));

        let ice = message_from_browser(
            r#"{"t":"ice","candidate":"candidate:1 1 udp 2122260223 192.168.1.9 5000 typ host","mline":0}"#,
        );
        assert!(matches!(ice, Some(SignalingMessage::IceCandidate { .. })));

        assert!(matches!(
            message_from_browser(r#"{"t":"bye"}"#),
            Some(SignalingMessage::SessionEnd { .. })
        ));

        let offer = message_to_browser(&SignalingMessage::SdpOffer { sdp: "v=0".into() });
        assert_eq!(offer.as_deref(), Some(r#"{"t":"offer","sdp":"v=0"}"#));
        assert_eq!(
            message_to_browser(&SignalingMessage::Ping { timestamp_ms: 1 }),
            None
        );
    }

    #[test]
    fn rubbish_from_the_page_is_ignored() {
        for text in [
            "",
            "{}",
            "[]",
            r#"{"t":"nope"}"#,
            r#"{"t":"answer"}"#,
            "\u{0}",
        ] {
            assert!(message_from_browser(text).is_none(), "{text:?}");
        }
        // A code is only meaningful to the gate, never to the cast.
        assert!(message_from_browser(r#"{"t":"code","code":"123456"}"#).is_none());
    }

    #[test]
    fn hidden_addresses_of_the_browser_are_left_out() {
        let hidden = r#"{"t":"ice","candidate":"candidate:1 1 udp 2113937151 8f3a-77.local 5000 typ host","mline":0}"#;
        assert!(message_from_browser(hidden).is_none());
    }

    /// End to end with a real browser: Chrome opens the page, the test presses
    /// Allow and types the code, and the page has to play the video.
    ///
    /// Everything is the real thing except the picture, which is a test pattern
    /// put through the real browser pipeline. The screen cannot be used, because
    /// the desktop asks a person to approve it.
    ///
    /// Needs Chrome and Node: `cargo test -p openplay-sender chrome_plays --
    /// --ignored --nocapture`
    #[test]
    #[ignore = "needs Chrome and Node"]
    fn chrome_plays_the_stream() {
        use openplay_pipeline::CaptureConfig;
        use std::process::Command;
        use std::time::Instant;

        openplay_common::init_logging();
        openplay_pipeline::init().expect("GStreamer");
        let runtime = tokio::runtime::Runtime::new().unwrap();

        let certs = CertificateManager::generate().unwrap();
        let server = runtime
            .block_on(WebServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                certs.server_config().unwrap(),
            ))
            .unwrap();
        let url = format!("https://127.0.0.1:{}", server.local_addr().unwrap().port());

        let shared = shared(3);
        let (casts_tx, casts) = std_mpsc::channel::<CastControl>();
        let handle = runtime.handle().clone();
        let launcher: Launcher = Arc::new(move |connection, _options| {
            let control = CastControl::new(None);
            casts_tx.send(control.clone()).unwrap();
            let handle = handle.clone();
            std::thread::spawn(move || {
                let media = async {
                    let src = gstreamer::ElementFactory::make("videotestsrc")
                        .property("is-live", true)
                        .build()?;
                    #[cfg(target_os = "linux")]
                    let config = CaptureConfig::new(0, 0, 1280, 720, 30);
                    #[cfg(not(target_os = "linux"))]
                    let config = CaptureConfig::new(1280, 720, 30);
                    let pipeline = SenderPipeline::new_with_source(
                        src,
                        &config,
                        EncoderType::X264,
                        2000,
                        true,
                    )?;
                    play(
                        pipeline,
                        EncoderType::X264,
                        &options(3).settings,
                        Box::new(()),
                    )
                };
                handle.block_on(run_session(connection, control, |_: &str| {}, media));
            });
        });

        let (connections, mut arrivals) = mpsc::channel::<WebConnection>(4);
        runtime.spawn(server.run(connections));
        let gate = Arc::clone(&shared);
        runtime.spawn(async move {
            while let Some(connection) = arrivals.recv().await {
                tokio::spawn(admit(connection, Arc::clone(&gate), Arc::clone(&launcher)));
            }
        });

        let work = tempfile::tempdir().unwrap();
        let code_file = work.path().join("code");
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/browser_check.mjs");
        let mut checker = Command::new("node")
            .args([script, url.as_str()])
            .arg(&code_file)
            .arg(work.path())
            .spawn()
            .expect("start node");

        let started = Instant::now();
        let status = loop {
            let prompt = match &*shared.slot() {
                Slot::Asking { id, .. } => Some((Some(*id), None)),
                Slot::Code { code, .. } => Some((None, Some(code.clone()))),
                Slot::Idle => None,
            };
            match prompt {
                Some((Some(id), _)) => {
                    decide_for_test(&shared, id, true);
                }
                Some((None, Some(code))) => std::fs::write(&code_file, code).unwrap(),
                _ => {}
            }
            if let Some(status) = checker.try_wait().unwrap() {
                break status;
            }
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "took too long"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        assert!(status.success(), "Chrome did not get video");

        let control = casts.try_recv().expect("one cast was started");
        println!("sender stats while it played: {:?}", control.stats());
        assert!(casts.try_recv().is_err(), "one browser, one cast");
        control.stop();
        std::thread::sleep(Duration::from_millis(1500));
    }
}
