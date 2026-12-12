//! The AirPlay audio pipeline with `audiotestsrc` standing in for the
//! computer's sound (which needs Linux and a sound server).

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{AirPlayAudioPipeline, AIRPLAY_AUDIO_CHANNELS, AIRPLAY_AUDIO_RATE};

#[test]
fn gives_s16le_stereo_44100_pcm() {
    openplay_pipeline::init().unwrap();
    // 48 kHz mono in, so convert and resample both have work to do.
    let src = gst::ElementFactory::make("audiotestsrc")
        .property("num-buffers", 20i32)
        .property("samplesperbuffer", 480i32)
        .build()
        .expect("audiotestsrc (gst-plugins-base)");
    let caps = gst::Caps::builder("audio/x-raw")
        .field("rate", 48_000i32)
        .field("channels", 1i32)
        .build();
    let filter = gst::ElementFactory::make("capsfilter")
        .property("caps", &caps)
        .build()
        .unwrap();
    let bin = gst::Bin::new();
    bin.add_many([&src, &filter]).unwrap();
    src.link(&filter).unwrap();
    let pad = filter.static_pad("src").unwrap();
    bin.add_pad(&gst::GhostPad::with_target(&pad).unwrap())
        .unwrap();

    let p = AirPlayAudioPipeline::with_source(bin.upcast()).unwrap();
    p.start().unwrap();

    let mut bytes = 0usize;
    let mut checked_caps = false;
    while let Some(sample) = p.appsink().try_pull_sample(gst::ClockTime::from_seconds(5)) {
        if !checked_caps {
            let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
            assert_eq!(s.get::<&str>("format").unwrap(), "S16LE");
            assert_eq!(s.get::<i32>("rate").unwrap(), AIRPLAY_AUDIO_RATE);
            assert_eq!(s.get::<i32>("channels").unwrap(), AIRPLAY_AUDIO_CHANNELS);
            assert_eq!(s.get::<&str>("layout").unwrap(), "interleaved");
            checked_caps = true;
        }
        let len = sample.buffer().unwrap().size();
        assert_eq!(len % 4, 0, "whole stereo frames");
        bytes += len;
    }
    p.stop().unwrap();
    assert!(checked_caps, "no sample came out");
    // 20 * 480 frames at 48 kHz = 0.2 s, about 8820 frames at 44.1 kHz.
    let frames = bytes / 4;
    assert!((8_700..=8_900).contains(&frames), "{frames} frames");
}
