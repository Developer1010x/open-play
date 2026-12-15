//! The RGBA picture a VNC server's screen is decoded into.

use std::fmt;

use crate::Error;

/// A rectangle inside a [`Frame`], in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    /// The smallest region containing both.
    pub(crate) fn union(self, other: Region) -> Region {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Region {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// One picture of the remote screen: `width * height * 4` bytes, RGBA, no row
/// padding, alpha always 255. Same layout as the receiver's `VideoFrame`, so
/// the receiver can copy it into its `FrameSlot` and use `sequence` the way it
/// uses the slot's own counter.
///
/// `sequence` goes up by one for every update that changed the picture. It
/// starts at 0, which means "nothing decoded yet".
///
/// `Debug` prints sizes only. The pixels are the contents of someone's screen
/// and must not reach a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub sequence: u64,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

impl Frame {
    /// A black, opaque frame. The caller has already checked the size against
    /// its limits, so the allocation is bounded.
    pub(crate) fn black(width: u32, height: u32) -> Frame {
        let mut rgba = vec![0u8; width as usize * height as usize * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Frame {
            width,
            height,
            rgba,
            sequence: 0,
        }
    }

    fn check(&self, r: Region) -> Result<(), Error> {
        let right = r.x.checked_add(r.width);
        let bottom = r.y.checked_add(r.height);
        match (right, bottom) {
            (Some(right), Some(bottom))
                if r.width > 0 && r.height > 0 && right <= self.width && bottom <= self.height =>
            {
                Ok(())
            }
            _ => Err(Error::BadRectangle),
        }
    }

    /// Writes `data` (4 bytes per pixel, the fourth ignored) into `r`.
    pub(crate) fn blit(&mut self, r: Region, data: &[u8]) -> Result<(), Error> {
        self.check(r)?;
        let row_bytes = r.width as usize * 4;
        if data.len() != row_bytes * r.height as usize {
            return Err(Error::BadRectangle);
        }
        for (row, src) in data.chunks_exact(row_bytes).enumerate() {
            let start = ((r.y as usize + row) * self.width as usize + r.x as usize) * 4;
            let dst = &mut self.rgba[start..start + row_bytes];
            dst.copy_from_slice(src);
            for px in dst.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Ok(())
    }

    /// Copies the pixels of `src` to `dst` (the same size), correctly when the
    /// two overlap: rows are visited in the order which never reads a row that
    /// was already overwritten, and each row is a `memmove`.
    pub(crate) fn copy(&mut self, dst: Region, src: Region) -> Result<(), Error> {
        self.check(dst)?;
        self.check(src)?;
        if dst.width != src.width || dst.height != src.height {
            return Err(Error::BadRectangle);
        }
        let stride = self.width as usize * 4;
        let row_bytes = dst.width as usize * 4;
        let one = |row: usize, buf: &mut [u8]| {
            let from = (src.y as usize + row) * stride + src.x as usize * 4;
            let to = (dst.y as usize + row) * stride + dst.x as usize * 4;
            buf.copy_within(from..from + row_bytes, to);
        };
        let rows = dst.height as usize;
        if dst.y > src.y {
            (0..rows).rev().for_each(|row| one(row, &mut self.rgba));
        } else {
            (0..rows).for_each(|row| one(row, &mut self.rgba));
        }
        Ok(())
    }

    /// A new size. The old picture is dropped: the server repaints after a resize.
    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        let sequence = self.sequence;
        *self = Frame::black(width, height);
        self.sequence = sequence;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: u32, y: u32, width: u32, height: u32) -> Region {
        Region {
            x,
            y,
            width,
            height,
        }
    }

    /// 4x4 frame whose pixel (x, y) has red = y * 4 + x.
    fn numbered() -> Frame {
        let mut f = Frame::black(4, 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                let i = ((y * 4 + x) * 4) as usize;
                f.rgba[i] = (y * 4 + x) as u8;
            }
        }
        f
    }

    fn red(f: &Frame) -> Vec<u8> {
        f.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn blit_forces_alpha_opaque() {
        let mut f = Frame::black(2, 1);
        f.blit(r(1, 0, 1, 1), &[9, 8, 7, 0]).unwrap();
        assert_eq!(f.rgba, vec![0, 0, 0, 255, 9, 8, 7, 255]);
    }

    #[test]
    fn blit_rejects_wrong_length_and_out_of_bounds() {
        let mut f = Frame::black(2, 2);
        assert!(f.blit(r(0, 0, 2, 2), &[0; 15]).is_err());
        assert!(f.blit(r(1, 1, 2, 1), &[0; 8]).is_err());
        assert!(f.blit(r(u32::MAX, 0, 2, 1), &[0; 8]).is_err());
        assert!(f.blit(r(0, 0, 0, 1), &[]).is_err());
    }

    #[test]
    fn copy_overlapping_down_right_does_not_smear() {
        let mut f = numbered();
        // Move the top-left 3x3 block one pixel down and right.
        f.copy(r(1, 1, 3, 3), r(0, 0, 3, 3)).unwrap();
        assert_eq!(
            red(&f),
            vec![0, 1, 2, 3, 4, 0, 1, 2, 8, 4, 5, 6, 12, 8, 9, 10]
        );
    }

    #[test]
    fn copy_overlapping_up_left_does_not_smear() {
        let mut f = numbered();
        f.copy(r(0, 0, 3, 3), r(1, 1, 3, 3)).unwrap();
        assert_eq!(
            red(&f),
            vec![5, 6, 7, 3, 9, 10, 11, 7, 13, 14, 15, 11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn copy_overlapping_same_row_shifts_correctly() {
        let mut f = numbered();
        f.copy(r(1, 0, 3, 1), r(0, 0, 3, 1)).unwrap();
        assert_eq!(&red(&f)[..4], &[0, 0, 1, 2]);
        let mut f = numbered();
        f.copy(r(0, 0, 3, 1), r(1, 0, 3, 1)).unwrap();
        assert_eq!(&red(&f)[..4], &[1, 2, 3, 3]);
    }

    #[test]
    fn copy_rejects_bad_rectangles() {
        let mut f = numbered();
        assert!(f.copy(r(2, 2, 3, 3), r(0, 0, 3, 3)).is_err());
        assert!(f.copy(r(0, 0, 3, 3), r(2, 2, 3, 3)).is_err());
        assert!(f.copy(r(0, 0, 2, 2), r(0, 0, 3, 3)).is_err());
        assert_eq!(red(&f), red(&numbered()), "a refused copy changes nothing");
    }

    #[test]
    fn debug_has_sizes_not_pixels() {
        let mut f = Frame::black(2, 1);
        f.rgba[0] = 0xAB;
        f.rgba[1] = 0xCD;
        let text = format!("{f:?} {f:#?}");
        assert!(text.contains("width") && text.contains("sequence"));
        assert!(!text.contains("171") && !text.contains("205") && !text.contains("0xAB"));
        assert!(!text.contains("rgba"));
    }
}
