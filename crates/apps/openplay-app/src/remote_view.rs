//! Remote View: look at another computer's screen over VNC. **View only**: the
//! window sends no key, mouse or clipboard (the `openplay-vnc` crate has no way
//! to). Controlling the other computer is not built; it needs the Shared Input
//! ability and the Allow plus code gate first (`docs/vnc-design.md`).
//!
//! Consent here is the viewer's own: this computer connects out to an address
//! the user typed. Nothing is shown before the user presses Connect, a banner
//! says whose screen it is while any connection is open, and Disconnect is on
//! that banner. A VNC password is sent only when the user ticks "Use a VNC
//! password"; a server that needs none is refused unless the user ticks "Allow a
//! computer with no password".
//!
//! The decisions are in `remote_view_model.rs`. This file is the network task
//! and the egui drawing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, RichText};
use openplay_ui as theme;
use openplay_vnc::{Error as VncError, Options, Viewer};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tracing::{info, warn};

use super::errors;
use super::remote_view_model::{
    auth_for, banner_text, check_security, frame_to_image, parse_target, state_text, step,
    AuthChoice, AuthError, Ending, Input, Phase, PublishGate, Target, MAX_TEXTURE_SIDE,
    MIN_PUBLISH_INTERVAL,
};

/// Longest wait for the TCP connection and the VNC handshake.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);

/// What the network task tells the window.
enum Msg {
    Connected { name: String },
    Ended(Ending),
}

/// The latest picture, for the window to take.
type Slot = Arc<Mutex<Option<egui::ColorImage>>>;

/// Where the network task puts things. `wake` repaints the window.
struct Sink {
    tx: std_mpsc::Sender<Msg>,
    slot: Slot,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Sink {
    fn send(&self, msg: Msg) {
        // The window may be gone already; then there is nobody to tell.
        let _ = self.tx.send(msg);
        (self.wake)();
    }

    fn publish(&self, image: egui::ColorImage) {
        *self.slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(image);
        (self.wake)();
    }
}

/// How an error reads to the user. The text of `openplay_vnc::Error` is already
/// free of pixels and passwords and has the server's words cleaned.
fn describe(e: &VncError) -> String {
    match e {
        VncError::AuthNotAllowed => {
            "That computer asks for a VNC password. Tick \"Use a VNC password\" if you accept \
             that this login is weak and not encrypted"
                .to_string()
        }
        VncError::AuthFailed(_) => "The password was not accepted".to_string(),
        other => other.to_string(),
    }
}

/// Runs one viewing session over an already connected stream, until the server
/// closes it, something goes wrong, or `stop` is notified. Reports through
/// `sink`; the last message is always `Msg::Ended`.
async fn drive<S>(stream: S, options: Options, allow_no_password: bool, sink: &Sink, stop: &Notify)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    let connecting = tokio::time::timeout(CONNECT_LIMIT, Viewer::connect(stream, options));
    let viewer = tokio::select! {
        _ = stop.notified() => {
            sink.send(Msg::Ended(Ending::UserDisconnected));
            return;
        }
        r = connecting => match r {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                sink.send(Msg::Ended(Ending::Failed(describe(&e))));
                return;
            }
            Err(_) => {
                sink.send(Msg::Ended(Ending::Failed("the computer did not answer".into())));
                return;
            }
        },
    };
    let mut viewer = viewer;

    // Before a single picture is shown.
    if let Err(e) = check_security(viewer.password_used(), allow_no_password) {
        viewer.close().await;
        sink.send(Msg::Ended(Ending::Failed(e.text().to_string())));
        return;
    }
    let name = viewer.server_name().to_string();
    sink.send(Msg::Connected { name });

    let mut gate = PublishGate::new(MIN_PUBLISH_INTERVAL);
    let ending = loop {
        let update = tokio::select! {
            _ = stop.notified() => break Ending::UserDisconnected,
            r = viewer.next_update() => r,
        };
        match update {
            Ok(_) => {}
            Err(VncError::Closed) => break Ending::RemoteClosed,
            Err(e) => break Ending::Failed(describe(&e)),
        }
        // The server is not asked again until `next_update` is called, so
        // waiting here slows the stream down; it does not queue pictures.
        let wait = gate.wait(Instant::now());
        if !wait.is_zero() {
            tokio::select! {
                _ = stop.notified() => break Ending::UserDisconnected,
                _ = tokio::time::sleep(wait) => {}
            }
        }
        let frame = viewer.frame();
        if let Some(image) =
            frame_to_image(frame.width, frame.height, &frame.rgba, MAX_TEXTURE_SIDE)
        {
            sink.publish(image);
        }
        gate.published(Instant::now());
    };
    viewer.close().await;
    sink.send(Msg::Ended(ending));
}

