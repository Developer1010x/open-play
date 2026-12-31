//! macOS: the capture source of a "Second Screen"'s extra display. An `appsrc`
//! fed with the display's pictures by `openplay-capture` (`DisplayFrames`),
//! because GStreamer's `avfvideosrc` gets no picture of that display in a
//! program with a window (see `display_stream.rs` there).
//!
//! Pictures come only when the screen changes: what follows this source must
//! repeat the last one to keep a frame rate (`steady.rs`).

use std::sync::mpsc::{sync_channel, Receiver, TrySendError};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use openplay_capture::DisplayFrames;
use tracing::{debug, warn};

use crate::PipelineError;

/// The caps of the pictures: BGRA of the display's size, at no fixed rate.
fn picture_caps(size: (u32, u32)) -> gst::Caps {
    gst::Caps::builder("video/x-raw")
        .field("format", "BGRA")
        .field("width", size.0 as i32)
        .field("height", size.1 as i32)
        .field("framerate", gst::Fraction::new(0, 1))
        .build()
}

/// Makes the source for display `display` (a `CGDirectDisplayID`) of `size`
/// pixels. The display is asked for its pictures, at most `framerate` a
/// second, when the pipeline starts to play, and until the element is gone.
/// If macOS gives none, the element posts an error on the bus.
pub(crate) fn display_source(
    display: u32,
    size: (u32, u32),
    framerate: u32,
) -> Result<gst::Element, PipelineError> {
    let src = gst_app::AppSrc::builder()
        .name("display_src")
        .caps(&picture_caps(size))
        .format(gst::Format::Time)
        .is_live(true)
        .block(false)
        .build();
    src.set_property("do-timestamp", true);

    // Kept by the element's callbacks, so the pictures stop with the element.
    let mut frames: Option<DisplayFrames> = None;
    let mut refused = false;
    src.set_callbacks(
        gst_app::AppSrcCallbacks::builder()
            .need_data(move |src, _| {
                if frames.is_some() || refused {
                    return;
                }
                match start(display, size, framerate, src) {
                    Ok(started) => frames = Some(started),
                    Err(e) => {
                        refused = true;
                        gst::element_error!(
                            src,
                            gst::ResourceError::OpenRead,
                            ("No picture can be taken of the extra screen"),
                            ["{e}"]
                        );
                    }
                }
            })
            .build(),
    );
    Ok(src.upcast())
}

/// Starts the display's pictures and the thread that hands them to `src`.
fn start(
    display: u32,
    size: (u32, u32),
    framerate: u32,
    src: &gst_app::AppSrc,
) -> Result<DisplayFrames, PipelineError> {
    // One picture waits at most: a newer one is worth more than an older one.
    let (latest, pictures) = sync_channel::<Vec<u8>>(1);
    let frames = DisplayFrames::start(display, size, framerate, move |frame| {
        if (frame.width, frame.height) != size {
            debug!(
                width = frame.width,
                height = frame.height,
                "A picture of another size"
            );
            return;
        }
        let Some(pixels) = frame.packed() else { return };
        if let Err(TrySendError::Full(_)) = latest.try_send(pixels) {
            debug!("The pipeline is behind; a picture of the extra screen was dropped");
        }
    })
    .map_err(|e| PipelineError::Gstreamer(e.to_string()))?;

    // The pictures are pushed from a thread of our own and not from the
    // display's: the last reference to the element may be the one held here
    // for a moment, and dropping it stops the display's pictures, which must
    // not happen on the thread that delivers them. The thread ends when the
    // display's pictures are stopped (the sender is dropped) or the element
    // is gone.
    let weak = src.downgrade();
    std::thread::Builder::new()
        .name("display-source".into())
        .spawn(move || push_all(&pictures, &weak))
        .map_err(|e| PipelineError::Gstreamer(format!("display-source thread: {e}")))?;
    Ok(frames)
}

fn push_all(pictures: &Receiver<Vec<u8>>, src: &gst::glib::WeakRef<gst_app::AppSrc>) {
    let mut refused = false;
    while let Ok(pixels) = pictures.recv() {
        let Some(src) = src.upgrade() else { return };
        match src.push_buffer(gst::Buffer::from_slice(pixels)) {
            Ok(_) => refused = false,
            // Not playing (yet, or any more): nothing to do with the picture.
            Err(e) if !refused => {
                refused = true;
                debug!(
                    ?e,
                    "The pipeline did not take a picture of the extra screen"
                );
            }
            Err(_) => {}
        }
    }
    if refused {
        warn!("The extra screen's pictures ended while the pipeline did not take them");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_offers_bgra_pictures_of_the_displays_size() {
        gst::init().unwrap();
        // Building the element asks nothing of macOS: no display is read.
        let src = display_source(u32::MAX, (1280, 720), 30).unwrap();
        assert!(src.is::<gst_app::AppSrc>());
        assert!(src.property::<bool>("is-live"));
        assert!(src.property::<bool>("do-timestamp"));
        let caps = src.property::<Option<gst::Caps>>("caps").unwrap();
        let s = caps.structure(0).unwrap();
        assert_eq!(s.get::<&str>("format").unwrap(), "BGRA");
        assert_eq!(s.get::<i32>("width").unwrap(), 1280);
        assert_eq!(s.get::<i32>("height").unwrap(), 720);
    }

    /// A display that is not there gives no stream. The pipeline must then
    /// say so on its bus, and not wait in silence for a picture.
    #[test]
    fn a_display_that_gives_no_pictures_is_an_error_on_the_bus() {
        gst::init().unwrap();
        let src = display_source(u32::MAX, (1280, 720), 30).unwrap();
        let sink = gst::ElementFactory::make("fakesink").build().unwrap();
        let pipeline = gst::Pipeline::new();
        pipeline.add_many([&src, &sink]).unwrap();
        src.link(&sink).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let message = pipeline
            .bus()
            .unwrap()
            .timed_pop_filtered(gst::ClockTime::from_seconds(10), &[gst::MessageType::Error]);
        pipeline.set_state(gst::State::Null).unwrap();
        let message = message.expect("no error was posted");
        let gst::MessageView::Error(e) = message.view() else {
            unreachable!()
        };
        assert!(
            e.error().to_string().contains("extra screen"),
            "{}",
            e.error()
        );
    }
}
