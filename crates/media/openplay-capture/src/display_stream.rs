//! macOS: the pictures of one display, straight from CoreGraphics
//! (`CGDisplayStream`), for the extra display of a "Second Screen".
//!
//! GStreamer's `avfvideosrc` cannot be used for that display. It captures
//! through AVFoundation, which sets up an OpenGL context for the display, and
//! in a program that has a window that fails for a display added after the
//! program started: the capture starts, reports no error and never gives a
//! picture (macOS 26.7, 31 December 2026; `com.apple.cmio` logs
//! "CGLChoosePixelFormat() returned NULL", "SetupScreenCapture returned
//! false"). `CGDisplayStream` needs no OpenGL.
//!
//! A display stream sends a picture when the screen changes and nothing in
//! between, so whoever takes the pictures must repeat the last one to keep a
//! frame rate.

use std::ffi::{c_char, c_void};

use block2::RcBlock;
use tracing::{debug, warn};

use crate::CaptureError;

type CGDisplayStreamRef = *mut c_void;
type IOSurfaceRef = *mut c_void;
type CFTypeRef = *const c_void;

/// `kCGDisplayStreamFrameStatusFrameComplete`: the handler got a new picture.
const FRAME_COMPLETE: i32 = 0;
/// The four-character code `'BGRA'`.
const BGRA: i32 = 0x4247_5241;
/// Bytes of one BGRA pixel.
const BYTES_PER_PIXEL: usize = 4;
/// `kIOSurfaceLockReadOnly`.
const LOCK_READ_ONLY: u32 = 1;
/// `kCFNumberDoubleType`.
const CF_NUMBER_DOUBLE: isize = 13;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGDisplayStreamShowCursor: CFTypeRef;
    static kCGDisplayStreamMinimumFrameTime: CFTypeRef;
    fn CGDisplayStreamCreateWithDispatchQueue(
        display: u32,
        output_width: usize,
        output_height: usize,
        pixel_format: i32,
        properties: CFTypeRef,
        queue: *mut c_void,
        handler: &block2::Block<dyn Fn(i32, u64, IOSurfaceRef, *mut c_void)>,
    ) -> CGDisplayStreamRef;
    fn CGDisplayStreamStart(stream: CGDisplayStreamRef) -> i32;
    fn CGDisplayStreamStop(stream: CGDisplayStreamRef) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFNumberCreate(allocator: CFTypeRef, kind: isize, value: *const c_void) -> CFTypeRef;
    fn CFRelease(object: CFTypeRef);
}