/// Opens the connection, then [`drive`]s it.
async fn run_session(
    target: Target,
    options: Options,
    allow_no_password: bool,
    sink: Sink,
    stop: Arc<Notify>,
) {
    info!("Remote View: connecting to {}", target.label());
    let address = (target.host.clone(), target.port);
    let tcp = tokio::select! {
        _ = stop.notified() => {
            sink.send(Msg::Ended(Ending::UserDisconnected));
            return;
        }
        r = tokio::time::timeout(CONNECT_LIMIT, tokio::net::TcpStream::connect(address)) => r,
    };
    match tcp {
        Ok(Ok(stream)) => drive(stream, options, allow_no_password, &sink, &stop).await,
        Ok(Err(e)) => sink.send(Msg::Ended(Ending::Failed(format!(
            "no connection ({})",
            e.kind()
        )))),
        Err(_) => sink.send(Msg::Ended(Ending::Failed(
            "the computer did not answer".into(),
        ))),
    }
}

/// A running session as the window sees it. Dropping it disconnects.
struct Link {
    rx: std_mpsc::Receiver<Msg>,
    slot: Slot,
    stop: Arc<Notify>,
    runtime: Option<tokio::runtime::Runtime>,
    stopped: AtomicBool,
}

impl Link {
    fn start(
        ctx: &egui::Context,
        target: Target,
        options: Options,
        allow_no_password: bool,
    ) -> std::io::Result<Link> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (tx, rx) = std_mpsc::channel();
        let slot: Slot = Arc::new(Mutex::new(None));
        let stop = Arc::new(Notify::new());
        let repaint = ctx.clone();
        let sink = Sink {
            tx,
            slot: Arc::clone(&slot),
            wake: Box::new(move || repaint.request_repaint()),
        };
        runtime.spawn(run_session(
            target,
            options,
            allow_no_password,
            sink,
            Arc::clone(&stop),
        ));
        Ok(Link {
            rx,
            slot,
            stop,
            runtime: Some(runtime),
            stopped: AtomicBool::new(false),
        })
    }

    fn stop(&self) {
        if !self.stopped.swap(true, Ordering::Relaxed) {
            self.stop.notify_one();
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop();
        if let Some(rt) = self.runtime.take() {
            // Do not wait for the task: the window must close at once.
            rt.shutdown_background();
        }
    }
}

/// The Remote View window or page.
pub struct RemoteView {
    address: String,
    use_password: bool,
    /// Typed here, moved into the connection on Connect, and cleared. It is
    /// never kept in the struct afterwards.
    password: String,
    allow_no_password: bool,
    phase: Phase,
    target: Option<Target>,
    server_name: String,
    form_error: Option<String>,
    link: Option<Link>,
    texture: Option<egui::TextureHandle>,
}

fn password_id() -> egui::Id {
    egui::Id::new("remote-view-password")
}

impl RemoteView {
    /// `address` and `allow_no_password` pre-fill the form (from the command
    /// line); nothing connects until the user presses Connect.
    pub fn new(address: Option<&str>, allow_no_password: bool) -> RemoteView {
        RemoteView {
            address: address.unwrap_or_default().to_string(),
            use_password: false,
            password: String::new(),
            allow_no_password,
            phase: Phase::Form,
            target: None,
            server_name: String::new(),
            form_error: None,
            link: None,
            texture: None,
        }
    }

