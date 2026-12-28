//! Stream parameters announced by the phone. Untrusted: checked, never fixed up.

use thiserror::Error;

pub const MIN_WIDTH: u32 = 160;
pub const MAX_WIDTH: u32 = 3840;
pub const MIN_HEIGHT: u32 = 120;
pub const MAX_HEIGHT: u32 = 2160;
pub const MIN_FPS: u32 = 1;
pub const MAX_FPS: u32 = 60;
pub const MIN_BITRATE_KBPS: u32 = 100;
pub const MAX_BITRATE_KBPS: u32 = 50_000;

/// The only codec. Anything else is refused, not converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
}

impl Codec {
    /// `"h264"` in any ASCII case. Nothing else.
    pub fn parse(s: &str) -> Result<Self, ParamError> {
        if s.eq_ignore_ascii_case("h264") {
            Ok(Codec::H264)
        } else {
            Err(ParamError::Codec)
        }
    }
}

/// Why announced stream parameters were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ParamError {
    #[error("only H.264 is accepted")]
    Codec,
    #[error("the width is outside {MIN_WIDTH}..={MAX_WIDTH}")]
    Width,
    #[error("the height is outside {MIN_HEIGHT}..={MAX_HEIGHT}")]
    Height,
    #[error("the width and height must be even numbers")]
    Odd,
    #[error("the frame rate is outside {MIN_FPS}..={MAX_FPS}")]
    Fps,
    #[error("the bit rate is outside {MIN_BITRATE_KBPS}..={MAX_BITRATE_KBPS} kbit/s")]
    Bitrate,
}

/// A checked set of stream parameters. Only [`StreamParams::new`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamParams {
    codec: Codec,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
}

impl StreamParams {
    /// Checks what the phone announced. A value outside the limits is an error.
    pub fn new(
        codec: &str,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
    ) -> Result<Self, ParamError> {
        let codec = Codec::parse(codec)?;
        if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) {
            return Err(ParamError::Width);
        }
        if !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
            return Err(ParamError::Height);
        }
        // 4:2:0 H.264 cannot carry an odd size.
        if (width | height) & 1 != 0 {
            return Err(ParamError::Odd);
        }
        if !(MIN_FPS..=MAX_FPS).contains(&fps) {
            return Err(ParamError::Fps);
        }
        if !(MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(&bitrate_kbps) {
            return Err(ParamError::Bitrate);
        }
        Ok(Self {
            codec,
            width,
            height,
            fps,
            bitrate_kbps,
        })
    }
    pub fn codec(&self) -> Codec {
        self.codec
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn fps(&self) -> u32 {
        self.fps
    }
    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> StreamParams {
        StreamParams::new("h264", 1280, 720, 30, 4000).unwrap()
    }

    #[test]
    fn accepts_a_normal_stream_and_the_bounds() {
        assert_eq!(ok().width(), 1280);
        assert!(
            StreamParams::new("H264", MIN_WIDTH, MIN_HEIGHT, MIN_FPS, MIN_BITRATE_KBPS).is_ok()
        );
        assert!(
            StreamParams::new("h264", MAX_WIDTH, MAX_HEIGHT, MAX_FPS, MAX_BITRATE_KBPS).is_ok()
        );
    }

    #[test]
    fn refuses_other_codecs() {
        for c in ["vp8", "h265", "", "h264 ", "h26４"] {
            assert_eq!(
                StreamParams::new(c, 1280, 720, 30, 4000),
                Err(ParamError::Codec)
            );
        }
    }

    #[test]
    fn refuses_zero_huge_and_just_outside_values_without_clamping() {
        let p = |w, h, f, b| StreamParams::new("h264", w, h, f, b);
        assert_eq!(p(0, 720, 30, 4000), Err(ParamError::Width));
        assert_eq!(p(MIN_WIDTH - 2, 720, 30, 4000), Err(ParamError::Width));
        assert_eq!(p(MAX_WIDTH + 2, 720, 30, 4000), Err(ParamError::Width));
        assert_eq!(p(u32::MAX, 720, 30, 4000), Err(ParamError::Width));
        assert_eq!(p(1280, 0, 30, 4000), Err(ParamError::Height));
        assert_eq!(p(1280, MAX_HEIGHT + 2, 30, 4000), Err(ParamError::Height));
        assert_eq!(p(1280, 720, 0, 4000), Err(ParamError::Fps));
        assert_eq!(p(1280, 720, MAX_FPS + 1, 4000), Err(ParamError::Fps));
        assert_eq!(p(1280, 720, 30, 0), Err(ParamError::Bitrate));
        assert_eq!(
            p(1280, 720, 30, MAX_BITRATE_KBPS + 1),
            Err(ParamError::Bitrate)
        );
        assert_eq!(p(1280, 720, 30, u32::MAX), Err(ParamError::Bitrate));
    }

    #[test]
    fn refuses_odd_sizes() {
        assert_eq!(
            StreamParams::new("h264", 1281, 720, 30, 4000),
            Err(ParamError::Odd)
        );
        assert_eq!(
            StreamParams::new("h264", 1280, 721, 30, 4000),
            Err(ParamError::Odd)
        );
    }
}
