//! Capture session for Windows and macOS: it only reads the primary display's size.
//! GStreamer's own capture elements do the capture itself. On macOS it can also
//! hold the extra display of a "Second Screen" (`virtual_display.rs`).
// Capture support for non-Linux platforms.
//
// On Windows and macOS, GStreamer's capture elements do the actual screen capture
// (d3d11screencapturesrc on Windows, avfvideosrc/screencapturesrc on macOS).
// This CaptureSession only reads the screen resolution, so that the pipeline can
// be configured correctly before capture starts.

#[cfg(target_os = "macos")]
use crate::virtual_display::{DisplaySpec, VirtualDisplay, CANNOT};
use crate::CaptureError;
use tracing::info;

/// Placeholder session type for non-Linux platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    /// Native capture of the platform (portal not needed).
    Native,
}

/// Details of a display to be captured.
#[derive(Debug, Clone)]
pub struct CaptureSource {
    /// Display index (0 = primary).
    pub display_index: u32,
    /// Width in pixels.
    pub width: Option<u32>,
    /// Height in pixels.
    pub height: Option<u32>,
}

/// Capture session handle for non-Linux platforms.
///
/// On Windows/macOS we use GStreamer's built-in capture elements
/// (d3d11screencapturesrc, avfvideosrc) directly, so no portal or PipeWire fd is
/// needed. This struct only holds the screen resolution for configuring the pipeline.
pub struct CaptureSession {
    sources: Vec<CaptureSource>,
    /// The extra display of a Second Screen. It is there as long as this
    /// session: dropping the session takes it away.
    #[cfg(target_os = "macos")]
    second_screen: Option<VirtualDisplay>,
}

impl CaptureSession {
    /// A second screen needs a virtual monitor from the desktop, which only
    /// the Linux portal and macOS give. On Windows it always fails.
    #[cfg(not(target_os = "macos"))]
    pub async fn start_second_screen(_size: Option<(u32, u32)>) -> Result<Self, CaptureError> {
        Err(CaptureError::Portal(
            "A second screen is only available on Linux and on a Mac for now".to_string(),
        ))
    }

    /// Adds a new, empty display of `size` pixels (1920x1080 if `None`) to
    /// this Mac and makes it the one to capture, so the receiver shows an
    /// extra screen rather than a copy of this one. The display is removed
    /// when the session is closed or dropped.
    ///
    /// EXPERIMENTAL: it uses classes of macOS that Apple does not document.
    /// Where they are missing this fails with [`CaptureError::SecondScreen`]
    /// and nothing is added. It may block for up to a few seconds while macOS
    /// lists the new display.
    #[cfg(target_os = "macos")]
    pub async fn start_second_screen(size: Option<(u32, u32)>) -> Result<Self, CaptureError> {
        let screen = VirtualDisplay::create(&DisplaySpec::for_size(size))?;
        // Without its place among the screens only the main display could be
        // captured, which would be a mirror. `screen` is dropped, and the
        // new screen with it.
        let display_index = screen.screen_index().ok_or_else(|| {
            tracing::warn!(id = screen.id(), "AppKit does not list the extra screen");
            CaptureError::SecondScreen(CANNOT.to_string())
        })?;
        let (width, height) = screen.size();
        info!(
            id = screen.id(),
            display_index, width, height, "Second Screen capture session ready"
        );
        Ok(Self {
            sources: vec![CaptureSource {
                display_index,
                width: Some(width),
                height: Some(height),
            }],
            second_screen: Some(screen),
        })
    }

    /// For a Second Screen: the place of its display in `[NSScreen screens]`,
    /// which is the `device-index` of GStreamer's `avfvideosrc`. `None` for a
    /// plain capture, which takes the main display.
    #[cfg(target_os = "macos")]
    pub fn screen_index(&self) -> Option<u32> {
        self.second_screen.as_ref()?;
        self.primary_source().map(|s| s.display_index)
    }

    /// Starts a session by reading the primary display resolution.
    pub async fn start() -> Result<Self, CaptureError> {
        let (width, height) = query_primary_display_size();
        info!(
            width,
            height, "Desktop capture session ready (native GStreamer source)"
        );

        Ok(Self {
            sources: vec![CaptureSource {
                display_index: 0,
                width: Some(width),
                height: Some(height),
            }],
            #[cfg(target_os = "macos")]
            second_screen: None,
        })
    }

    /// Ends the session. GStreamer's own elements do the capture, so there is
    /// nothing to close but a Second Screen's display on macOS, which goes
    /// away as the session is dropped here.
    pub async fn close(self) {}

    /// The primary capture source.
    pub fn primary_source(&self) -> Option<&CaptureSource> {
        self.sources.first()
    }

    /// All the capture sources.
    pub fn sources(&self) -> &[CaptureSource] {
        &self.sources
    }

    /// Width of the primary display.
    pub fn width(&self) -> u32 {
        self.primary_source().and_then(|s| s.width).unwrap_or(1920)
    }

    /// Height of the primary display.
    pub fn height(&self) -> u32 {
        self.primary_source().and_then(|s| s.height).unwrap_or(1080)
    }
}

/// Reads the primary display resolution using platform APIs.
fn query_primary_display_size() -> (u32, u32) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN);
            let h = GetSystemMetrics(SM_CYSCREEN);
            if w > 0 && h > 0 {
                return (w as u32, h as u32);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        // We declare CoreGraphics directly instead of using a wrapper crate.
        // It is only six symbols, less than adding a dependency, and the
        // framework is not needed anywhere else.
        //
        // We need the *pixel* dimensions. `CGDisplayPixelsWide` gives points,
        // which on a Retina display is about half the real pixel width. If we
        // encode at that size, every Mac cast silently gets half resolution.
        // `CGDisplayModeGetPixelWidth` gives the backing pixels, so we try it
        // first. The points API is only a fallback when the mode cannot be
        // read at all.
        type CGDirectDisplayID = u32;
        enum CGDisplayMode {}
        type CGDisplayModeRef = *mut CGDisplayMode;

        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGMainDisplayID() -> CGDirectDisplayID;
            fn CGDisplayPixelsWide(display: CGDirectDisplayID) -> usize;
            fn CGDisplayPixelsHigh(display: CGDirectDisplayID) -> usize;
            fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
            fn CGDisplayModeGetPixelWidth(mode: CGDisplayModeRef) -> usize;
            fn CGDisplayModeGetPixelHeight(mode: CGDisplayModeRef) -> usize;
            fn CGDisplayModeRelease(mode: CGDisplayModeRef);
        }

        // SAFETY: every call takes a display id which CoreGraphics itself gave.
        // `CGDisplayCopyDisplayMode` follows the Copy rule, so we own the
        // returned mode and release it on both exits. We check for null first,
        // as CoreGraphics returns null if the display goes away in the middle
        // of the call.
        unsafe {
            let display = CGMainDisplayID();

            let mode = CGDisplayCopyDisplayMode(display);
            if !mode.is_null() {
                let w = CGDisplayModeGetPixelWidth(mode);
                let h = CGDisplayModeGetPixelHeight(mode);
                CGDisplayModeRelease(mode);
                if w > 0 && h > 0 {
                    return (w as u32, h as u32);
                }
            }

            let w = CGDisplayPixelsWide(display);
            let h = CGDisplayPixelsHigh(display);
            if w > 0 && h > 0 {
                return (w as u32, h as u32);
            }
        }
    }

    // Default fallback. The GStreamer source will use the actual resolution.
    (1920, 1080)
}
