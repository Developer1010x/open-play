//! "Receive from iPhone, iPad or Mac" with OpenPlay's own AirPlay receiver
//! (`openplay-airplay-rx`), behind the same Allow screen as OpenPlay senders.
//! Off by default, and beside the UxPlay switch, which stays the default
//! until an iPhone has been tried with this. **Never tried with an Apple
//! device**: see `docs/airplay-rust-receiver.md`.
//!
//! The rules, as for OpenPlay senders (`net/gate.rs`):
//!
//! - every cast asks Allow first, remembered device or not; a new device
//!   then types the 4-digit code shown after Allow, one guess per Allow;
//! - no timeout accepts: a prompt that is taken down drops its reply, which
//!   the crate reads as Deny;
//! - one device at a time on this screen. A second Apple device gets 409
//!   from the crate's gate. An Apple device is refused while an OpenPlay
//!   sender has a prompt, a code or a tile up, or is in the session loop's
//!   `pending` at all (a remembered sender between Allow and its proof shows
//!   nothing, but is on its way in). An OpenPlay sender gets `Busy` while an
//!   Apple device has a prompt, a code or a cast up, or holds the crate's
//!   gate at all (between Allow or the code and SETUP). Both sides check and
//!   raise under the OpenPlay status lock, taken first;
//! - taking down a prompt names its ticket, and a cast ends only for the
//!   ticket that started it: ending one device never clears another's
//!   prompt or cast.
//!
//! [`Admission::clear`] is called with the crate's gate locked, so nothing
//! here calls back into the gate: every `Admission` call only changes
//! [`AppleScreen`], which the window reads each frame.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result};
use openplay_airplay_rx::advertise::Advertiser;
use openplay_airplay_rx::conn::Display;
use openplay_airplay_rx::gate::{Admission, Ask, Gate};
use openplay_airplay_rx::pairing::Identity;
use openplay_airplay_rx::server::{serve, Receiver, VideoSink};
use openplay_airplay_rx::txt::ServiceInfo;
use openplay_crypto::pairing::PairedStore;
use openplay_pipeline::{AirPlayReceiverPipeline, VideoFrame};
use tokio::sync::oneshot;
use tracing::{error, info, warn};

use crate::net::{FrameSlot, SharedFrame, SharedStatus, SharedTiles, Status};

/// Remembered Apple devices: their Ed25519 key (hex) and the name they gave.
/// Owner-only (0600), apart from the OpenPlay senders' file.
pub(crate) const REMEMBERED_FILE: &str = "paired-apple-devices.json";
/// This receiver's own Ed25519 key, so a remembered iPhone still knows it
/// after a restart. Owner-only (0600).
const IDENTITY_FILE: &str = "airplay-receiver-key.json";
const IDENTITY_ENTRY: &str = "receiver";
/// AirPlay's usual control port. macOS's own AirPlay Receiver may hold it;
/// then any free port is used (it is advertised over mDNS).
pub(crate) const PORT: u16 = 7000;

/// The Allow prompt of an Apple device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleAsk {
    /// Names this prompt on this screen, never reused (the crate's tickets
    /// start again at 1 when the receiver restarts), so an answer can only
    /// reach the prompt it was given for.
    pub id: u64,
    /// The address it came from.
    pub peer: String,
    /// The name stored when it paired with the code (sanitised by the
    /// crate); `None` for a new device.
    pub remembered_name: Option<String>,
}

/// What the window shows of the Apple receiver, copied out each frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppleView {
    pub ask: Option<AppleAsk>,
    /// The code shown after Allow, and its id (as [`AppleAsk::id`]).
    pub code: Option<(u64, String)>,
    /// The name of the device casting, sanitised by the crate.
    pub casting: Option<String>,
    /// Its picture cannot be decoded here (no decoder took the stream).
    pub undecodable: bool,
}

#[derive(Default)]
struct State {
    /// The prompt, the crate's ticket for it, and where the answer goes.
    ask: Option<(AppleAsk, u64, oneshot::Sender<bool>)>,
    /// The code's id, the crate's ticket, the code.
    code: Option<(u64, u64, String)>,
    /// The last id given to a prompt or a code.
    last_id: u64,
    /// The crate's ticket of the cast, and the device's name.
    casting: Option<(u64, String)>,
    undecodable: bool,
    /// The running receiver's gate: held from a device's first request
    /// until it leaves, which [`AppleScreen::busy`] counts.
    gate: Option<Gate>,
    /// Bumped when a receiver stops, so a call from one of its tasks that
    /// is still running is ignored.
    epoch: u64,
}

