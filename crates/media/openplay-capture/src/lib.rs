//! Screen capture abstraction.
//!
//! On Linux, [`CaptureSession`] asks the XDG Desktop Portal for a PipeWire
//! screencast using `ashpd`. It gives a file descriptor and node ID which
//! GStreamer's `pipewiresrc` reads from. The portal shows the desktop's own
//! permission dialog, so the first capture always needs the user's consent.
//! After that the choice is remembered across runs (see
//! [`forget_screen_choice`] to get the dialog back).
//!
//! **On macOS and Windows this crate does not capture the main screen itself.**
//! [`CaptureSession`] only reports the display size, and the capture is done by
//! GStreamer's own elements. This path is not tested.
//!
//! On macOS a "Second Screen" session also adds an extra, empty display for
//! as long as it lives (EXPERIMENTAL, through classes Apple does not
//! document: see `virtual_display.rs`). That display's pictures come from
//! this crate, as GStreamer's element gets none of them in a program with a
//! window ([`DisplayFrames`], `display_stream.rs`).

/// Capture code for each platform.
#[cfg(target_os = "linux")]
mod portal;

#[cfg(target_os = "linux")]
mod restore_token;

#[cfg(not(target_os = "linux"))]
mod desktop;

#[cfg(target_os = "macos")]
mod virtual_display;

#[cfg(target_os = "macos")]
mod display_stream;

#[cfg(target_os = "macos")]
pub use display_stream::{DisplayFrame, DisplayFrames};

// Re-export CaptureSession and helpers for the current platform.
#[cfg(target_os = "linux")]
pub use portal::{CaptureSession, CaptureSource, SessionType};

#[cfg(not(target_os = "linux"))]
pub use desktop::{CaptureSession, CaptureSource, SessionType};

use thiserror::Error;

/// Errors a capture session can return.
#[derive(Error, Debug)]
pub enum CaptureError {
    #[error("Portal error: {0}")]
    Portal(String),

    #[error("User cancelled the screen selection dialog")]
    Cancelled,

    #[error("No screens available for capture")]
    NoScreens,

    #[error("Session type not supported: {0}")]
    UnsupportedSession(String),

    #[error("Platform capture error: {0}")]
    Platform(String),

    /// A Second Screen could not be made. The text is for the user as it is.
    #[error("{0}")]
    SecondScreen(String),
}

/// Forgets the screen saved with the portal, so that the next capture shows the
/// desktop's screen-selection dialog again.
///
/// Returns `Ok(true)` if a saved choice was there and got removed, and
/// `Ok(false)` if there was nothing to remove. Platforms which never save a
/// choice always return `Ok(false)`.
pub fn forget_screen_choice() -> std::io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        restore_token::clear()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(false)
    }
}

/// Finds the current display session type. Detection works on Linux only; other platforms always return Native.
pub fn detect_session_type() -> SessionType {
    #[cfg(target_os = "linux")]
    {
        match std::env::var("XDG_SESSION_TYPE").as_deref() {
            Ok("wayland") => SessionType::Wayland,
            Ok("x11") => SessionType::X11,
            _ => SessionType::Unknown,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        SessionType::Native
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_session_type_returns_value() {
        let _session_type = detect_session_type();
    }
}