    fn transition(&mut self, input: Input) {
        self.phase = step(std::mem::replace(&mut self.phase, Phase::Form), input);
    }

    fn connect(&mut self, ctx: &egui::Context) {
        // The password leaves the text box at once, whatever happens next.
        let password = std::mem::take(&mut self.password);
        egui::text_edit::TextEditState::default().store(ctx, password_id());
        let target = match parse_target(&self.address) {
            Ok(t) => t,
            Err(e) => {
                self.form_error = Some(e.text().to_string());
                return;
            }
        };
        let auth = match auth_for(AuthChoice {
            use_password: self.use_password,
            password,
            allow_no_password: self.allow_no_password,
        }) {
            Ok(a) => a,
            Err(e @ AuthError::PasswordMissing | e @ AuthError::NoPasswordNotAllowed) => {
                self.form_error = Some(e.text().to_string());
                return;
            }
        };
        let options = Options {
            auth,
            ..Options::default()
        };
        match Link::start(ctx, target.clone(), options, self.allow_no_password) {
            Ok(link) => {
                self.link = Some(link);
                self.target = Some(target);
                self.server_name.clear();
                self.form_error = None;
                self.transition(Input::Start);
            }
            Err(e) => {
                warn!("Remote View: could not start the network task: {e}");
                self.form_error = Some("Could not start the connection".to_string());
            }
        }
    }

    /// Ends the connection and forgets the picture.
    pub fn disconnect(&mut self) {
        if let Some(link) = &self.link {
            link.stop();
        }
        self.transition(Input::Disconnect);
        self.forget_connection();
    }

    fn forget_connection(&mut self) {
        // Dropping the link also drops whatever picture was not taken yet.
        self.link = None;
        self.texture = None;
    }

