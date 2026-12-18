use openplay_common::AppConfig;
use tracing::error;

use openplay_receiver as net;
use openplay_receiver::ReceiverWindow;

/// Runs the receiver app.
pub fn run(config: AppConfig, fullscreen: bool) -> anyhow::Result<()> {
    // Start discovery and signaling before the window, so mDNS is registered by
    // the time the "waiting" page shows. If it fails, we do not abort. The window
    // shows the error, because even then it is useful to tell why.
    let net = match net::start(&config) {
        Ok(handle) => Some(handle),
        Err(e) => {
            error!("Failed to start discovery and signaling: {e:#}");
            None
        }
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay Receiver")
            .with_inner_size([800.0, 600.0])
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };

    eframe::run_native(
        "OpenPlay Receiver",
        native_options,
        Box::new(|cc| {
            let window = ReceiverWindow::new(&cc.egui_ctx, config, net, fullscreen)
                .with_room_mode(&cc.egui_ctx);
            // Captions are in a build only if a packager asked for them.
            #[cfg(feature = "captions-whisper")]
            let window = window.with_whisper_captions(&cc.egui_ctx);
            Ok(Box::new(window))
        }),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}
