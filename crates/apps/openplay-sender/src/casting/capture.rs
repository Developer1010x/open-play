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
        let source = capture.primary_source();
        // The portal does not always know the size (Second Screen, some
        // windows). AirPlay and Miracast need some number, so they get the
        // 1920x1080 guess, but the config says it is a guess and the OpenPlay
        // pipeline then neither crops nor scales to it.
        let known = source.and_then(|s| s.width.zip(s.height));
        let (width, height) = known.unwrap_or((1920, 1080));
        let mut config =
            CaptureConfig::new(capture.pipewire_fd(), node_id, width, height, framerate);
        config.size_known = known.is_some();
        config
    }
    #[cfg(target_os = "macos")]
    {
        let mut config = CaptureConfig::new(capture.width(), capture.height(), framerate);
        // A Second Screen's extra display, and not the main one.
        config.screen_index = capture.screen_index();
        config
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        CaptureConfig::new(capture.width(), capture.height(), framerate)
    }
}

/// A config for a cast with no screen (Sound Only). Nothing reads it for
/// video: the size is marked as a guess, so the request claims none.
pub(super) fn sound_only_capture_config(framerate: u32) -> CaptureConfig {
    #[cfg(target_os = "linux")]
    let mut config = CaptureConfig::new(0, 0, 1920, 1080, framerate);
    #[cfg(not(target_os = "linux"))]
    let mut config = CaptureConfig::new(1920, 1080, framerate);
    config.size_known = false;
    config
}