    /// Takes what the network task has reported. Call every frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let mut messages = Vec::new();
        if let Some(link) = &self.link {
            messages.extend(link.rx.try_iter());
        }
        for msg in messages {
            match msg {
                Msg::Connected { name } => {
                    self.server_name = name;
                    self.transition(Input::Connected);
                }
                Msg::Ended(ending) => {
                    self.transition(Input::Ended(ending));
                    self.forget_connection();
                }
            }
        }
        let image = self
            .link
            .as_ref()
            .and_then(|l| l.slot.lock().unwrap_or_else(|p| p.into_inner()).take());
        if let (Some(image), Phase::Viewing) = (image, &self.phase) {
            match &mut self.texture {
                Some(tex) => tex.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture =
                        Some(ctx.load_texture("remote-view", image, egui::TextureOptions::LINEAR));
                }
            }
        }
    }

    /// The banner, shown on every page while a connection is open.
    pub fn banner(&mut self, ctx: &egui::Context) {
        let Some(target) = self.target.clone().filter(|_| self.phase.is_active()) else {
            return;
        };
        egui::TopBottomPanel::top("remote-view-banner")
            .frame(
                egui::Frame::none()
                    .fill(theme::WARNING)
                    .inner_margin(egui::Margin::symmetric(12.0, 6.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // The button first, so that a long address cannot push it out.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let size = theme::touch_size(ui, egui::vec2(140.0, theme::TOUCH_TARGET));
                        if theme::marked_button(
                            ui,
                            theme::Mark::Stop,
                            "Disconnect",
                            theme::DANGER,
                            size,
                            true,
                        )
                        .clicked()
                        {
                            self.disconnect();
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(banner_text(&target))
                                    .strong()
                                    .size(16.0)
                                    .color(Color32::BLACK),
                            );
                            let state = state_text(&self.phase);
                            ui.label(RichText::new(state).color(Color32::BLACK));
                        });
                    });
                });
            });
    }

    /// The Remote View page: the form, or the screen.
    pub fn page(&mut self, ctx: &egui::Context) {
        if !self.phase.is_active() {
            self.connect_bar(ctx);
        }
        egui::CentralPanel::default().show(ctx, |ui| match &self.phase {
            Phase::Viewing | Phase::Connecting => self.screen(ui),
            Phase::Form | Phase::Ended(_) => {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        theme::follow_focus(ui);
                        theme::column(ui, |ui| self.form(ui));
                    });
            }
        });
    }

    fn screen(&mut self, ui: &mut egui::Ui) {
        match &self.texture {
            Some(tex) => {
                ui.centered_and_justified(|ui| {
                    ui.add(
                        egui::Image::from_texture(egui::load::SizedTexture::from_handle(tex))
                            .shrink_to_fit(),
                    );
                });
            }
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.3);
                    ui.spinner();
                    ui.label(state_text(&self.phase));
                });
            }
        }
        if !self.server_name.is_empty() {
            ui.label(
                RichText::new(format!("The computer calls itself: {}", self.server_name))
                    .small()
                    .color(theme::MUTED),
            );
        }
    }

    /// The main button, in a bar of its own so that it is always in sight.
    fn connect_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("remote-view-connect").show(ctx, |ui| {
            ui.add_space(8.0);
            theme::column(ui, |ui| {
                if let Some(error) = &self.form_error {
                    ui.label(RichText::new(error).color(theme::DANGER));
                }
                let size = egui::vec2(ui.available_width(), theme::TOUCH_TARGET);
                if theme::primary_button(ui, "Connect", theme::ACCENT, size, true).clicked() {
                    self.connect(ctx);
                }
            });
            ui.add_space(8.0);
        });
    }

    fn form(&mut self, ui: &mut egui::Ui) {
        if let Phase::Ended(Ending::Failed(why)) = &self.phase {
            if errors::viewing(why).show(ui) {
                self.phase = Phase::Form;
            }
        }
        ui.heading("Remote view");
        ui.label("Look at another computer's screen. You can see it; you cannot control it.");
        ui.label(
            RichText::new(
                "The other computer must run a VNC server. VNC is not encrypted, so use it \
                 on a network you trust.",
            )
            .small()
            .color(theme::MUTED),
        );
        ui.add_space(8.0);
        ui.label("Address (such as 192.168.1.20 or desk.local:5901)");
        ui.add(
            egui::TextEdit::singleline(&mut self.address)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8.0, 4.0))
                .vertical_align(egui::Align::Center)
                .min_size(egui::vec2(0.0, theme::TOUCH_TARGET)),
        );
        ui.checkbox(
            &mut self.use_password,
            "Use a VNC password (weak: it is not encrypted)",
        );
        if self.use_password {
            ui.add(
                egui::TextEdit::singleline(&mut self.password)
                    .id(password_id())
                    .password(true)
                    .hint_text("VNC password")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8.0, 4.0))
                    .vertical_align(egui::Align::Center)
                    .min_size(egui::vec2(0.0, theme::TOUCH_TARGET)),
            );
        }
        if !self.use_password && !self.password.is_empty() {
            self.password.clear();
        }
        ui.checkbox(
            &mut self.allow_no_password,
            "Allow a computer with no password",
        );
        let status = state_text(&self.phase);
        if !status.is_empty() && !matches!(self.phase, Phase::Ended(Ending::Failed(_))) {
            ui.label(RichText::new(status).color(theme::MUTED));
        }
    }
}

/// `openplay view`: the window with only this page.
struct Standalone {
    view: RemoteView,
}

impl eframe::App for Standalone {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.view.poll(ctx);
        self.view.banner(ctx);
        self.view.page(ctx);
    }
}

