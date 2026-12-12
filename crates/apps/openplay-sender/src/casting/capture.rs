//! Choosing an encoder, and turning a capture into a pipeline config.

use super::*;

/// Selects the H.264 encoder for a cast.
///
/// `force_sw_encode` comes directly from `config.toml`. It is for debugging
/// hardware encoder problems, so we do not probe the registry at all. Otherwise
/// we probe, and use x264 if no hardware encoder is found.
pub(super) fn select_encoder(force_sw_encode: bool) -> EncoderType {
    if force_sw_encode {
        info!("force_sw_encode is set, skipping hardware encoder probe");
        return EncoderType::X264;
    }

    probe_best_encoder().unwrap_or_else(|_| {
        warn!("No HW encoder found, falling back to x264");
        EncoderType::X264
    })
}

pub(super) fn make_capture_config(capture: &CaptureSession, framerate: u32) -> CaptureConfig {
    #[cfg(target_os = "linux")]
    {
        let node_id = capture.primary_source().map(|s| s.node_id).unwrap_or(0);
        let width = capture
            .primary_source()
            .and_then(|s| s.width)
            .unwrap_or(1920);
        let height = capture
            .primary_source()
            .and_then(|s| s.height)
            .unwrap_or(1080);
        CaptureConfig::new(capture.pipewire_fd(), node_id, width, height, framerate)
    }
    #[cfg(not(target_os = "linux"))]
    {
        CaptureConfig::new(capture.width(), capture.height(), framerate)
    }
}
