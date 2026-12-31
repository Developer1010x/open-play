//! What a pipeline is told about the capture: `CaptureConfig` (size, framerate and,
//! on Linux, the PipeWire fd and node ID), `Crop`, and the size after scaling down.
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
    /// True when nothing is cut from any edge.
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
    /// Size to ask for first when `virtual_size` is not set, if the source
    /// leaves the size to us. See [`CaptureConfig::fit_screen`].
    pub preferred_size: Option<(u32, u32)>,
    /// PipeWire file descriptor from XDG Desktop Portal (Linux only).
    #[cfg(target_os = "linux")]
    pub pw_fd: i32,
    /// PipeWire node ID of the capture stream (Linux only).
    #[cfg(target_os = "linux")]
    pub node_id: u32,
    /// Which display to capture (macOS only), as a `CGDirectDisplayID`. `None`
    /// is the main display, captured by GStreamer's own element. A Second
    /// Screen sets it to the extra display it made, whose pictures are taken
    /// by `display_source.rs`, `width` x `height` pixels each.
    #[cfg(target_os = "macos")]
    pub display_id: Option<u32>,
}

/// Above this height a receiver's screen is halved (a whole number of screen
/// pixels for each one sent, so still sharp): encoding and decoding more than
/// this in software or on a phone is what makes a cast lag.
const TALLEST_SENT: u32 = 1200;

/// The screen taken for a receiver that does not say its own (a desktop
/// receiver, whose window can be any size, and older ones). Every H.264
/// decoder in use takes this size, and a laptop's whole Retina screen
/// (3420x2224) sent as it is was four times the pixels: one keyframe of it was
/// hundreds of packets, and a receiver that lost part of each showed no
/// picture at all.
const UNSAID_SCREEN: (u32, u32) = (1920, 1080);

impl CaptureConfig {
    /// Fits the picture inside [`UNSAID_SCREEN`], for a receiver that did not
    /// say its screen. Never enlarges, and a smaller `max_height` asked by the
    /// user stays. A Second Screen is left alone: its size is asked of the
    /// source (see `source_size_filter`), not scaled.
    pub fn fit_unsaid_screen(&mut self) {
        self.fit_screen(UNSAID_SCREEN, false);
    }

    /// Fits the picture to a receiver's `screen` (pixels, held sideways), so
    /// that nothing is sent which the receiver would only scale down again.
    ///
    /// * Second Screen: the new monitor is as big as the screen, one pixel for
    ///   one pixel, unless a size was picked by hand.
    /// * Else the picture is scaled down to fit inside the screen, never up. A
    ///   smaller `max_height` asked by the user stays.
    pub fn fit_screen(&mut self, screen: (u32, u32), second_screen: bool) {
        let (mut width, mut height) = screen;
        while height > TALLEST_SENT {
            width /= 2;
            height /= 2;
        }
        let (width, height) = ((width & !1).max(2), (height & !1).max(2));
        if second_screen {
            if self.virtual_size.is_none() {
                self.preferred_size = Some((width, height));
                // Scaling it down again would blur what now fits exactly.
                self.max_height = None;
            }
            return;
        }
        let limit = if self.size_known {
            let crop = self.crop.fitted(self.width, self.height);
            let across = self.width.saturating_sub(crop.left + crop.right).max(1);
            let down = self.height.saturating_sub(crop.top + crop.bottom).max(1);
            // An upright picture is watched on an upright phone.
            let (width, height) = if down > across {
                (height, width)
            } else {
                (width, height)
            };
            let by_width = u64::from(width) * u64::from(down) / u64::from(across);
            height.min(u32::try_from(by_width).unwrap_or(height)) & !1
        } else {
            height
        };
        let limit = limit.max(2);
        self.max_height = Some(self.max_height.map_or(limit, |asked| asked.min(limit)));
    }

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
            preferred_size: None,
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
            preferred_size: None,
            #[cfg(target_os = "macos")]
            display_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(width: u32, height: u32) -> CaptureConfig {
        #[cfg(target_os = "linux")]
        return CaptureConfig::new(0, 0, width, height, 30);
        #[cfg(not(target_os = "linux"))]
        CaptureConfig::new(width, height, 30)
    }

    /// The size sent for a `from` picture to a `to` screen.
    fn sent(from: (u32, u32), to: (u32, u32), asked: Option<u32>) -> (u32, u32) {
        let mut c = screen(from.0, from.1);
        c.max_height = asked;
        c.fit_screen(to, false);
        scaled_size(from.0, from.1, c.max_height.unwrap()).unwrap_or(from)
    }

