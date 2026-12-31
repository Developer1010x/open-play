//! The PC app: sharing and receiving in one window. With a subcommand it is a
//! command line instead (`cli.rs`), and no window opens.

mod cli;
pub(crate) mod errors;
#[cfg(target_os = "windows")]
mod hide_windows;
#[cfg(test)]
mod layout_tests;
pub(crate) mod local_send;
mod local_send_question;
#[cfg(test)]
mod made_up;
mod remote_view;
mod remote_view_model;
mod shortcut_actions;
#[cfg(target_os = "linux")]
mod tray;
mod tray_model;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tray_native;

use clap::Parser;
use openplay_common::AppConfig;
use openplay_receiver::ReceiverWindow;
use openplay_sender::SenderApp;
use openplay_ui as theme;
use tracing::{error, info, warn};
use tray_model::{CloseAction, TrayCommand, TrayLink, TrayState};

/// OpenPlay — Share your screen, or show other screens on this computer.
///
/// With no command, the window opens.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Option<cli::Command>,

    /// Use this config file instead of the default one.
    #[arg(long, global = true)]
    config: Option<std::path::PathBuf>,

    /// Change the name by which other devices see this computer.
    #[arg(long, global = true)]
    name: Option<String>,

    /// Forget the remembered screen, so the next cast asks again (Linux only).
    #[arg(long, global = true)]
    pick_screen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// "What do you want to do?", till one of the others was opened once.
    Welcome,
    Share,
    Receive,
    RemoteView,
}

/// The page last open, among what the window remembers by itself.
const PAGE: &str = "page";

impl Page {
    /// The word a page is remembered by. The welcome page is not.
    fn id(self) -> Option<&'static str> {
        match self {
            Page::Welcome => None,
            Page::Share => Some("share"),
            Page::Receive => Some("receive"),
            Page::RemoteView => Some("remote_view"),
        }
    }

    /// The page to open on. Anything not known is taken as a first start.
    fn from_remembered(word: Option<&str>) -> Self {
        [Page::Share, Page::Receive, Page::RemoteView]
            .into_iter()
            .find(|page| word.is_some() && page.id() == word)
            .unwrap_or(Page::Welcome)
    }
}

pub(crate) struct App {
    pub(crate) config: AppConfig,
    /// Shortcuts, settings page and opening animation, around all pages.
    pub(crate) shell: theme::Shell,
    pub(crate) page: Page,
    pub(crate) sender: SenderApp,
    /// `None` till the user starts receiving.
    pub(crate) receiver: Option<ReceiverWindow>,
    /// Whether a device waits for an answer on the Receive page, in this frame.
    pub(crate) device_asks: bool,
    /// Why receiving could not be started.
    pub(crate) receive_error: Option<theme::Problem>,
    pub(crate) remote: remote_view::RemoteView,
    /// Quick Send for other programs on this computer. Off by default.
    pub(crate) local_send: local_send::LocalSend,
    /// The app's end of the status icon: Linux tray, macOS menu bar or Windows
    /// task bar. `None` on any other system.
    pub(crate) tray: Option<TrayLink>,
    /// The macOS or Windows icon itself, which must stay on this thread.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) native_tray: Option<tray_native::NativeTray>,
    /// Hides the window so that it still runs. `None` if it has no handle.
    #[cfg(target_os = "windows")]
    pub(crate) hideable: Option<hide_windows::HideableWindow>,
    /// Whether this window system can hide the window and show it again.
    pub(crate) can_hide: bool,
    /// Set by the tray's Quit, so the close that follows is not cancelled.
    pub(crate) quitting: bool,
}

impl App {
    /// The window on the page it was last on, with no status icon.
    pub(crate) fn new(
        config: AppConfig,
        shell: theme::Shell,
        sender: SenderApp,
        local_send: local_send::LocalSend,
    ) -> Self {
        App {
            page: Page::from_remembered(shell.remembered(PAGE)),
            config,
            shell,
            sender,
            receiver: None,
            device_asks: false,
            receive_error: None,
            local_send,
            remote: remote_view::RemoteView::new(None, false),
            tray: None,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            native_tray: None,
            #[cfg(target_os = "windows")]
            hideable: None,
            can_hide: false,
            quitting: false,
        }
    }

