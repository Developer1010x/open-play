//! Opens the receiver's window for the `openplay-receiver` binary: starts the
//! network side first, then runs the egui window with the shared shell.
use openplay_common::AppConfig;
use tracing::error;

use openplay_receiver as net;
use openplay_receiver::ReceiverWindow;

/// Runs the receiver app.
/// Changed settings are written to `config_path`. `locked` are the config keys
/// the administrator's file set, which the settings page shows but cannot change.
pub fn run(
    config: AppConfig,
    config_path: std::path::PathBuf,
    locked: Vec<String>,
    fullscreen: bool,
) -> anyhow::Result<()> {
    // Start discovery and signaling before the window, so mDNS is registered by
    // the time the "waiting" page shows. If it fails, we do not abort. The window
    // shows the error, because even then it is useful to tell why.
    let (net, start_error) = match net::start(&config) {
        Ok(handle) => (Some(handle), None),
        Err(e) => {
            error!("Failed to start discovery and signaling: {e:#}");
            (None, Some(format!("{e:#}")))
        }
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay Receiver")
            .with_icon(openplay_ui::window_icon(&config))
            .with_inner_size([800.0, 600.0])
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };

    eframe::run_native(
        "OpenPlay Receiver",
        native_options,
        Box::new(|cc| {
            let host = openplay_ui::Host::Receiver;
            openplay_ui::use_system_clipboard(&cc.egui_ctx);
            let shell = openplay_ui::Shell::new(&cc.egui_ctx, host, &config, config_path)
                .with_locked(locked);
            // The About page lists captions only in a build that has them.
            #[cfg(feature = "captions-whisper")]
            let shell = shell.with_live_captions();
            let window = ReceiverWindow::new(&cc.egui_ctx, config, net, fullscreen)
                .with_start_error(start_error)
                .with_room_mode(&cc.egui_ctx)
                .with_shell(shell);
            // Captions are in a build only if a packager asked for them.
            #[cfg(feature = "captions-whisper")]
            let window = window.with_whisper_captions(&cc.egui_ctx);
            Ok(Box::new(window))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}
