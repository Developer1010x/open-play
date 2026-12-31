//! Debugging aid of the receiver: with `OPENPLAY_DUMP_FRAME=<file>` set, one decoded
//! frame every two seconds is measured, logged and written small to `<file>` as a PPM.
//!
//! A green or grey picture can come from the sender, the network, the decoder
//! or the conversion to RGBA, and the log lines of a cast do not tell which.
//! This shows what really left the decode chain, without a person at the
//! screen. Off unless the variable is set; nothing is written anywhere else.
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::receiver_pipeline::VideoFrame;

/// The environment variable which names the file.
pub const DUMP_FRAME_ENV: &str = "OPENPLAY_DUMP_FRAME";

/// Time between two dumps.
const EVERY: Duration = Duration::from_secs(2);

/// Longest side of the picture written, in pixels.
const LONGEST_SIDE: u32 = 320;

/// Mean and spread of each colour of a frame, from every 16th pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameColours {
    /// Mean of red, green and blue, 0 to 255.
    pub mean: [f64; 3],
    /// Standard deviation of red, green and blue.
    pub deviation: [f64; 3],
}

impl FrameColours {
    /// Measures `frame`. `None` for a frame with no pixel.
    pub fn of(frame: &VideoFrame) -> Option<Self> {
        let mut sum = [0f64; 3];
        let mut squares = [0f64; 3];
        let mut count = 0f64;
        for pixel in frame.rgba.as_chunks::<4>().0.iter().step_by(16) {
            for c in 0..3 {
                let v = f64::from(pixel[c]);
                sum[c] += v;
                squares[c] += v * v;
            }
            count += 1.0;
        }
        if count == 0.0 {
            return None;
        }
        let mean = sum.map(|s| s / count);
        let mut deviation = [0f64; 3];
        for c in 0..3 {
            deviation[c] = (squares[c] / count - mean[c] * mean[c]).max(0.0).sqrt();
        }
        Some(Self { mean, deviation })
    }

    /// Whether this is the picture a decoder paints when it has no data: one
    /// flat colour with far more green than red and blue (Y, U and V all zero
    /// is RGB 0,135,0).
    pub fn is_flat_green(&self) -> bool {
        let [r, g, b] = self.mean;
        self.deviation.iter().all(|d| *d < 8.0) && g > r + 60.0 && g > b + 60.0
    }
}

/// Writes frames to the file named by [`DUMP_FRAME_ENV`].
pub(crate) struct FrameDump {
    path: PathBuf,
    last: Mutex<Option<Instant>>,
}

impl FrameDump {
    /// `None` unless the variable is set to a path.
    pub(crate) fn from_env() -> Option<Self> {
        let path = std::env::var_os(DUMP_FRAME_ENV).filter(|p| !p.is_empty())?;
        Some(Self {
            path: PathBuf::from(path),
            last: Mutex::new(None),
        })
    }

    /// Measures and writes `frame` if the last dump is old enough.
    pub(crate) fn offer(&self, frame: &VideoFrame) {
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|at| at.elapsed() < EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let Some(colours) = FrameColours::of(frame) else {
            return;
        };
        let round = |v: [f64; 3]| v.map(|x| x.round() as u32);
        info!(
            width = frame.width,
            height = frame.height,
            mean_rgb = ?round(colours.mean),
            deviation_rgb = ?round(colours.deviation),
            flat_green = colours.is_flat_green(),
            "Decoded frame measured"
        );
        let (width, height, pixels) = small_rgb(frame);
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        ppm.extend_from_slice(&pixels);
        // Written beside the file and renamed, so a reader never sees half of one.
        let mut partial = self.path.clone().into_os_string();
        partial.push(".part");
        let written =
            std::fs::write(&partial, ppm).and_then(|()| std::fs::rename(&partial, &self.path));
        if let Err(e) = written {
            warn!(%e, "Could not write the frame dump");
        }
    }
}

/// `frame` scaled down to at most [`LONGEST_SIDE`] by taking the nearest pixel, as packed RGB.
fn small_rgb(frame: &VideoFrame) -> (u32, u32, Vec<u8>) {
    let longest = frame.width.max(frame.height).max(1);
    let step = longest.div_ceil(LONGEST_SIDE).max(1);
    let (width, height) = ((frame.width / step).max(1), (frame.height / step).max(1));
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let at = ((y * step * frame.width + x * step) * 4) as usize;
            match frame.rgba.get(at..at + 3) {
                Some(rgb) => pixels.extend_from_slice(rgb),
                None => pixels.extend_from_slice(&[0, 0, 0]),
            }
        }
    }
    (width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, rgba: [u8; 4]) -> VideoFrame {
        VideoFrame {
            width,
            height,
            rgba: rgba.repeat((width * height) as usize),
        }
    }

    #[test]
    fn the_colour_of_missing_data_is_told_from_a_real_picture() {
        // What Y = U = V = 0 becomes in RGB.
        let green = FrameColours::of(&flat(64, 64, [0, 135, 0, 255])).unwrap();
        assert!(green.is_flat_green(), "{green:?}");
        // A flat grey or white screen is not green.
        for grey in [0u8, 128, 255] {
            let c = FrameColours::of(&flat(64, 64, [grey, grey, grey, 255])).unwrap();
            assert!(!c.is_flat_green(), "{c:?}");
        }
        // A picture with green in it, and other things, is not flat.
        let mut mixed = flat(64, 64, [0, 200, 0, 255]);
        for pixel in mixed.rgba.as_chunks_mut::<4>().0.iter_mut().skip(1024) {
            *pixel = [250, 250, 250, 255];
        }
        let c = FrameColours::of(&mixed).unwrap();
        assert!(!c.is_flat_green(), "{c:?}");
        assert!(FrameColours::of(&flat(0, 0, [0; 4])).is_none());
    }

    #[test]
    fn a_dumped_frame_is_small_and_keeps_its_colours() {
        let frame = flat(3420, 2224, [10, 20, 30, 255]);
        let (width, height, pixels) = small_rgb(&frame);
        assert!(width <= LONGEST_SIDE && height <= LONGEST_SIDE);
        assert_eq!((width, height), (310, 202));
        assert_eq!(pixels.len(), (width * height * 3) as usize);
        assert!(pixels.as_chunks::<3>().0.iter().all(|p| *p == [10, 20, 30]));
        // A small frame is written as it is.
        assert_eq!(small_rgb(&flat(4, 2, [1, 2, 3, 255])).0, 4);
    }
}
