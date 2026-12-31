//! Quick Send from other programs on this computer: the switch and the token
//! on the settings page, the question, and the session once a person said yes.
//! The endpoint itself is the crate `openplay-local-send`.
//!
//! A program only ever gets as far as the question. What follows a click on
//! Send is the ordinary Quick Send: the receiver's Allow, the code, and its
//! two file questions are as they always are.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::RichText;
use openplay_common::{local_data_dir, save_ui_settings, AppConfig, UiSettings};
use openplay_local_send::{
    sweep, Endpoint, Peer, Reason, Report, SpooledFiles, Ticket, Token, TokenError,
};
use openplay_sender::{clean_name, CastControl, DiscoveredReceiver, FileSend, SenderApp};
use openplay_ui as theme;
use tokio::runtime::Handle;
use tracing::{info, warn};

use super::errors;
use super::local_send_question::QuestionWindow;

/// The token's file, in the local data folder.
const TOKEN_FILE: &str = "local-send-token";

/// Files a killed run left behind are deleted at the start of the app if they
/// are this old, also with the switch off. Younger ones may be in use by
/// another OpenPlay.
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 60 * 60);

/// What a local send needs from the sharing side of the app.
pub(crate) trait Sessions {
    fn receivers(&self) -> Vec<DiscoveredReceiver>;
    fn start(
        &mut self,
        receiver: DiscoveredReceiver,
        paths: Vec<PathBuf>,
    ) -> Result<CastControl, String>;
    fn is_running(&self, control: &CastControl) -> bool;
}

impl Sessions for SenderApp {
    fn receivers(&self) -> Vec<DiscoveredReceiver> {
        self.local_send_receivers()
    }

    fn start(
        &mut self,
        receiver: DiscoveredReceiver,
        paths: Vec<PathBuf>,
    ) -> Result<CastControl, String> {
        self.start_quick_send(receiver, paths)
    }

    fn is_running(&self, control: &CastControl) -> bool {
        SenderApp::is_running(self, control)
    }
}

/// The session for a program's files.
struct Running {
    ticket: Ticket,
    control: CastControl,
    /// The program was told how it ended.
    told: bool,
    /// Kept till the session is over, which reads them.
    _files: SpooledFiles,
}

pub(crate) struct LocalSend {
    ctx: egui::Context,
    runtime: Handle,
    config_path: PathBuf,
    folder: PathBuf,
    port: u16,
    /// The receiver's own port, which must stay another one.
    receiver_port: u16,
    /// `None` while it is off: then nothing listens.
    endpoint: Option<Endpoint<DiscoveredReceiver>>,
    /// The token in use, while it is on.
    token: Option<Token>,
    /// The person pressed Show, and the settings page is still open.
    token_shown: bool,
    settings_drawn: bool,
    /// Why it is not on, or what else went wrong.
    problem: Option<String>,
    window: QuestionWindow,
    /// The question the person's attention was asked for.
    announced: Option<Ticket>,
    running: Option<Running>,
}

impl LocalSend {
    /// Switches it on if the person left it on. `config_path` is where the
    /// switch is saved.
    pub(crate) fn new(
        ctx: &egui::Context,
        runtime: Handle,
        config: &AppConfig,
        config_path: PathBuf,
    ) -> Self {
        Self::in_folder(ctx, runtime, config, config_path, local_data_dir())
    }

    /// [`Self::new`] with its files in `folder`.
    pub(crate) fn in_folder(
        ctx: &egui::Context,
        runtime: Handle,
        config: &AppConfig,
        config_path: PathBuf,
        folder: PathBuf,
    ) -> Self {
        sweep(&folder, LEFT_BEHIND);
        let mut this = Self {
            ctx: ctx.clone(),
            runtime,
            config_path,
            folder,
            port: config.local_send_port,
            receiver_port: config.port,
            endpoint: None,
            token: None,
            token_shown: false,
            settings_drawn: false,
            problem: None,
            window: QuestionWindow::default(),
            announced: None,
            running: None,
        };
        if config.local_send_enabled {
            this.start();
        }
        this
    }

    fn token_path(&self) -> PathBuf {
        self.folder.join(TOKEN_FILE)
    }