    fn start_receiving(&mut self, ctx: &egui::Context) {
        match openplay_receiver::start(&self.config) {
            Ok(net) => {
                let window = ReceiverWindow::new(ctx, self.config.clone(), Some(net), false);
                // Captions are in a build only if a packager asked for them.
                #[cfg(feature = "captions-whisper")]
                let window = window.with_whisper_captions(ctx);
                self.receiver = Some(window);
                self.receive_error = None;
            }
            Err(e) => {
                error!("Could not start receiving: {e:#}");
                self.receive_error = Some(errors::receiving(&format!("{e:#}")));
            }
        }
    }

    /// Takes the window off the screen, to be brought back by the tray.
    fn hide_window(&self, ctx: &egui::Context) {
        // A window that is really hidden never runs `update` again on Windows.
        #[cfg(target_os = "windows")]
        {
            let hidden = self.hideable.as_ref().map(|window| window.hide());
            if !matches!(hidden, Some(Ok(()))) {
                warn!("The window could not be hidden, so it is minimised: {hidden:?}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        #[cfg(not(target_os = "windows"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn show_window(&self, ctx: &egui::Context) {
        #[cfg(target_os = "windows")]
        if let Some(Err(e)) = self.hideable.as_ref().map(|window| window.show()) {
            warn!("The window could not be shown again: {e}");
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // On Wayland the app may neither un-minimise nor raise its own window
        // (winit ignores both), so ask the desktop to flag it instead; the
        // shell then shows "OpenPlay is ready" and a click brings it forward.
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    /// Acts on what was clicked in the tray. Nothing here answers a cast
    /// request: the most the tray can do is show the window with the prompt.
    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &self.tray else { return };
        let commands: Vec<TrayCommand> = tray.commands.try_iter().collect();
        for command in commands {
            match command {
                TrayCommand::OpenWindow => self.show_window(ctx),
                TrayCommand::OpenToCast => {
                    self.page = Page::Share;
                    self.show_window(ctx);
                }
                TrayCommand::OpenSettings => {
                    self.shell.open_settings();
                    self.show_window(ctx);
                }
                TrayCommand::ShowShortcuts => {
                    self.shell.open_shortcuts();
                    self.show_window(ctx);
                }
                TrayCommand::StopCast(key) => self.sender.stop_cast_to(&key),
                TrayCommand::StopAllCasts => self.sender.stop_all_casts(),
                TrayCommand::SetQuality(index) => self.sender.choose_quality(index),
                TrayCommand::SetShareSound(on) => self.sender.set_shares_sound(on),
                TrayCommand::SetPauseNotifications(on) => {
                    self.sender.set_pauses_notifications(on);
                }
                TrayCommand::DisconnectSender(connection) => {
                    if let Some(receiver) = &self.receiver {
                        receiver.disconnect_sender(connection);
                    }
                }
                TrayCommand::SetMuted(muted) => {
                    if let Some(receiver) = &self.receiver {
                        receiver.set_muted(muted);
                    }
                }
                TrayCommand::SelectScreen(key) => {
                    self.sender.select_receiver(&key);
                    self.page = Page::Share;
                    self.show_window(ctx);
                }
                TrayCommand::ShowCastPrompt => {
                    self.page = Page::Receive;
                    self.show_window(ctx);
                }
                TrayCommand::SetReceiving(true) => {
                    if self.receiver.is_none() {
                        self.start_receiving(ctx);
                    }
                    if self.receive_error.is_some() {
                        self.page = Page::Receive;
                        self.show_window(ctx);
                    }
                }
                // Dropping it ends all sessions and removes the mDNS entry.
                TrayCommand::SetReceiving(false) => self.receiver = None,
                TrayCommand::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Closing the window hides it while the tray can bring it back.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let tray_visible = self.tray.as_ref().is_some_and(TrayLink::is_visible);
        match tray_model::close_action(self.quitting, tray_visible, self.can_hide) {
            CloseAction::Quit => {}
            CloseAction::Hide => {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_window(ctx);
            }
        }
    }

    fn publish_tray_state(&mut self, ctx: &egui::Context) {
        let state = TrayState {
            casts: self.sender.running_casts(),
            receiving: self.receiver.is_some(),
            cast_request: self.receiver_asks(),
            send_request: self.local_send.has_question(),
            screens: self.sender.receiver_choices(),
            senders: self
                .receiver
                .as_ref()
                .map(ReceiverWindow::senders)
                .unwrap_or_default(),
            muted: self.receiver.as_ref().and_then(ReceiverWindow::muted),
            quality: self.sender.quality_choices(),
            share_sound: openplay_pipeline::system_audio_supported()
                .then(|| self.sender.shares_sound()),
            pause_notifications: self.sender.pauses_notifications(),
            icon: self.shell.icon(),
        };
        if let Some(tray) = &mut self.tray {
            tray.publish(state);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if let Some(native) = &mut self.native_tray {
                native.pump();
            }
            // Keep the icon current while the window is hidden.
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (page, label) in [(Page::Share, "Share"), (Page::Receive, "Receive")] {
                let label = egui::RichText::new(label).size(18.0);
                let tab = ui.selectable_value(&mut self.page, page, label);
                if self.page == page {
                    // Known by a line too, and not by its colour alone.
                    let line = egui::Stroke::new(3.0_f32, theme::TEXT);
                    let across = tab.rect.shrink(12.0).x_range();
                    ui.painter().hline(across, tab.rect.bottom() - 6.0, line);
                }
            }
            self.more_menu(ui);
            if self.page == Page::Receive
                && self.receiver.is_some()
                && ui.button("Stop receiving").clicked()
            {
                // Dropping it ends all sessions and removes the mDNS entry.
                self.receiver = None;
            }
        });
        // Nothing comes or goes above an open prompt: its buttons must not move.
        if self.prompt_is_shown() {
            return;
        }
        self.waiting_device(ui);
        self.local_send.incoming_row(ui);
        if self.page != Page::Receive && self.receiver.is_some() {
            ui.label(egui::RichText::new("Receiving is on").color(theme::SUCCESS));
        }
        if self.page != Page::Share && self.sender.is_casting() {
            ui.label(egui::RichText::new("You are sharing your screen now").color(theme::WARNING));
        }
    }

    fn more_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(egui::RichText::new("More").size(18.0), |ui| {
            if ui.button("Remote view").clicked() {
                self.page = Page::RemoteView;
                ui.close_menu();
            }
            self.shell.menu_items(ui);
        });
    }

    /// Whether the receiver's prompt is on screen now.
    fn prompt_is_shown(&self) -> bool {
        self.page == Page::Receive && self.device_asks
    }

    /// The button that leads to an open question, on every page but the one it is
    /// on.
    fn waiting_device(&mut self, ui: &mut egui::Ui) {
        // The page is never changed for the user. A prompt which appears under a
        // finger could be approved by mistake.
        let asking = self.device_asks;
        if asking
            && self.page != Page::Receive
            && ui
                .button("A device is waiting for an answer — show")
                .clicked()
        {
            self.page = Page::Receive;
        }
        if self.page != Page::Share
            && self.sender.link_waits()
            && ui.button("A link is waiting — show").clicked()
        {
            self.page = Page::Share;
        }
        if self.page != Page::Share
            && self.sender.wants_code()
            && ui.button("The other screen shows a code — show").clicked()
        {
            self.page = Page::Share;
        }
        let to = program_waits_behind(
            self.page,
            self.local_send.has_question(),
            self.sender.wants_code() || self.sender.link_waits(),
            asking,
        );
        if let Some(page) = to {
            if ui
                .button("A program is waiting for an answer — show")
                .on_hover_text("Its question comes after the one that is open now")
                .clicked()
            {
                self.page = page;
            }
        }
    }

    /// The same buttons over a video that fills the screen, where there are no tabs.
    /// Not while the receiver asks something: nothing may lie over that.
    fn over_video(&mut self, ctx: &egui::Context) {
        let waits = self.sender.wants_code() || self.sender.link_waits();
        if !waits || self.device_asks {
            return;
        }
        // On the left: in the middle and on the right the receiver says who
        // controls this computer.
        egui::Area::new(egui::Id::new("waits-over-video"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(16.0, 16.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| self.waiting_device(ui));
            });
    }

    /// The very first page: which of the two things OpenPlay is for.
    fn welcome_page(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                theme::follow_focus(ui);
                theme::column(ui, |ui| {
                    ui.horizontal(|ui| {
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| self.more_menu(ui));
                    });
                    self.waiting_device(ui);
                    self.local_send.incoming_row(ui);
                    ui.add_space((ctx.screen_rect().height() * 0.06).min(80.0));
                    ui.vertical_centered(|ui| {
                        theme::icon::picture(ui, 64.0);
                        ui.label(
                            egui::RichText::new("What do you want to do?")
                                .size(24.0)
                                .strong(),
                        );
                    });
                    ui.add_space(12.0);
                    for (page, title, about) in [
                        (
                            Page::Share,
                            "Share this screen",
                            "Others see it on their screen.",
                        ),
                        (
                            Page::Receive,
                            "Show another screen here",
                            "This computer shows what somebody else shares.",
                        ),
                    ] {
                        if theme::choice_button(ui, title, about).clicked() {
                            self.page = page;
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        });
    }

    fn receiver_asks(&self) -> bool {
        let receiver = self.receiver.as_ref();
        receiver.is_some_and(ReceiverWindow::wants_attention)
    }

    /// Whether another question is open. A program's question waits for it:
    /// two at once would have their buttons in the same place.
    fn asks_something_else(&self) -> bool {
        another_question(
            self.sender.wants_code(),
            self.sender.link_waits(),
            self.receiver_asks(),
        )
    }

    /// Whether another device controls this computer now.
    fn is_controlled(&self) -> bool {
        let receiver = self.receiver.as_ref();
        receiver.is_some_and(ReceiverWindow::is_controlled)
    }

    /// Whether a program's question is on screen.
    fn asks_local_send(&self) -> bool {
        self.local_send.has_question() && !self.asks_something_else()
    }

    fn start_page(&mut self, ctx: &egui::Context) {
        // In a bar of its own, so that it is in sight at every window size.
        egui::TopBottomPanel::bottom("start").show(ctx, |ui| {
            ui.add_space(8.0);
            theme::column(ui, |ui| {
                let size = egui::vec2(ui.available_width(), 56.0);
                let text = "Start receiving";
                if theme::marked_button(ui, theme::Mark::Play, text, theme::SUCCESS, size, true)
                    .clicked()
                {
                    self.start_receiving(ctx);
                }
            });
            ui.add_space(8.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                theme::follow_focus(ui);
                theme::column(ui, |ui| {
                    if self.receive_error.as_ref().is_some_and(|e| e.show(ui)) {
                        self.receive_error = None;
                    }
                    ui.add_space((ctx.screen_rect().height() * 0.15).min(160.0));
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new("Show another screen here")
                                .size(22.0)
                                .strong(),
                        );
                        ui.label("Press Start receiving. Then share from the other device.");
                        ui.label("Others can find this computer only while receiving is on.");
                    });
                });
            });
        });
    }

    /// Everything in the window. `receive` draws the receiving half, which needs
    /// the window's own frame.
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        receive: &mut dyn FnMut(&mut ReceiverWindow, &egui::Context),
    ) {
        let fullscreen_video = self.page == Page::Receive
            && ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
            && self
                .receiver
                .as_ref()
                .is_some_and(ReceiverWindow::is_showing_video);
        if !fullscreen_video {
            // The first page asks one question, so it has no tabs.
            if self.page != Page::Welcome {
                egui::TopBottomPanel::top("pages").show(ctx, |ui| {
                    ui.add_space(6.0);
                    self.tabs(ui);
                    ui.add_space(6.0);
                });
            }
            if !self.prompt_is_shown() {
                self.remote.banner(ctx);
            }
        }

        match self.page {
            Page::Welcome => self.welcome_page(ctx),
            Page::RemoteView => self.remote.page(ctx),
            Page::Share => {
                self.sender.show(ctx);
                // A sender may ask at any time, so keep looking.
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
            Page::Receive => match &mut self.receiver {
                Some(receiver) => receive(receiver, ctx),
                None => self.start_page(ctx),
            },
        }
        if fullscreen_video {
            self.over_video(ctx);
        }
        // Whoever opened it: the welcome page, a tab, the status icon or a key.
        if let Some(page) = self.page.id() {
            self.shell.remember(PAGE, page);
        }
        self.show_shell(ctx);
        let covered = self.asks_something_else();
        let controlled = self.is_controlled();
        if self.local_send.question(ctx, covered, controlled) {
            // Where the session is shown, and the receiver's code is typed.
            self.page = Page::Share;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.handle_tray(ctx);
        self.handle_close(ctx);
        // Casting carries on while the other page is shown.
        self.sender.poll();
        self.local_send.poll(&mut self.sender);
        // Keys are for buttons of the page below, not for the question over it.
        if self.asks_local_send() {
            theme::block_button_keys(ctx);
        }
        // Text from the other device goes on the clipboard on the next frame,
        // whichever page is on screen; one text per frame across both sides
        // (`openplay_ui::clipboard_free`), the other waits. A hidden window
        // may run no frame until it is shown.
        self.sender.take_arrived_clipboard(ctx);
        if let Some(receiver) = &mut self.receiver {
            receiver.take_arrived_clipboard(ctx);
        }
        // A remote screen being viewed is announced on every page.
        self.remote.poll(ctx);
        // The receiver's own timers (the iPhone and Mac code) keep running
        // while another page is shown. Dropping it stops them.
        if let Some(receiver) = &mut self.receiver {
            receiver.poll_background(ctx);
        }
        self.sender.set_controlled(self.is_controlled());
        self.handle_shortcuts(ctx);
        self.device_asks = self.receiver_asks();
        self.show(ctx, &mut |receiver, ctx| receiver.update(ctx, frame));
        self.publish_tray_state(ctx);
    }
}

/// A program's question is over every page, but it waits for one that is open
/// already. Gives the page of that one, to be answered first. Nothing on that page
/// itself: a new line there would move its buttons under a finger.
fn program_waits_behind(page: Page, program: bool, code: bool, device: bool) -> Option<Page> {
    let first = match (device, code) {
        (true, _) => Page::Receive,
        (false, true) => Page::Share,
        (false, false) => return None,
    };
    let answering = (page == Page::Receive && device) || (page == Page::Share && code);
    (program && !answering).then_some(first)
}

/// Whether a question of the two sides is open: a code to type, a link that
/// waits for Open, or anything the receiver asks.
fn another_question(code: bool, link: bool, receiver: bool) -> bool {
    code || link || receiver
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if args.command.is_some() {
        cli::init_logging();
    } else {
        openplay_common::close_own_console();
        openplay_common::init_logging();
    }

    info!("OpenPlay starting");
    openplay_pipeline::init()?;

    let mut config = match &args.config {
        Some(path) => AppConfig::load_or_create_at(path)?,
        None => AppConfig::load_or_create()?,
    };
    if let Some(name) = &args.name {
        config.display_name = name.clone();
    }
    // Validate again after the overrides: `--name ""` passes the file's check.
    config.validate()?;
    openplay_common::ensure_dirs()?;

    if args.pick_screen {
        if let Err(e) = openplay_capture::forget_screen_choice() {
            warn!(%e, "Could not forget the remembered screen");
        }
    }

    if let Some(command) = args.command {
        return cli::run(command, config);
    }

    let config_path = args.config.unwrap_or_else(AppConfig::default_path);
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay")
            .with_icon(theme::window_icon(&config))
            .with_inner_size([560.0, 800.0])
            .with_min_inner_size([420.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "OpenPlay",
        native_options,
        Box::new(|cc| {
            let sender = SenderApp::new(cc, config.clone());
            theme::apply_touch_sizes(&cc.egui_ctx);
            theme::use_system_clipboard(&cc.egui_ctx);
            let local_send = local_send::LocalSend::new(
                &cc.egui_ctx,
                sender.runtime(),
                &config,
                config_path.clone(),
            );
            let shell = theme::Shell::new(&cc.egui_ctx, theme::Host::App, &config, config_path);
            // The About page lists captions only in a build that has them.
            #[cfg(feature = "captions-whisper")]
            let shell = shell.with_live_captions();
            #[cfg(target_os = "linux")]
            let tray = Some(tray::start(&cc.egui_ctx));
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let (tray, native_tray) = {
                let (link, native) = tray_native::start(&cc.egui_ctx);
                (Some(link), native)
            };
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            let tray: Option<TrayLink> = None;
            let can_hide = tray_model::can_hide_window(
                std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
                std::env::var("WAYLAND_SOCKET").ok().as_deref(),
            );
            if tray.is_some() && !can_hide {
                info!(
                    "On Wayland the window cannot be hidden, so closing it quits; \
                     the status icon works while it is open"
                );
            }
            Ok(Box::new(App {
                tray,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                native_tray,
                #[cfg(target_os = "windows")]
                hideable: hide_windows::HideableWindow::of(cc),
                can_hide,
                ..App::new(config, shell, sender, local_send)
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(std::iter::once("openplay").chain(args.iter().copied()))
    }

    /// A config path in a fresh directory of its own.
    fn scratch_config(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openplay-app-test-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn no_arguments_open_the_window_with_no_overrides() {
        let args = parse(&[]).unwrap();
        assert!(args.command.is_none());
        assert!(args.config.is_none() && args.name.is_none() && !args.pick_screen);
    }

    #[test]
    fn global_flags_work_before_and_after_the_subcommand() {
        let before = parse(&["--name", "Desk", "list"]).unwrap();
        let after = parse(&["list", "--name", "Desk"]).unwrap();
        assert_eq!(before.name.as_deref(), Some("Desk"));
        assert_eq!(after.name.as_deref(), Some("Desk"));
        assert!(before.command.is_some() && after.command.is_some());

        let a = parse(&[
            "cast",
            "--to",
            "tv",
            "--config",
            "/x/c.toml",
            "--pick-screen",
        ])
        .unwrap();
        assert_eq!(a.config.as_deref(), Some(std::path::Path::new("/x/c.toml")));
        assert!(a.pick_screen);
    }

    #[test]
    fn an_empty_name_parses_and_is_caught_by_the_second_validation() {
        // `--name ""` is legal to clap, which is why `main` validates again.
        let args = parse(&["--name", ""]).unwrap();
        assert_eq!(args.name.as_deref(), Some(""));
        let config = AppConfig {
            display_name: args.name.unwrap(),
            ..AppConfig::default()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn a_first_run_writes_defaults_and_a_later_run_reads_them_back() {
        let path = scratch_config("first-run");
        let _ = std::fs::remove_file(&path);
        let first = AppConfig::load_or_create_at(&path).unwrap();
        assert!(path.exists(), "defaults are written");
        let second = AppConfig::load_or_create_at(&path).unwrap();
        assert_eq!(first.display_name, second.display_name);
        assert_eq!(first.port, second.port);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_hand_edited_bad_config_is_an_error_not_a_silent_default() {
        let path = scratch_config("bad");
        std::fs::write(&path, "display_name = \"\"\n").unwrap();
        assert!(AppConfig::load_or_create_at(&path).is_err());
        std::fs::write(&path, "this is not toml = = =").unwrap();
        assert!(AppConfig::load_or_create_at(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_last_page_is_opened_again_and_anything_odd_is_a_first_start() {
        for page in [Page::Share, Page::Receive, Page::RemoteView] {
            assert_eq!(Page::from_remembered(page.id()), page);
        }
        for odd in [None, Some(""), Some("shared"), Some("welcome")] {
            assert_eq!(Page::from_remembered(odd), Page::Welcome, "{odd:?}");
        }
    }

    #[test]
    fn a_program_that_waits_is_said_on_every_page_but_that_of_the_open_question() {
        let to = program_waits_behind;
        for page in [Page::Welcome, Page::Share, Page::RemoteView] {
            assert_eq!(to(page, true, false, true), Some(Page::Receive));
            assert_eq!(to(page, false, false, true), None);
            // Nothing else is open: the question itself is on screen.
            assert_eq!(to(page, true, false, false), None);
        }
        for page in [Page::Welcome, Page::Receive, Page::RemoteView] {
            assert_eq!(to(page, true, true, false), Some(Page::Share));
        }
        assert_eq!(to(Page::Receive, true, false, true), None);
        assert_eq!(to(Page::Share, true, true, true), None);
    }

    #[test]
    fn a_name_override_is_kept_after_validation() {
        let path = scratch_config("override");
        let mut config = AppConfig::load_or_create_at(&path).unwrap();
        config.display_name = "Studio".to_string();
        config.validate().unwrap();
        assert_eq!(config.display_name, "Studio");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