/// The Apple receiver's prompt, code and cast. Shared by the crate's tasks
/// (through [`AppleAdmission`]), the window and the OpenPlay session loop.
#[derive(Clone, Default)]
pub struct AppleScreen {
    state: Arc<Mutex<State>>,
    pub frame: SharedFrame,
}

impl AppleScreen {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Plain data: carry on after a panic elsewhere.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A prompt, a code or a cast of an Apple device is up, or a device
    /// holds the receiver's gate (between Allow or the code and SETUP).
    pub fn busy(&self) -> bool {
        let gate = {
            let s = self.lock();
            if s.ask.is_some() || s.code.is_some() || s.casting.is_some() {
                return true;
            }
            s.gate.clone()
        };
        // Our lock is let go first: the gate's lock is held while it calls
        // `Admission::clear`, which takes ours.
        gate.is_some_and(|g| g.held())
    }

    /// A copy of what the window shows now: the question, the code and who is casting.
    pub fn view(&self) -> AppleView {
        let s = self.lock();
        AppleView {
            ask: s.ask.as_ref().map(|(a, _, _)| a.clone()),
            code: s.code.as_ref().map(|(id, _, c)| (*id, c.clone())),
            casting: s.casting.as_ref().map(|(_, n)| n.clone()),
            undecodable: s.undecodable,
        }
    }

    /// The person pressed Allow or Deny on prompt `id`. An answer for a
    /// prompt that is no longer up goes nowhere.
    pub fn decide(&self, id: u64, allow: bool) {
        let reply = {
            let mut s = self.lock();
            match &s.ask {
                Some((a, _, _)) if a.id == id => s.ask.take().map(|(_, _, r)| r),
                _ => None,
            }
        };
        if let Some(reply) = reply {
            info!(allow, "Answer to an Apple device's request");
            // Sent after the lock is let go. Dropped (Deny) if the device left.
            let _ = reply.send(allow);
        }
    }

    /// The receiver stopped: take everything down, and ignore its tasks.
    fn reset(&self) {
        let mut s = self.lock();
        s.epoch += 1;
        s.ask = None;
        s.code = None;
        s.casting = None;
        s.undecodable = false;
        s.gate = None;
        drop(s);
        clear_frame(&self.frame);
    }

    fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// Raise a prompt as the crate would, for window tests.
    #[cfg(any(test, feature = "probe"))]
    pub(crate) fn ask_for_test(&self, id: u64) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        self.lock().ask = Some((
            AppleAsk {
                id,
                peer: "192.0.2.7".into(),
                remembered_name: None,
            },
            id,
            tx,
        ));
        rx
    }

    /// Shows a made-up code, for window tests.
    #[cfg(any(test, feature = "probe"))]
    pub(crate) fn show_code_for_test(&self, id: u64, code: &str) {
        self.lock().code = Some((id, id, code.to_string()));
    }

    /// An Apple device casting, for tests of the OpenPlay side.
    #[cfg(any(test, feature = "probe"))]
    pub(crate) fn set_casting_for_test(&self, name: Option<&str>) {
        self.lock().casting = name.map(|n| (1, n.to_string()));
    }

    /// The picture cannot be decoded, for window tests.
    #[cfg(test)]
    pub(crate) fn set_undecodable_for_test(&self) {
        self.lock().undecodable = true;
    }
}

fn clear_frame(frame: &SharedFrame) {
    let mut slot = frame.lock().unwrap_or_else(|e| e.into_inner());
    *slot = FrameSlot {
        frame: None,
        sequence: slot.sequence.wrapping_add(1),
    };
}

/// What an Apple device must not interrupt: the OpenPlay side's prompt,
/// code and tiles, and a sender that is in its `pending` without anything
/// on screen (remembered, Allowed, proof not in yet).
#[derive(Clone)]
pub struct OpenPlaySide {
    pub status: SharedStatus,
    pub tiles: SharedTiles,
    pub pending: Arc<AtomicBool>,
}

/// The crate's [`Admission`], implemented with the window's prompt.
struct AppleAdmission {
    screen: AppleScreen,
    openplay: Option<OpenPlaySide>,
    remembered: PairedStore,
    epoch: u64,
}

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