/// Opens the Remote View window and returns when it is closed.
pub fn run_window(address: Option<String>, allow_no_password: bool) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay Remote View")
            .with_inner_size([1000.0, 700.0])
            .with_min_inner_size([420.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "OpenPlay Remote View",
        options,
        Box::new(move |cc| {
            theme::apply_theme(&cc.egui_ctx);
            theme::apply_touch_sizes(&cc.egui_ctx);
            Ok(Box::new(Standalone {
                view: RemoteView::new(address.as_deref(), allow_no_password),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream};

    /// A very small RFB 3.8 server: security None, a 4 x 2 screen, and on the
    /// first update request one Raw rectangle that is all red. It records every
    /// client message type so a test can check that nothing but setup and update
    /// requests were sent.
    async fn serve(mut s: DuplexStream, vnc_auth: bool, seen: Arc<Mutex<Vec<u8>>>) {
        s.write_all(b"RFB 003.008\n").await.unwrap();
        let mut v = [0u8; 12];
        s.read_exact(&mut v).await.unwrap();
        if vnc_auth {
            s.write_all(&[1, 2]).await.unwrap();
            // The engine asks for the password only after the challenge is
            // here; a client that did not opt in hangs up without answering.
            let _ = s.write_all(&[0u8; 16]).await;
            let mut answer = [0u8; 16];
            let _ = s.read_exact(&mut answer).await;
            assert!(s.read_u8().await.is_err(), "no password was sent");
            return;
        }
        s.write_all(&[1, 1]).await.unwrap();
        assert_eq!(s.read_u8().await.unwrap(), 1);
        s.write_u32(0).await.unwrap();
        let _shared = s.read_u8().await.unwrap();
        s.write_u16(4).await.unwrap();
        s.write_u16(2).await.unwrap();
        s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
            .await
            .unwrap();
        s.write_u32(3).await.unwrap();
        s.write_all(b"srv").await.unwrap();
        let mut sent = false;
        loop {
            let ty = match s.read_u8().await {
                Ok(t) => t,
                Err(_) => return,
            };
            seen.lock().unwrap().push(ty);
            let rest = match ty {
                0 => 19,
                2 => {
                    let mut b = [0u8; 3];
                    s.read_exact(&mut b).await.unwrap();
                    usize::from(u16::from_be_bytes([b[1], b[2]])) * 4
                }
                3 => 9,
                other => panic!("a view-only client sent message type {other}"),
            };
            let mut skip = vec![0u8; rest];
            s.read_exact(&mut skip).await.unwrap();
            if ty == 3 && !sent {
                sent = true;
                s.write_all(&[0, 0, 0, 1]).await.unwrap();
                for v in [0u16, 0, 4, 2] {
                    s.write_u16(v).await.unwrap();
                }
                s.write_i32(0).await.unwrap();
                for _ in 0..8 {
                    s.write_all(&[255, 0, 0, 0]).await.unwrap();
                }
            }
        }
    }

    struct Rig {
        rx: std_mpsc::Receiver<Msg>,
        slot: Slot,
        stop: Arc<Notify>,
        seen: Arc<Mutex<Vec<u8>>>,
        task: tokio::task::JoinHandle<()>,
    }

    fn rig(options: Options, allow_none: bool, vnc_auth: bool) -> Rig {
        let (c, s) = duplex(1 << 16);
        let seen = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(serve(s, vnc_auth, Arc::clone(&seen)));
        let (tx, rx) = std_mpsc::channel();
        let slot: Slot = Arc::new(Mutex::new(None));
        let stop = Arc::new(Notify::new());
        let sink = Sink {
            tx,
            slot: Arc::clone(&slot),
            wake: Box::new(|| {}),
        };
        let stop2 = Arc::clone(&stop);
        let task = tokio::spawn(async move { drive(c, options, allow_none, &sink, &stop2).await });
        Rig {
            rx,
            slot,
            stop,
            seen,
            task,
        }
    }

    async fn next(rx: &std_mpsc::Receiver<Msg>) -> Msg {
        for _ in 0..500 {
            if let Ok(m) = rx.try_recv() {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no message in 5 s");
    }

    async fn take_image(slot: &Slot) -> egui::ColorImage {
        for _ in 0..500 {
            if let Some(i) = slot.lock().unwrap().take() {
                return i;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no picture in 5 s");
    }

    #[tokio::test]
    async fn a_server_with_no_password_is_refused_without_the_allowance() {
        let r = rig(Options::default(), false, false);
        match next(&r.rx).await {
            Msg::Ended(Ending::Failed(why)) => assert!(why.contains("no password"), "{why}"),
            _ => panic!("expected the connection to be refused"),
        }
        assert!(r.slot.lock().unwrap().is_none(), "no picture was shown");
        r.task.await.unwrap();
    }

    #[tokio::test]
    async fn with_the_allowance_the_picture_arrives_and_only_requests_are_sent() {
        let r = rig(Options::default(), true, false);
        match next(&r.rx).await {
            Msg::Connected { name } => assert_eq!(name, "srv"),
            _ => panic!("expected Connected"),
        }
        let image = take_image(&r.slot).await;
        assert_eq!(image.size, [4, 2]);
        assert!(image
            .pixels
            .iter()
            .all(|p| *p == Color32::from_rgb(255, 0, 0)));
        r.stop.notify_one();
        match next(&r.rx).await {
            Msg::Ended(Ending::UserDisconnected) => {}
            _ => panic!("expected the user's disconnect"),
        }
        r.task.await.unwrap();
        // SetPixelFormat, SetEncodings, FramebufferUpdateRequest only.
        assert!(r
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|t| [0u8, 2, 3].contains(t)));
    }

    #[tokio::test]
    async fn a_password_request_without_opt_in_says_so_and_never_connects() {
        let r = rig(Options::default(), true, true);
        match next(&r.rx).await {
            Msg::Ended(Ending::Failed(why)) => {
                assert!(why.contains("Use a VNC password"), "{why}")
            }
            _ => panic!("expected a refusal"),
        }
        r.task.await.unwrap();
    }

    #[tokio::test]
    async fn the_server_hanging_up_is_a_calm_ending() {
        let (c, mut s) = duplex(1 << 16);
        let (tx, rx) = std_mpsc::channel();
        let sink = Sink {
            tx,
            slot: Arc::new(Mutex::new(None)),
            wake: Box::new(|| {}),
        };
        let stop = Notify::new();
        s.write_all(b"RFB 003.008\n").await.unwrap();
        drop(s);
        drive(c, Options::default(), true, &sink, &stop).await;
        match next(&rx).await {
            Msg::Ended(Ending::Failed(_)) | Msg::Ended(Ending::RemoteClosed) => {}
            _ => panic!("expected an ending, not a panic"),
        }
    }

    #[test]
    fn disconnect_clears_the_connection_and_a_late_message_is_ignored() {
        let mut view = RemoteView::new(Some("host"), false);
        view.phase = Phase::Viewing;
        view.target = parse_target("host").ok();
        view.disconnect();
        assert_eq!(view.phase, Phase::Ended(Ending::UserDisconnected));
        assert!(view.link.is_none() && view.texture.is_none());
        view.transition(Input::Connected);
        assert_eq!(view.phase, Phase::Ended(Ending::UserDisconnected));
        assert!(!view.phase.is_active());
    }

    #[test]
    fn a_bad_address_is_reported_on_the_form_and_nothing_starts() {
        let ctx = egui::Context::default();
        let mut view = RemoteView::new(Some("bad host!"), false);
        view.connect(&ctx);
        assert_eq!(view.phase, Phase::Form);
        assert!(view.form_error.is_some() && view.link.is_none());
    }

    #[test]
    fn connect_takes_the_password_out_of_the_form_even_when_it_is_refused() {
        let ctx = egui::Context::default();
        let mut view = RemoteView::new(Some("bad host!"), false);
        view.use_password = true;
        view.password = "secret-pw".into();
        view.connect(&ctx);
        assert!(view.password.is_empty());
        view.address = "host".into();
        view.use_password = true;
        view.password.clear();
        view.connect(&ctx);
        assert_eq!(
            view.form_error.as_deref(),
            Some(AuthError::PasswordMissing.text())
        );
        assert_eq!(view.phase, Phase::Form);
    }
}
