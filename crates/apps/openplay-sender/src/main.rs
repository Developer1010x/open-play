//! The `openplay-sender` binary: reads the command line and the config, starts
//! GStreamer and opens the sender's window.
use clap::Parser;
use tracing::{info, warn};

/// OpenPlay — Cast your screen to any AirPlay, Miracast or OpenPlay receiver.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Use this config file instead of the default one.
    #[arg(long)]
    config: Option<std::path::PathBuf>,

    /// Change the display name shown in the window and sent to AirPlay and OpenPlay receivers.
    #[arg(long)]
    name: Option<String>,

    /// Forget the remembered screen, so the next cast asks you to select the screen
    /// again (Linux only, no effect elsewhere).
    #[arg(long)]
    pick_screen: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    openplay_common::close_own_console();
    openplay_common::init_logging();

    info!("OpenPlay starting");

    openplay_pipeline::init()?;
    info!("GStreamer initialized");

    let mut config = match &args.config {
        Some(path) => openplay_common::AppConfig::load_or_create_at(path)?,
        None => openplay_common::AppConfig::load_or_create()?,
    };

    if let Some(name) = &args.name {
        config.display_name = name.clone();
    }

    // Validate again after CLI overrides. `--name ""` is as invalid as an empty
    // display_name in the file, and only this check catches it.
    config.validate()?;

    openplay_common::ensure_dirs()?;

    if args.pick_screen {
        match openplay_capture::forget_screen_choice() {
            Ok(true) => info!("Forgot the remembered screen; the next cast will ask again"),
            Ok(false) => info!("No remembered screen to forget"),
            Err(e) => warn!(%e, "Could not forget the remembered screen"),
        }
    }

    let config_path = args
        .config
        .unwrap_or_else(openplay_common::AppConfig::default_path);
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay")
            .with_icon(openplay_ui::window_icon(&config))
            .with_inner_size([480.0, 760.0])
            .with_min_inner_size([420.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "OpenPlay",
        native_options,
        Box::new(|cc| {
            let host = openplay_ui::Host::Sender;
            openplay_ui::use_system_clipboard(&cc.egui_ctx);
            let shell = openplay_ui::Shell::new(&cc.egui_ctx, host, &config, config_path);
            let app = openplay_sender::SenderApp::new(cc, config).with_shell(shell);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}