impl Admission for AppleAdmission {
    fn ask(&self, ask: Ask, reply: oneshot::Sender<bool>) {
        // OpenPlay's status lock first, then ours: the order the OpenPlay
        // session loop uses, so checking and raising is one step on both.
        let status = self
            .openplay
            .as_ref()
            .map(|o| o.status.lock().unwrap_or_else(|e| e.into_inner()));
        let openplay_busy = status.as_deref().is_some_and(|s| {
            matches!(
                s,
                Status::PendingConsent { .. } | Status::ShowingCode { .. }
            )
        }) || self.openplay.as_ref().is_some_and(|o| {
            o.pending.load(Ordering::SeqCst) || o.tiles.lock().map_or(true, |t| !t.is_empty())
        });
        let mut s = self.screen.lock();
        if s.epoch != self.epoch
            || openplay_busy
            || s.ask.is_some()
            || s.code.is_some()
            || s.casting.is_some()
        {
            // Dropping `reply` is Deny.
            info!("Refusing an Apple device: the screen is taken");
            return;
        }
        info!(
            remembered = ask.remembered_name.is_some(),
            "An Apple device asks to cast"
        );
        s.last_id += 1;
        let id = s.last_id;
        s.ask = Some((
            AppleAsk {
                id,
                peer: ask.peer,
                remembered_name: ask.remembered_name,
            },
            ask.ticket,
            reply,
        ));
    }

    fn show_code(&self, ticket: u64, code: &str) {
        let mut s = self.screen.lock();
        if s.epoch == self.epoch {
            s.last_id += 1;
            s.code = Some((s.last_id, ticket, code.to_string()));
        }
    }

    fn clear(&self, ticket: u64) {
        // Called with the crate's gate locked: only our own state is touched.
        let mut s = self.screen.lock();
        if s.epoch != self.epoch {
            return;
        }
        if matches!(&s.ask, Some((_, t, _)) if *t == ticket) {
            s.ask = None; // drops the reply: Deny
        }
        if matches!(&s.code, Some((_, t, _)) if *t == ticket) {
            s.code = None;
        }
    }

    fn remembered(&self, device_key: &[u8; 32]) -> Option<String> {
        self.remembered.secret(&hex(device_key))
    }

    fn remember(&self, device_key: &[u8; 32], name: &str) {
        if self.screen.epoch() != self.epoch {
            return;
        }
        if let Err(e) = self.remembered.remember(&hex(device_key), name) {
            warn!("Could not remember this Apple device: {e}");
        }
    }

    fn cast_started(&self, ticket: u64, name: &str) {
        let mut s = self.screen.lock();
        if s.epoch == self.epoch {
            s.casting = Some((ticket, name.to_string()));
            s.undecodable = false;
        }
    }

    fn cast_ended(&self, ticket: u64) {
        let mut s = self.screen.lock();
        if s.epoch == self.epoch && matches!(&s.casting, Some((t, _)) if *t == ticket) {
            s.casting = None;
            s.undecodable = false;
        }
    }
}

/// Runs `f` where a tokio worker may block: GStreamer state changes are
/// not quick, and the crate's tasks share two workers.
fn off_worker<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

/// The crate's [`VideoSink`]: access units into an
/// [`AirPlayReceiverPipeline`], decoded frames into the window's slot.
struct AppleVideo {
    pipeline: Mutex<Option<AirPlayReceiverPipeline>>,
    screen: AppleScreen,
    /// The receiver's epoch: a stopped receiver's pipeline writes nothing.
    epoch: u64,
}

impl AppleVideo {
    fn with_pipeline(&self, f: impl FnOnce(&mut AirPlayReceiverPipeline)) {
        off_worker(|| {
            let mut p = self.pipeline.lock().unwrap_or_else(|e| e.into_inner());
            if p.is_none() {
                let (screen, epoch) = (self.screen.clone(), self.epoch);
                let built = AirPlayReceiverPipeline::new(Arc::new(move |frame: VideoFrame| {
                    if screen.epoch() != epoch {
                        return;
                    }
                    let mut s = screen.frame.lock().unwrap_or_else(|e| e.into_inner());
                    s.frame = Some(frame);
                    s.sequence = s.sequence.wrapping_add(1);
                }))
                .and_then(|mut p| p.start().map(|()| p));
                match built {
                    Ok(built) => *p = Some(built),
                    Err(e) => {
                        error!("Could not build the AirPlay video pipeline: {e:#}");
                        self.set_undecodable();
                        return;
                    }
                }
            }
            if let Some(p) = p.as_mut() {
                f(p);
                if p.undecodable() {
                    self.set_undecodable();
                }
            }
        });
    }

    fn set_undecodable(&self) {
        let mut s = self.screen.lock();
        if s.epoch == self.epoch {
            s.undecodable = true;
        }
    }
}