    #[test]
    fn a_picture_fits_inside_every_screen_and_is_never_enlarged() {
        let tablet = (1280, 800);
        assert_eq!(sent((1920, 1080), tablet, None), (1280, 720));
        assert_eq!(sent((3420, 2224), tablet, None), (1230, 800));
        assert_eq!(sent((1280, 720), tablet, None), (1280, 720));
        assert_eq!(sent((800, 600), tablet, None), (800, 600));
        // What the user asked for stays if it is smaller.
        assert_eq!(sent((1920, 1080), tablet, Some(480)), (852, 480));
        // An upright picture gets the long side of the screen as its height.
        assert_eq!(sent((1080, 1920), tablet, None), (720, 1280));
        for from in [
            (1920, 1080),
            (1366, 768),
            (2560, 1600),
            (3420, 2224),
            (3440, 1440),
            (1080, 2400),
        ] {
            for to in [
                (1280, 800),
                (1920, 1080),
                (1920, 1200),
                (2400, 1080),
                (3200, 1440),
                (3840, 2160),
                (854, 480),
            ] {
                let (w, h) = sent(from, to, None);
                let (long, short) = (w.max(h), w.min(h));
                assert!(
                    long <= to.0 && short <= to.1,
                    "{from:?} on {to:?} is {w}x{h}"
                );
                assert!(h % 2 == 0, "{from:?} on {to:?} is {w}x{h}");
            }
        }
    }

    /// A receiver that does not say its screen (the desktop one) must not be
    /// sent a whole 3420x2224 screen: the laptop that got one showed green.
    #[test]
    fn a_receiver_that_says_no_screen_gets_at_most_1920_by_1080() {
        let sent = |from: (u32, u32), asked: Option<u32>| {
            let mut c = screen(from.0, from.1);
            c.max_height = asked;
            c.fit_unsaid_screen();
            scaled_size(from.0, from.1, c.max_height.unwrap()).unwrap_or(from)
        };
        assert_eq!(sent((3420, 2224), None), (1660, 1080));
        assert_eq!(sent((3840, 2160), None), (1920, 1080));
        assert_eq!(sent((2560, 1600), None), (1728, 1080));
        // Wider than 16:9: the width is what limits it.
        assert_eq!(sent((3440, 1440), None), (1914, 802));
        // Never enlarged, and nothing changes for a screen that fits.
        assert_eq!(sent((1920, 1080), None), (1920, 1080));
        assert_eq!(sent((1366, 768), None), (1366, 768));
        // An upright picture keeps its long side as the height.
        assert_eq!(sent((1080, 2400), None), (864, 1920));
        // What the user asked for stays if it is smaller, and only then.
        assert_eq!(sent((3420, 2224), Some(720)), (1106, 720));
        assert_eq!(sent((3420, 2224), Some(2224)), (1660, 1080));
        for from in [(3420, 2224), (5120, 2880), (2880, 1800), (1080, 2400)] {
            let (w, h) = sent(from, None);
            assert!(w.max(h) <= 1920 && w.min(h) <= 1080, "{from:?}: {w}x{h}");
            assert!(w % 2 == 0 && h % 2 == 0, "{from:?}: {w}x{h}");
        }
    }

    #[test]
    fn a_second_screen_is_as_big_as_the_receivers_screen() {
        let second = |to, picked, asked| {
            let mut c = screen(1920, 1080);
            c.size_known = false;
            c.virtual_size = picked;
            c.max_height = asked;
            c.fit_screen(to, true);
            (c.preferred_size, c.max_height)
        };
        // Exactly the tablet's pixels, also in the Light quality.
        assert_eq!(
            second((1280, 800), None, Some(720)),
            (Some((1280, 800)), None)
        );
        assert_eq!(second((1920, 1200), None, None), (Some((1920, 1200)), None));
        // Too many pixels to keep up with: two by two for each one sent.
        assert_eq!(second((3840, 2160), None, None), (Some((1920, 1080)), None));
        assert_eq!(second((3200, 1440), None, None), (Some((1600, 720)), None));
        // A size picked by hand is kept.
        assert_eq!(
            second((1280, 800), Some((1920, 1080)), Some(720)),
            (None, Some(720))
        );
    }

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
