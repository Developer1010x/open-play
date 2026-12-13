//! Proves that `set_encoder_bitrate` changes what a *running* encoder produces,
//! not just the value of a property.
//!
//! Each encoder of this platform that can be instantiated encodes noise (which
//! cannot be compressed, so it uses all the bitrate it is given) at a high
//! bitrate, then is told a low one while playing. The output rate must fall.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{set_encoder_bitrate, EncoderType};

const HIGH_KBPS: u32 = 4000;
const LOW_KBPS: u32 = 500;

/// Encoders checked here. x264 is software and runs anywhere. VideoToolbox is on
/// every Mac. The VA, NVENC and Media Foundation encoders need hardware that CI
/// does not have, and a registered element with no device behind it would fail
/// this test for the wrong reason, so they are left out.
fn candidates() -> &'static [EncoderType] {
    if cfg!(target_os = "macos") {
        &[EncoderType::VtH264, EncoderType::X264]
    } else {
        &[EncoderType::X264]
    }
}

/// Encoded kbps over `window`, after letting rate control settle for `settle`.
fn measure(bytes: &AtomicU64, settle: Duration, window: Duration) -> f64 {
    std::thread::sleep(settle);
    let start = (Instant::now(), bytes.load(Ordering::Relaxed));
    std::thread::sleep(window);
    let sent = bytes.load(Ordering::Relaxed) - start.1;
    sent as f64 * 8.0 / 1000.0 / start.0.elapsed().as_secs_f64()
}

fn check(encoder_type: EncoderType) {
    let Ok(encoder) = gst::ElementFactory::make(encoder_type.factory_name()).build() else {
        eprintln!(
            "{}: not available here, skipped",
            encoder_type.factory_name()
        );
        return;
    };
    match encoder_type {
        EncoderType::X264 => {
            encoder.set_property_from_str("tune", "zerolatency");
            encoder.set_property_from_str("speed-preset", "ultrafast");
        }
        EncoderType::VtH264 => {
            // As `configure_encoder` does: in `abr` mode VideoToolbox ignores
            // the bitrate for noise altogether.
            encoder.set_property("realtime", true);
            encoder.set_property_from_str("rate-control", "cbr");
        }
        _ => {}
    }
    assert!(set_encoder_bitrate(&encoder, encoder_type, HIGH_KBPS));

    let pipeline = gst::Pipeline::new();
    let src = gst::ElementFactory::make("videotestsrc")
        .property("is-live", true)
        .property_from_str("pattern", "snow")
        .build()
        .unwrap();
    let caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("video/x-raw")
                .field("width", 640i32)
                .field("height", 480i32)
                .field("framerate", gst::Fraction::new(30, 1))
                .build(),
        )
        .build()
        .unwrap();
    let convert = gst::ElementFactory::make("videoconvert").build().unwrap();
    let sink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .build()
        .unwrap();
    let chain = [&src, &caps, &convert, &encoder, &sink];
    pipeline.add_many(chain).unwrap();
    gst::Element::link_many(chain).unwrap();

    let bytes = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&bytes);
    encoder
        .static_pad("src")
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(gst::PadProbeData::Buffer(buffer)) = &info.data {
                counter.fetch_add(buffer.size() as u64, Ordering::Relaxed);
            }
            gst::PadProbeReturn::Ok
        });

    pipeline.set_state(gst::State::Playing).unwrap();
    let high = measure(&bytes, Duration::from_secs(1), Duration::from_secs(2));
    assert!(set_encoder_bitrate(&encoder, encoder_type, LOW_KBPS));
    let low = measure(&bytes, Duration::from_secs(1), Duration::from_secs(2));
    pipeline.set_state(gst::State::Null).unwrap();

    eprintln!(
        "{}: {HIGH_KBPS} kbps asked → {high:.0} kbps out; {LOW_KBPS} kbps asked → {low:.0} kbps out",
        encoder_type.factory_name()
    );
    assert!(
        high > 0.0 && low < high / 2.0,
        "{}: lowering the bitrate while playing did not lower the output \
         ({high:.0} → {low:.0} kbps)",
        encoder_type.factory_name()
    );
}

#[test]
fn lowering_the_bitrate_while_playing_lowers_the_output() {
    gst::init().expect("GStreamer init");
    for encoder_type in candidates() {
        check(*encoder_type);
    }
}