#[link(name = "IOSurface", kind = "framework")]
extern "C" {
    fn IOSurfaceLock(surface: IOSurfaceRef, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(surface: IOSurfaceRef, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceGetBaseAddress(surface: IOSurfaceRef) -> *mut c_void;
    fn IOSurfaceGetBytesPerRow(surface: IOSurfaceRef) -> usize;
    fn IOSurfaceGetWidth(surface: IOSurfaceRef) -> usize;
    fn IOSurfaceGetHeight(surface: IOSurfaceRef) -> usize;
}

extern "C" {
    /// libdispatch, part of libSystem.
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

/// One picture of the display: `height` rows of `width` BGRA pixels, each row
/// `stride` bytes apart in `bgra`. Only valid inside the callback.
#[derive(Debug, Clone, Copy)]
pub struct DisplayFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub bgra: &'a [u8],
}

impl DisplayFrame<'_> {
    /// The pixels with no bytes between the rows: `width * height * 4` bytes.
    /// `None` if `bgra` is shorter than the sizes say.
    pub fn packed(&self) -> Option<Vec<u8>> {
        let row = self.width as usize * BYTES_PER_PIXEL;
        if row == 0 || self.stride < row {
            return None;
        }
        let mut pixels = Vec::with_capacity(row * self.height as usize);
        for at in 0..self.height as usize {
            let start = at * self.stride;
            pixels.extend_from_slice(self.bgra.get(start..start + row)?);
        }
        Some(pixels)
    }
}

/// The running stream of one display's pictures. Dropping it stops them.
pub struct DisplayFrames {
    stream: CGDisplayStreamRef,
    queue: *mut c_void,
}

// SAFETY: the stream and the queue are only started in `start` and stopped
// and released in `drop`, each from one thread at a time (there is no
// `Sync`), and CoreGraphics and libdispatch objects may be released from any
// thread.
unsafe impl Send for DisplayFrames {}

impl DisplayFrames {
    /// Starts sending the pictures of display `display` (a
    /// `CGDirectDisplayID`), `size` pixels each, to `on_frame`, at most
    /// `framerate` a second and only when the screen changed. The pointer is
    /// drawn into the picture. `on_frame` runs on a thread of the stream's
    /// own.
    pub fn start(
        display: u32,
        size: (u32, u32),
        framerate: u32,
        on_frame: impl Fn(DisplayFrame<'_>) + Send + 'static,
    ) -> Result<Self, CaptureError> {
        let cannot = |what: &str| CaptureError::Platform(format!("display stream: {what}"));
        let handler = RcBlock::new(
            move |status: i32, _time: u64, surface: IOSurfaceRef, _update: *mut c_void| {
                if status != FRAME_COMPLETE || surface.is_null() {
                    return;
                }
                with_locked(surface, &on_frame);
            },
        );
        // SAFETY: plain CoreFoundation and libdispatch calls with arguments
        // of the types their headers give. The two keys are constants of
        // CoreGraphics that live for ever; the dictionary retains its values,
        // so the number is released here; the stream retains the dictionary's
        // contents, the queue and (by copying it) the block, so the
        // dictionary is released right after the stream is made. The label
        // is a NUL-terminated string that libdispatch copies.
        unsafe {
            let queue = dispatch_queue_create(c"org.openplay.display-stream".as_ptr(), {
                std::ptr::null()
            });
            if queue.is_null() {
                return Err(cannot("no queue"));
            }
            let shortest = 1.0f64 / f64::from(framerate.max(1));
            let shortest = CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_DOUBLE,
                (&raw const shortest).cast(),
            );
            let keys = [kCGDisplayStreamShowCursor, kCGDisplayStreamMinimumFrameTime];
            let values = [kCFBooleanTrue, shortest];
            let properties = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            if !shortest.is_null() {
                CFRelease(shortest);
            }
            let stream = CGDisplayStreamCreateWithDispatchQueue(
                display,
                size.0 as usize,
                size.1 as usize,
                BGRA,
                properties,
                queue,
                &handler,
            );
            if !properties.is_null() {
                CFRelease(properties);
            }
            if stream.is_null() {
                dispatch_release(queue);
                return Err(cannot("macOS made none for this display"));
            }
            let made = Self { stream, queue };
            let error = CGDisplayStreamStart(stream);
            if error != 0 {
                // `made` is dropped, which releases the stream and the queue.
                return Err(cannot(&format!("did not start (CGError {error})")));
            }
            let id = display;
            debug!(id, ?size, framerate, "Display stream started");
            Ok(made)
        }
    }
}

impl Drop for DisplayFrames {
    fn drop(&mut self) {
        // SAFETY: `stream` and `queue` came from `start`, are not null, and
        // are released exactly once, here. Stopping a stream that did not
        // start only returns an error.
        unsafe {
            let error = CGDisplayStreamStop(self.stream);
            if error != 0 {
                warn!(error, "The display stream did not stop cleanly");
            }
            CFRelease(self.stream.cast_const());
            dispatch_release(self.queue);
        }
    }
}

/// Calls `on_frame` with the pixels of `surface`, which stay locked for
/// reading as long as the call lasts.
fn with_locked(surface: IOSurfaceRef, on_frame: &impl Fn(DisplayFrame<'_>)) {
    // SAFETY: `surface` is the non-null surface CoreGraphics handed to the
    // stream's handler, valid until the handler returns. Between a
    // successful lock and its unlock the base address points at
    // `bytes per row * height` readable bytes, which is the slice made here,
    // and the slice does not leave this function.
    unsafe {
        if IOSurfaceLock(surface, LOCK_READ_ONLY, std::ptr::null_mut()) != 0 {
            return;
        }
        let base = IOSurfaceGetBaseAddress(surface).cast::<u8>().cast_const();
        let stride = IOSurfaceGetBytesPerRow(surface);
        let (width, height) = (IOSurfaceGetWidth(surface), IOSurfaceGetHeight(surface));
        if let (false, Ok(width), Ok(height)) =
            (base.is_null(), u32::try_from(width), u32::try_from(height))
        {
            on_frame(DisplayFrame {
                width,
                height,
                stride,
                bgra: std::slice::from_raw_parts(base, stride * height as usize),
            });
        }
        IOSurfaceUnlock(surface, LOCK_READ_ONLY, std::ptr::null_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_packed_without_the_bytes_between_them() {
        // Two rows of one pixel, three spare bytes after each.
        let bgra = [1, 2, 3, 4, 9, 9, 9, 5, 6, 7, 8, 9, 9, 9];
        let frame = DisplayFrame {
            width: 1,
            height: 2,
            stride: 7,
            bgra: &bgra,
        };
        assert_eq!(frame.packed().unwrap(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_picture_with_too_few_bytes_is_refused_and_not_read_past_its_end() {
        let bgra = [0u8; 7];
        let short = |width, height, stride| DisplayFrame {
            width,
            height,
            stride,
            bgra: &bgra,
        };
        assert!(short(1, 2, 4).packed().is_none());
        assert!(short(2, 1, 4).packed().is_none(), "a stride under one row");
        assert!(short(0, 1, 4).packed().is_none());
        assert_eq!(short(1, 1, 7).packed().unwrap().len(), 4);
    }
}
