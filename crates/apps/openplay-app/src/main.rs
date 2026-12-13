//! The PC app: sharing and receiving in one window. With a subcommand it is a
//! command line instead (`cli.rs`), and no window opens.

mod cli;

use clap::Parser;
use openplay_common::AppConfig;
use openplay_receiver::ReceiverWindow;
use openplay_sender::SenderApp;
use openplay_ui as theme;
use tracing::{error, info, warn};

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
}

struct App {
    config: AppConfig,
    page: Page,
    sender: SenderApp,
    /// `None` till the user starts receiving.
    receiver: Option<ReceiverWindow>,
    /// Why receiving could not be started.
    receive_error: Option<String>,
}

impl App {
    fn start_receiving(&mut self, ctx: &egui::Context) {
        match openplay_receiver::start(&self.config) {
            Ok(net) => {
                let window = ReceiverWindow::new(ctx, self.config.clone(), Some(net), false);
                self.receiver = Some(window);
                self.receive_error = None;
            }
            Err(e) => {
                error!("Could not start receiving: {e:#}");
                self.receive_error = Some(format!("Could not start receiving: {e:#}"));
            }
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.page, Page::Share, "Share my screen");
            ui.selectable_value(&mut self.page, Page::Receive, "Receive");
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
                .button("Someone wants to cast to this computer — show")
                .clicked()
        {
            self.page = Page::Receive;
        }
        if self.page == Page::Receive && self.sender.is_casting() {
            ui.label(
                egui::RichText::new("You are sharing your screen also")
                    .small()
                    .color(theme::WARNING),
            );
        }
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
                if theme::primary_button(ui, "Start receiving", theme::SUCCESS, size, true)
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
        // Casting carries on while the other page is shown.
        self.sender.poll();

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

        match self.page {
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
    }
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if args.command.is_some() {
        cli::init_logging();
    } else {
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

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay")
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
            Ok(Box::new(App {
                config,
                page: Page::Share,
                sender,
                receiver: None,
                receive_error: None,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}
