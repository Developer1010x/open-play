/// Pixels to cut from each edge before encoding, to share only part of a screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// Minimum width or height that must remain after cropping.
const MIN_CROPPED: u32 = 64;

impl Crop {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// Restricts the crop to what a `width` x `height` picture can spare. Uses
    /// even steps, since 4:2:0 video cannot be cut at an odd pixel.
    pub fn fitted(&self, width: u32, height: u32) -> Self {
        let fit = |near: u32, far: u32, size: u32| {
            let spare = size.saturating_sub(MIN_CROPPED);
            let near = near.min(spare) & !1;
            (near, far.min(spare - near) & !1)
        };
        let (left, right) = fit(self.left, self.right, width);
        let (top, bottom) = fit(self.top, self.bottom, height);
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// Size to which a `width` x `height` picture must be scaled so that its height
/// is within `max_height`. `None` if it is already small enough.
pub fn scaled_size(width: u32, height: u32, max_height: u32) -> Option<(u32, u32)> {
    if height <= max_height || height == 0 {
        return None;
    }
    // Sizes must be even for 4:2:0 video.
    let scaled = (u64::from(width) * u64::from(max_height) / u64::from(height)) as u32;
    Some((scaled & !1, max_height & !1))
}

/// Capture settings given to the GStreamer pipeline builders, same for all platforms.
///
/// On Linux, capture goes through XDG Desktop Portal and PipeWire, so the source
/// element (`pipewiresrc`) needs the PipeWire fd and node ID.
///
/// On Windows and macOS, GStreamer's own capture elements
/// (`d3d11screencapturesrc` / `avfvideosrc`) capture directly, so no fd is needed.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Width of video in pixels.
    pub width: u32,
    /// Height of video in pixels.
    pub height: u32,
    /// Framerate we want.
    pub framerate: u32,
    /// False when `width` and `height` are a guess (the portal gave no size,
    /// as with a Second Screen or some windows). The pipeline then neither
    /// crops nor scales to a fixed size, as the numbers would be wrong.
    pub size_known: bool,
    /// Edges to cut. Only the OpenPlay pipeline applies this.
    pub crop: Crop,
    /// Scale down a taller picture to this height, to save CPU and network on
    /// weak machines. Only the OpenPlay pipeline applies this.
    pub max_height: Option<u32>,
    /// Size to ask the source for, for a Second Screen. A virtual monitor
    /// takes the size its PipeWire consumer negotiates, so this sets the size
    /// of the new screen. `None` asks for 1280x720 and takes what comes.
    pub virtual_size: Option<(u32, u32)>,
    /// PipeWire file descriptor from XDG Desktop Portal (Linux only).
    #[cfg(target_os = "linux")]
    pub pw_fd: i32,
    /// PipeWire node ID of the capture stream (Linux only).
    #[cfg(target_os = "linux")]
    pub node_id: u32,
}

impl CaptureConfig {
    /// Makes a CaptureConfig for Linux, with PipeWire fd and node_id.
    #[cfg(target_os = "linux")]
    pub fn new(pw_fd: i32, node_id: u32, width: u32, height: u32, framerate: u32) -> Self {
        Self {
            width,
            height,
            framerate,
            size_known: true,
            crop: Crop::default(),
            max_height: None,
            virtual_size: None,
            pw_fd,
            node_id,
        }
    }

    /// Makes a CaptureConfig for Windows/macOS.
    /// Width and height are used for the pipeline caps. The GStreamer source
    /// element uses the real screen resolution and may override them.
    #[cfg(not(target_os = "linux"))]
    pub fn new(width: u32, height: u32, framerate: u32) -> Self {
        Self {
            width,
            height,
            framerate,
            size_known: true,
            crop: Crop::default(),
            max_height: None,
            virtual_size: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tall_picture_is_scaled_down() {
        assert_eq!(scaled_size(3840, 2160, 720), Some((1280, 720)));
        assert_eq!(scaled_size(1366, 768, 720), Some((1280, 720)));
        assert_eq!(scaled_size(1280, 720, 720), None);
    }

    #[test]
    fn a_crop_is_even_and_never_removes_the_whole_picture() {
        let huge = Crop {
            left: 5000,
            top: 11,
            right: 5000,
            bottom: 3,
        };
        let fitted = huge.fitted(1920, 1080);
        assert_eq!(fitted.left, 1856);
        assert_eq!(fitted.right, 0);
        assert_eq!((fitted.top, fitted.bottom), (10, 2));
    }
}