    /// The token to use: the one in the file, or a new one if there is no file.
    fn load_token(&self) -> Result<Token, String> {
        match Token::load(&self.token_path()) {
            Ok(Some(token)) => Ok(token),
            Ok(None) => {
                let token = Token::generate();
                token
                    .save(&self.token_path())
                    .map_err(|e| format!("The token could not be saved: {}", e.kind()))?;
                Ok(token)
            }
            Err(TokenError::Malformed) => {
                Err("The file with the token is damaged. Press \"New token\".".to_string())
            }
            Err(TokenError::Io(e)) => Err(format!("The token could not be read: {}", e.kind())),
        }
    }

    /// Starts to listen, or says in `problem` why it does not.
    fn start(&mut self) {
        self.problem = None;
        if self.port == self.receiver_port {
            self.problem = Some(format!(
                "Port {} is the port for receiving. Set another local_send_port.",
                self.port
            ));
            return;
        }
        let started = self.load_token().and_then(|token| {
            let ctx = self.ctx.clone();
            Endpoint::start(
                &self.runtime,
                self.port,
                token.clone(),
                self.folder.clone(),
                move || ctx.request_repaint(),
            )
            .map(|endpoint| (endpoint, token))
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::AddrInUse => format!(
                    "Port {} is in use by another program, so it stays off.",
                    self.port
                ),
                kind => format!("Port {} could not be opened: {kind}", self.port),
            })
        });
        match started {
            Ok((endpoint, token)) => {
                self.endpoint = Some(endpoint);
                self.token = Some(token);
            }
            Err(why) => {
                warn!("Quick Send from other programs is not on");
                self.problem = Some(why);
            }
        }
    }

    /// The person moved the switch. Off closes the port and drops every
    /// program, an open question and a running send.
    fn switch(&mut self, on: bool) {
        if on {
            self.start();
        } else {
            self.problem = None;
            self.token = None;
            self.token_shown = false;
            if let Some(endpoint) = self.endpoint.take() {
                self.runtime.block_on(endpoint.stop());
            }
        }
        // Saved as it is, not as it was asked for: a port that was taken now
        // must not open by itself at the next start.
        let settings = UiSettings {
            local_send_enabled: Some(self.endpoint.is_some()),
            ..Default::default()
        };
        if let Err(e) = save_ui_settings(&self.config_path, &settings) {
            warn!("Could not save the settings: {e}");
            self.problem
                .get_or_insert_with(|| format!("Changed until OpenPlay is closed, not saved: {e}"));
        }
    }

    /// Every program that has the old token is out at once.
    fn new_token(&mut self) {
        let token = Token::generate();
        if let Err(e) = token.save(&self.token_path()) {
            self.problem = Some(format!(
                "The new token could not be saved ({}). The old one still works.",
                e.kind()
            ));
            return;
        }
        info!("A new token for Quick Send from other programs");
        self.problem = None;
        self.token_shown = false;
        if let Some(endpoint) = &self.endpoint {
            endpoint.set_token(token.clone());
            self.token = Some(token);
        }
    }

    /// Whether a program's send waits for a person.
    pub(crate) fn has_question(&self) -> bool {
        self.endpoint
            .as_ref()
            .is_some_and(|e| e.question().is_some())
    }

    /// Carries sends on. Called on every frame, whatever page is shown.
    pub(crate) fn poll(&mut self, sessions: &mut impl Sessions) {
        // The settings page was closed: the token is covered again.
        if !std::mem::take(&mut self.settings_drawn) {
            self.token_shown = false;
        }
        self.follow(sessions);
        let Some(endpoint) = &self.endpoint else {
            return;
        };
        endpoint.set_peers(
            sessions
                .receivers()
                .into_iter()
                .map(|receiver| Peer {
                    key: receiver.key(),
                    name: clean_name(receiver.display_name()),
                    target: receiver,
                })
                .collect(),
        );
        if self.running.is_none() {
            if let Some(arrived) = endpoint.take_arrived() {
                let paths = arrived.files.paths().to_vec();
                match sessions.start(arrived.target, paths) {
                    Ok(control) => {
                        let stop = control.clone();
                        endpoint.stop_with(arrived.ticket, move || stop.stop());
                        self.running = Some(Running {
                            ticket: arrived.ticket,
                            control,
                            told: false,
                            _files: arrived.files,
                        });
                    }
                    // The sentence is in the window. It may name the receiver.
                    Err(_) => {
                        endpoint.report(arrived.ticket, Report::Failed(Reason::CannotStart));
                    }
                }
            }
        }
        // The window is not raised: a program must not be able to put itself
        // under a person's pointer.
        let question = endpoint.question().map(|q| q.ticket);
        if question != self.announced {
            self.announced = question;
            if question.is_some() {
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Informational,
                    ));
            }
        }
    }

    /// Looks after the running session: tells the program how it goes.
    fn follow(&mut self, sessions: &impl Sessions) {
        let Some(running) = &mut self.running else {
            return;
        };
        let over = !sessions.is_running(&running.control);
        let status = running.control.file_send();
        let report = match status {
            FileSend::Sent { .. } => Some(Report::Sent),
            FileSend::Sending { sent, .. } if !over => Some(Report::Progress(sent)),
            _ if !over => None,
            _ if running.control.is_stopped() => Some(Report::Cancelled),
            _ => Some(Report::Failed(Reason::NotSent)),
        };
        if !running.told {
            let wanted = self
                .endpoint
                .as_ref()
                .filter(|e| e.is_wanted(running.ticket));
            match (wanted, report) {
                // The endpoint stopped the session already.
                (None, _) => running.told = true,
                (Some(endpoint), Some(report)) => {
                    endpoint.report(running.ticket, report);
                    running.told = !matches!(report, Report::Progress(_));
                }
                (Some(_), None) => {}
            }
        }
        if over {
            // Deletes the copies.
            self.running = None;
        }
    }

    /// Draws the question, if there is one and nothing else asks. Returns
    /// `true` when Send was clicked, which it cannot be while this computer is
    /// `controlled` by another device.
    pub(crate) fn question(
        &mut self,
        ctx: &egui::Context,
        covered: bool,
        controlled: bool,
    ) -> bool {
        let question = self.endpoint.as_ref().and_then(Endpoint::question);
        let (Some(question), false) = (question, covered) else {
            self.window.hide();
            return false;
        };
        let answer = self.window.show(ctx, &question, controlled, Instant::now());
        if let (Some(send), Some(endpoint)) = (answer, &self.endpoint) {
            endpoint.answer(question.ticket, send);
        }
        answer == Some(true)
    }

    /// A line on every page while a program hands its files over.
    pub(crate) fn incoming_row(&self, ui: &mut egui::Ui) {
        let Some((endpoint, incoming)) = self
            .endpoint
            .as_ref()
            .and_then(|e| e.incoming().map(|i| (e, i)))
        else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Spinner::new().size(20.0));
            ui.label(
                RichText::new(format!(
                    "Quick Send: taking files from a program, {} of {}",
                    theme::bytes_text(incoming.done),
                    theme::bytes_text(incoming.total)
                ))
                .small()
                .color(theme::MUTED),
            );
            if ui.button("Cancel").clicked() {
                endpoint.report(incoming.ticket, Report::Cancelled);
            }
        });
    }

    /// The part of the settings page. `casting` is whether this screen is
    /// being shared, and the token would be seen by others.
    pub(crate) fn settings(&mut self, ui: &mut egui::Ui, casting: bool) {
        self.settings_drawn = true;
        if casting {
            self.token_shown = false;
        }
        ui.label(RichText::new("Quick Send from other programs").strong());
        let mut on = self.endpoint.is_some();
        if ui
            .checkbox(&mut on, "Let programs on this computer ask to send files")
            .changed()
        {
            self.switch(on);
        }
        ui.label(
            RichText::new(
                "A program with the token below can see the names of the screens with OpenPlay \
                 on this network, and ask to send them files. OpenPlay asks you each time and sends \
                 nothing until you press Send. Give the token only to a program you trust.",
            )
            .color(theme::MUTED),
        );
        if let Some(problem) = &self.problem {
            let problem = errors::programs(problem);
            ui.label(RichText::new(&problem.what).color(theme::DANGER));
            ui.label(&problem.next);
            ui.collapsing("Details", |ui| {
                ui.label(
                    RichText::new(problem.details.unwrap_or_default())
                        .small()
                        .color(theme::MUTED),
                );
            });
        }
        if let Some(token) = &self.token {
            ui.label(format!("On this computer only, port {}", self.port));
            let text = if self.token_shown {
                token.expose().to_string()
            } else {
                "Token: \u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"
                    .to_string()
            };
            ui.add(egui::Label::new(RichText::new(text).monospace()).wrap());
            if casting {
                ui.label(
                    RichText::new("Not shown while you share your screen.").color(theme::MUTED),
                );
            }
        }
        let mut make_new = false;
        ui.horizontal_wrapped(|ui| {
            if let Some(token) = &self.token {
                let label = if self.token_shown { "Hide" } else { "Show" };
                if theme::small_button(ui, label, !casting).clicked() {
                    self.token_shown = !self.token_shown;
                }
                if ui.button("Copy").clicked() && theme::clipboard_free(ui.ctx()) {
                    theme::copy_text(ui.ctx(), token.expose().to_string());
                }
            }
            // Also with the switch stuck on off because of a damaged file.
            if self.token.is_some() || self.problem.is_some() {
                make_new = ui
                    .button("New token")
                    .on_hover_text("The old one stops working at once")
                    .clicked();
            }
        });
        if make_new {
            self.new_token();
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplay_local_send::{client, FileItem, SendState, ServerMessage};
    use std::net::{Ipv4Addr, TcpStream};
    use tokio::runtime::Runtime;

    /// Who was to get which files, by name and content.
    type Started = (DiscoveredReceiver, Vec<(String, Vec<u8>)>, CastControl);

    /// The sharing side, without a network: it notes what was started.
    #[derive(Default)]
    struct FakeSessions {
        receivers: Vec<DiscoveredReceiver>,
        started: Vec<Started>,
        running: bool,
        refuse: bool,
    }

    impl Sessions for FakeSessions {
        fn receivers(&self) -> Vec<DiscoveredReceiver> {
            self.receivers.clone()
        }

        fn start(
            &mut self,
            receiver: DiscoveredReceiver,
            paths: Vec<PathBuf>,
        ) -> Result<CastControl, String> {
            if self.refuse {
                return Err("Board: Already casting to 192.168.1.5".into());
            }
            let files = paths
                .iter()
                .map(|p| {
                    let name = p.file_name().unwrap().to_str().unwrap().to_string();
                    (name, std::fs::read(p).unwrap())
                })
                .collect();
            let control = CastControl::new(None);
            self.started.push((receiver, files, control.clone()));
            self.running = true;
            Ok(control)
        }

        fn is_running(&self, _: &CastControl) -> bool {
            self.running
        }
    }

    struct Rig {
        // First, so that it goes before the runtime it lives on.
        local: LocalSend,
        sessions: FakeSessions,
        ctx: egui::Context,
        runtime: Runtime,
        dir: tempfile::TempDir,
        config: AppConfig,
    }

    fn free_port() -> u16 {
        let probe = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        probe.local_addr().unwrap().port()
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        let runtime = Runtime::new().unwrap();
        let config = AppConfig {
            local_send_port: free_port(),
            ..AppConfig::default()
        };
        let local = open(&ctx, &runtime, &config, &dir);
        let ip = "192.168.1.5".parse().unwrap();
        let board = DiscoveredReceiver::manual_ip(
            openplay_sender::Protocol::OpenPlay,
            "Bo\u{202E}ard".into(),
            ip,
            7290,
        );
        Rig {
            local,
            sessions: FakeSessions {
                receivers: vec![board],
                ..Default::default()
            },
            ctx,
            runtime,
            dir,
            config,
        }
    }

    fn open(
        ctx: &egui::Context,
        runtime: &Runtime,
        config: &AppConfig,
        dir: &tempfile::TempDir,
    ) -> LocalSend {
        LocalSend::in_folder(
            ctx,
            runtime.handle().clone(),
            config,
            dir.path().join("config.toml"),
            dir.path().join("data"),
        )
    }

    impl Rig {
        fn saved_on(&self) -> bool {
            AppConfig::load_from(&self.dir.path().join("config.toml"))
                .unwrap()
                .local_send_enabled
        }

        fn listens(&self) -> bool {
            TcpStream::connect((Ipv4Addr::LOCALHOST, self.config.local_send_port)).is_ok()
        }

        /// The app's frames, till `look` finds something.
        fn until<T>(&mut self, mut look: impl FnMut(&mut Self) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                self.local.poll(&mut self.sessions);
                if let Some(found) = look(self) {
                    return found;
                }
                assert!(Instant::now() < end, "waited too long");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn frame(
            &mut self,
            events: Vec<egui::Event>,
            covered: bool,
        ) -> (bool, Vec<(String, egui::Rect)>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(560.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let mut sent = false;
            let ctx = self.ctx.clone();
            let output = ctx.run(input, |ctx| {
                sent |= self.local.question(ctx, covered, false)
            });
            let mut texts = Vec::new();
            for shape in &output.shapes {
                crate::local_send_question::tests::collect(&shape.shape, &mut texts);
            }
            (sent, texts)
        }

        /// The text of the settings part.
        fn settings_text(&mut self, casting: bool) -> String {
            let ctx = self.ctx.clone();
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| self.local.settings(ui, casting));
            });
            let mut texts = Vec::new();
            for shape in &output.shapes {
                crate::local_send_question::tests::collect(&shape.shape, &mut texts);
            }
            texts.into_iter().map(|(t, _)| t + "\n").collect()
        }

        /// Connects a program that asks to send `hello` as `a.txt`. Its next
        /// messages come over the channel.
        fn program(
            &mut self,
        ) -> (
            client::ClientWriter,
            std::sync::mpsc::Receiver<ServerMessage>,
        ) {
            let token = self.local.token.clone().unwrap();
            let port = self.config.local_send_port;
            let (writer, mut reader) = client::connect(port, &token).unwrap();
            writer.look(true).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                while let Ok(Some(message)) = reader.next() {
                    if tx.send(message).is_err() {
                        break;
                    }
                }
            });
            let id = self.until(|_| match rx.try_recv() {
                Ok(ServerMessage::Peer { id, name }) => {
                    assert_eq!(name, "Board", "the name is cleaned");
                    Some(id)
                }
                _ => None,
            });
            let file = FileItem {
                name: "a.txt".into(),
                size: 5,
            };
            writer.send(1, &id, vec![file]).unwrap();
            self.until(|rig| rig.local.has_question().then_some(()));
            (writer, rx)
        }

        fn copies(&self) -> usize {
            std::fs::read_dir(self.dir.path().join("data"))
                .unwrap()
                .filter(|e| e.as_ref().unwrap().path().is_dir())
                .count()
        }
    }

    fn end(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<ServerMessage>,
    ) -> (SendState, Option<Reason>) {
        rig.until(|_| match rx.try_recv() {
            Ok(ServerMessage::Send { state, reason, .. }) if state != SendState::Sending => {
                Some((state, reason))
            }
            _ => None,
        })
    }

    #[test]
    fn it_is_off_till_it_is_switched_on_and_off_leaves_no_listener() {
        let mut rig = rig();
        assert!(!rig.listens());
        assert!(!rig.dir.path().join("data").exists(), "no token is made");
        rig.local.switch(true);
        assert!(rig.listens() && rig.saved_on());
        let token = Token::load(&rig.dir.path().join("data").join(TOKEN_FILE));
        assert_eq!(token.unwrap(), rig.local.token);
        let first = rig.local.token.clone();
        rig.local.switch(false);
        assert!(!rig.listens() && !rig.saved_on());
        assert!(rig.local.token.is_none());
        // On again at once, on the same port and with the same token.
        rig.local.switch(true);
        assert!(rig.listens());
        assert_eq!(rig.local.token, first);
    }

    #[test]
    fn a_port_that_is_taken_or_a_damaged_token_keeps_it_off_and_says_so() {
        let mut rig = rig();
        let taken = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, rig.config.local_send_port));
        rig.local.switch(true);
        assert!(rig.local.endpoint.is_none() && !rig.saved_on());
        assert!(rig.settings_text(false).contains("is in use"));
        drop(taken);

        let path = rig.dir.path().join("data").join(TOKEN_FILE);
        for bad in ["", "abc", &"z".repeat(64), &format!("{}\n", "a".repeat(64))] {
            std::fs::write(&path, bad).unwrap();
            // Also when it was left on.
            let config = AppConfig {
                local_send_enabled: true,
                ..rig.config.clone()
            };
            rig.local = open(&rig.ctx, &rig.runtime, &config, &rig.dir);
            assert!(rig.local.endpoint.is_none() && !rig.listens());
            assert!(rig.settings_text(false).contains("is damaged"));
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                bad,
                "left as it is"
            );
        }
        rig.local.new_token();
        rig.local.switch(true);
        assert!(rig.listens());

        // Never on the receiver's own port.
        let config = AppConfig {
            local_send_enabled: true,
            port: rig.config.local_send_port,
            ..rig.config.clone()
        };
        rig.local.switch(false);
        rig.local = open(&rig.ctx, &rig.runtime, &config, &rig.dir);
        assert!(!rig.listens());
    }

    #[test]
    fn the_token_is_masked_shown_on_request_and_never_during_a_cast() {
        let mut rig = rig();
        rig.local.switch(true);
        let token = rig.local.token.clone().unwrap();
        assert!(!rig.settings_text(false).contains(token.expose()));
        rig.local.token_shown = true;
        assert!(rig.settings_text(false).contains(token.expose()));
        let casting = rig.settings_text(true);
        assert!(!casting.contains(token.expose()));
        assert!(casting.contains("Not shown while you share your screen."));
        // And not again by itself when the cast is over.
        assert!(!rig.settings_text(false).contains(token.expose()));

        // Closing the settings page covers it too.
        rig.local.token_shown = true;
        rig.settings_text(false);
        rig.local.poll(&mut rig.sessions);
        assert!(rig.local.token_shown, "still open");
        rig.local.poll(&mut rig.sessions);
        assert!(!rig.local.token_shown);

        rig.local.new_token();
        assert_ne!(rig.local.token, Some(token));
    }

    /// The whole way, with a real click on the real button.
    #[test]
    fn a_click_on_send_starts_the_session_and_nothing_else_does() {
        let mut rig = rig();
        rig.local.switch(true);
        let (writer, rx) = rig.program();
        for _ in 0..3 {
            rig.frame(vec![], false);
        }
        std::thread::sleep(Duration::from_millis(850));
        rig.local.poll(&mut rig.sessions);
        assert!(rig.sessions.started.is_empty(), "nobody clicked");

        let (_, texts) = rig.frame(vec![], false);
        let at = texts.iter().find(|(t, _)| t == "Send").unwrap().1.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        rig.frame(vec![egui::Event::PointerMoved(at)], false);
        rig.frame(vec![button(true)], false);
        assert!(rig.frame(vec![button(false)], false).0);
        assert!(!rig.local.has_question());

        rig.until(|_| match rx.try_recv() {
            Ok(ServerMessage::Ready { id: 1 }) => Some(()),
            _ => None,
        });
        assert!(rig.sessions.started.is_empty(), "no byte is here yet");
        writer.data(1, 0, b"hello").unwrap();
        rig.until(|rig| (!rig.sessions.started.is_empty()).then_some(()));
        let (receiver, files, control) = rig.sessions.started[0].clone();
        assert_eq!(receiver.addr().unwrap().to_string(), "192.168.1.5:7290");
        assert_eq!(files, [("a.txt".to_string(), b"hello".to_vec())]);
        assert_eq!(rig.copies(), 1);

        // Sent is told at once, also if the person takes the result away.
        control.set_file_send(FileSend::Sent { files: 1 });
        rig.local.poll(&mut rig.sessions);
        control.dismiss_file_send();
        assert_eq!(end(&mut rig, &rx), (SendState::Sent, None));
        assert!(!control.is_stopped());
        assert_eq!(rig.copies(), 1, "the session may still read them");
        rig.sessions.running = false;
        rig.local.poll(&mut rig.sessions);
        assert_eq!(rig.copies(), 0);
    }

    #[test]
    fn a_question_under_another_one_is_not_drawn_and_starts_again() {
        let mut rig = rig();
        rig.local.switch(true);
        let _program = rig.program();
        for _ in 0..3 {
            rig.frame(vec![], false);
        }
        assert!(rig.frame(vec![], false).1.iter().any(|(t, _)| t == "Send"));
        assert!(rig.frame(vec![], true).1.iter().all(|(t, _)| t != "Send"));
        assert!(rig.local.has_question(), "it waits");
    }

    #[test]
    fn a_question_is_not_drawn_while_a_link_waits() {
        let mut rig = rig();
        rig.local.switch(true);
        let _program = rig.program();
        for (link_waits, drawn) in [(true, false), (false, true)] {
            let covered = crate::another_question(false, link_waits, false);
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = rig.frame(vec![], covered).1;
            }
            assert_eq!(texts.iter().any(|(t, _)| t == "Send"), drawn);
            assert!(rig.local.has_question(), "it waits");
        }
    }

    /// Runs a send up to its session. The answer goes straight to the endpoint.
    fn under_way(
        rig: &mut Rig,
    ) -> (
        client::ClientWriter,
        std::sync::mpsc::Receiver<ServerMessage>,
    ) {
        rig.local.switch(true);
        let (writer, rx) = rig.program();
        let endpoint = rig.local.endpoint.as_ref().unwrap();
        endpoint.answer(endpoint.question().unwrap().ticket, true);
        rig.until(|_| match rx.try_recv() {
            Ok(ServerMessage::Ready { .. }) => Some(()),
            _ => None,
        });
        writer.data(1, 0, b"hello").unwrap();
        (writer, rx)
    }

    #[test]
    fn a_refusal_and_a_failure_reach_the_program_without_their_text() {
        let mut rig = rig();
        rig.sessions.refuse = true;
        let (_writer, rx) = under_way(&mut rig);
        assert_eq!(
            end(&mut rig, &rx),
            (SendState::Failed, Some(Reason::CannotStart))
        );
        assert_eq!(rig.copies(), 0);
        drop(rx);

        for (stopped, expected) in [
            (false, (SendState::Failed, Some(Reason::NotSent))),
            (true, (SendState::Cancelled, None)),
        ] {
            let mut rig = self::rig();
            let (_writer, rx) = under_way(&mut rig);
            rig.until(|rig| rig.sessions.running.then_some(()));
            let control = rig.sessions.started[0].2.clone();
            control.set_file_send(FileSend::NotSent("192.168.1.5 said no".into()));
            if stopped {
                control.stop();
            }
            rig.sessions.running = false;
            assert_eq!(end(&mut rig, &rx), expected);
            assert_eq!(rig.copies(), 0);
        }
    }

    /// A hidden window may draw no frame for a long time, so the session must
    /// not wait for one.
    #[test]
    fn the_session_stops_without_another_frame_of_the_window() {
        for how in ["cancel", "leave", "switch", "token"] {
            let mut rig = rig();
            let (writer, _rx) = under_way(&mut rig);
            rig.until(|rig| rig.sessions.running.then_some(()));
            let control = rig.sessions.started[0].2.clone();
            assert!(!control.is_stopped());
            match how {
                "cancel" => writer.cancel(1).unwrap(),
                "leave" => writer.disconnect(),
                "switch" => rig.local.switch(false),
                _ => rig.local.new_token(),
            }
            // No `poll` from here on.
            let end = Instant::now() + Duration::from_secs(5);
            while !control.is_stopped() {
                assert!(Instant::now() < end, "still running after: {how}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn a_program_that_leaves_and_the_switch_stop_the_session() {
        for by_switch in [false, true] {
            let mut rig = rig();
            let (writer, _rx) = under_way(&mut rig);
            rig.until(|rig| rig.sessions.running.then_some(()));
            let control = rig.sessions.started[0].2.clone();
            assert!(!control.is_stopped());
            if by_switch {
                rig.local.switch(false);
            } else {
                writer.disconnect();
            }
            rig.until(|_| control.is_stopped().then_some(()));
            assert_eq!(rig.copies(), 1, "kept till the session is over");
            rig.sessions.running = false;
            rig.local.poll(&mut rig.sessions);
            assert_eq!(rig.copies(), 0);
        }
    }
}
