//! The PC app: sharing and receiving in one window. With a subcommand it is a
//! command line instead (`cli.rs`), and no window opens.

mod cli;
mod local_send;
mod local_send_question;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Share,
    Receive,
    RemoteView,
}

struct App {
    config: AppConfig,
    /// Shortcuts, settings page and opening animation, around all pages.
    shell: theme::Shell,
    page: Page,
    sender: SenderApp,
    /// `None` till the user starts receiving.
    receiver: Option<ReceiverWindow>,
    /// Why receiving could not be started.
    receive_error: Option<String>,
    remote: remote_view::RemoteView,
    /// Quick Send for other programs on this computer. Off by default.
    local_send: local_send::LocalSend,
    /// The app's end of the status icon: Linux tray, macOS menu bar or Windows
    /// task bar. `None` on any other system.
    tray: Option<TrayLink>,
    /// The macOS or Windows icon itself, which must stay on this thread.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    native_tray: Option<tray_native::NativeTray>,
    /// Whether this window system can hide the window and show it again.
    can_hide: bool,
    /// Set by the tray's Quit, so the close that follows is not cancelled.
    quitting: bool,
}

impl App {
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
                self.receive_error = Some(format!("Could not start receiving: {e:#}"));
            }
        }
    }

    fn show_window(&self, ctx: &egui::Context) {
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
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
    }

    fn publish_tray_state(&mut self, ctx: &egui::Context) {
        let state = TrayState {
            casts: self.sender.running_casts(),
            receiving: self.receiver.is_some(),
            cast_request: self
                .receiver
                .as_ref()
                .is_some_and(ReceiverWindow::wants_attention),
            send_request: self.local_send.has_question(),
            screens: self.sender.receiver_choices(),
            senders: self
                .receiver
                .as_ref()
                .map(ReceiverWindow::senders)
                .unwrap_or_default(),
            muted: self.receiver.as_ref().and_then(ReceiverWindow::muted),
            quality: self.sender.quality_choices(),
            share_sound: self.sender.shares_sound(),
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
            ui.selectable_value(&mut self.page, Page::Share, "Share my screen");
            ui.selectable_value(&mut self.page, Page::Receive, "Receive");
            ui.selectable_value(&mut self.page, Page::RemoteView, "Remote view");
            if ui.button("Settings").clicked() {
                self.shell.open_settings();
            }
            if self.page == Page::Receive
                && self.receiver.is_some()
                && ui.button("Stop receiving").clicked()
            {
                // Dropping it ends all sessions and removes the mDNS entry.
                self.receiver = None;
            }
            if self.page == Page::Share && self.receiver.is_some() {
                theme::badge(ui, "Receiving is on", theme::SUCCESS);
            }
        });
        // The page is never changed for the user. A prompt which appears under a
        // finger could be approved by mistake.
        let asking = self
            .receiver
            .as_ref()
            .is_some_and(ReceiverWindow::wants_attention);
        if asking
            && self.page == Page::Share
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
        self.local_send.incoming_row(ui);
        if self.page == Page::Receive && self.sender.is_casting() {
            ui.label(
                egui::RichText::new("You are sharing your screen also")
                    .small()
                    .color(theme::WARNING),
            );
        }
    }

    /// Whether another question is open. A program's question waits for it:
    /// two at once would have their buttons in the same place.
    fn asks_something_else(&self) -> bool {
        let receiver = self.receiver.as_ref();
        another_question(
            self.sender.wants_code(),
            self.sender.link_waits(),
            receiver.is_some_and(ReceiverWindow::wants_attention),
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
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label("Show other people's screens on this computer.");
                ui.label(
                    egui::RichText::new(
                        "Others on this network can see this computer only while receiving is on.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
                ui.add_space(12.0);
                let size = egui::vec2(220.0, theme::TOUCH_TARGET);
                if theme::marked_button(
                    ui,
                    theme::Mark::Play,
                    "Start receiving",
                    theme::SUCCESS,
                    size,
                    true,
                )
                .clicked()
                {
                    self.start_receiving(ctx);
                }
                if let Some(error) = &self.receive_error {
                    ui.label(egui::RichText::new(error).color(theme::DANGER));
                }
            });
        });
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

        let fullscreen_video = self.page == Page::Receive
            && ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
            && self
                .receiver
                .as_ref()
                .is_some_and(ReceiverWindow::is_showing_video);
        if !fullscreen_video {
            egui::TopBottomPanel::top("pages").show(ctx, |ui| {
                ui.add_space(6.0);
                self.tabs(ui);
                ui.add_space(6.0);
            });
        }

        if !fullscreen_video {
            self.remote.banner(ctx);
        }

        match self.page {
            Page::RemoteView => self.remote.page(ctx),
            Page::Share => {
                self.sender.update(ctx, frame);
                // A sender may ask at any time, so keep looking.
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
            Page::Receive => match &mut self.receiver {
                Some(receiver) => receiver.update(ctx, frame),
                None => self.start_page(ctx),
            },
        }
        self.show_shell(ctx);
        let covered = self.asks_something_else();
        let controlled = self.is_controlled();
        if self.local_send.question(ctx, covered, controlled) {
            // Where the session is shown, and the receiver's code is typed.
            self.page = Page::Share;
        }
        self.publish_tray_state(ctx);
    }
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
            .with_min_inner_size([460.0, 560.0]),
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
                config,
                shell,
                page: Page::Share,
                sender,
                receiver: None,
                remote: remote_view::RemoteView::new(None, false),
                receive_error: None,
                local_send,
                tray,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                native_tray,
                can_hide,
                quitting: false,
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
    fn a_name_override_is_kept_after_validation() {
        let path = scratch_config("override");
        let mut config = AppConfig::load_or_create_at(&path).unwrap();
        config.display_name = "Studio".to_string();
        config.validate().unwrap();
        assert_eq!(config.display_name, "Studio");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