impl VideoSink for AppleVideo {
    fn format(&self, _width: f32, _height: f32) {
        self.with_pipeline(|_| {});
    }
    // `_sender_ns`: the window shows each frame as it arrives; pacing by the
    // sender's time (`openplay_airplay_rx::playout`) is not used here yet.
    fn frame(&self, annex_b: Vec<u8>, keyframe: bool, _sender_ns: u64) {
        self.with_pipeline(|p| {
            if let Err(e) = p.push(annex_b, keyframe) {
                warn!("Dropped an AirPlay video frame: {e:#}");
            }
        });
    }
    fn paused(&self) {}
    fn resumed(&self) {}
    fn ended(&self) {
        let p = self
            .pipeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        off_worker(|| drop(p)); // stops it
        if self.screen.epoch() == self.epoch {
            clear_frame(&self.screen.frame);
        }
    }
}

/// This receiver's key, from the data directory, made on first use.
fn load_identity(data_dir: &Path) -> Result<Identity> {
    let store = PairedStore::new(data_dir.join(IDENTITY_FILE));
    if let Some(secret) = store.secret(IDENTITY_ENTRY) {
        let bytes: Option<[u8; 32]> = (0..32)
            .map(|i| u8::from_str_radix(secret.get(i * 2..i * 2 + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()
            .and_then(|v| v.try_into().ok());
        if let Some(bytes) = bytes {
            return Ok(Identity::from_secret(bytes));
        }
        warn!("The AirPlay receiver key is damaged; making a new one");
    }
    let identity = Identity::generate();
    store
        .remember(IDENTITY_ENTRY, &hex(&identity.secret()))
        .context("Could not save the AirPlay receiver key")?;
    Ok(identity)
}

/// Remembered Apple devices, for "Forget remembered devices".
pub fn remembered_store(data_dir: &Path) -> PairedStore {
    PairedStore::new(data_dir.join(REMEMBERED_FILE))
}

/// Where and how to run.
pub struct Options<'a> {
    pub name: &'a str,
    pub data_dir: &'a Path,
    /// `None`: port [`PORT`] on every address, else any free port.
    pub bind: Option<SocketAddr>,
    pub advertise: bool,
}

/// The running receiver. Dropping it stops the server, every cast and the
/// mDNS advertisement, and takes its prompt, code and picture down.
pub struct AppleReceiver {
    runtime: Option<tokio::runtime::Runtime>,
    _advertiser: Option<Advertiser>,
    screen: AppleScreen,
    pub addr: SocketAddr,
}

impl AppleReceiver {
    /// Loads the identity, binds the port, advertises over mDNS if asked, and starts serving.
    pub fn start(
        opts: Options<'_>,
        screen: AppleScreen,
        openplay: Option<OpenPlaySide>,
    ) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .context("Failed to build the tokio runtime")?;
        let identity = load_identity(opts.data_dir)?;
        let mut device_id = [0u8; 6];
        device_id.copy_from_slice(&identity.public()[..6]);
        let info = ServiceInfo {
            name: opts.name.to_string(),
            device_id,
            pk: identity.public(),
        };
        let listener = runtime.block_on(async {
            match opts.bind {
                Some(addr) => tokio::net::TcpListener::bind(addr).await,
                None => match tokio::net::TcpListener::bind(("0.0.0.0", PORT)).await {
                    Ok(l) => Ok(l),
                    Err(e) => {
                        info!("Port {PORT} is taken ({e}); using another");
                        tokio::net::TcpListener::bind(("0.0.0.0", 0)).await
                    }
                },
            }
        })?;
        let addr = listener.local_addr()?;
        let advertiser = if opts.advertise {
            Some(Advertiser::start(&info, addr.port()).context("mDNS advertisement failed")?)
        } else {
            None
        };
        let admission = AppleAdmission {
            screen: screen.clone(),
            openplay,
            remembered: remembered_store(opts.data_dir),
            epoch: screen.epoch(),
        };
        let epoch = admission.epoch;
        let gate = Gate::new(Arc::new(admission));
        {
            let mut s = screen.lock();
            if s.epoch == epoch {
                s.gate = Some(gate.clone());
            }
        }
        let rx = Receiver {
            gate,
            identity: Arc::new(identity),
            info: Arc::new(info),
            display: Display::default(),
            sink: Arc::new(AppleVideo {
                pipeline: Mutex::new(None),
                screen: screen.clone(),
                epoch,
            }),
            trace: None,
        };
        runtime.spawn(async move {
            if let Err(e) = serve(listener, rx).await {
                error!("The AirPlay receiver stopped: {e}");
            }
        });
        info!(port = addr.port(), "AirPlay receiver started");
        Ok(Self {
            runtime: Some(runtime),
            _advertiser: advertiser,
            screen,
            addr,
        })
    }
}

impl Drop for AppleReceiver {
    fn drop(&mut self) {
        // Ignore its tasks first, then stop them without waiting on the UI
        // thread.
        self.screen.reset();
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
        info!("AirPlay receiver stopped");
    }
}

#[cfg(test)]
mod tests;
