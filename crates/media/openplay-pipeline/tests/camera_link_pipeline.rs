//! Camera Link's decode chain (#191) with real H.264: access units made by
//! `x264enc` from a test picture (8-bit 4:2:0, constrained baseline, as a
//! phone's encoder makes it) go in one at a time, as the `camera` channel
//! delivers them, and raw YUY2 frames of the announced size come out.
//!
//! An `appsink` stands in for `v4l2sink`: a v4l2loopback device needs the
//! kernel module, which a test cannot load. That the real device takes these
//! frames is NOT VERIFIED here.

use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use openplay_pipeline::{CameraLinkPipeline, CAMERA_LINK_FORMAT};

/// `n` access units of a 320x240 test picture, Annex-B, one per buffer.
fn access_units(n: u32) -> Vec<Vec<u8>> {
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers={n} \
         ! video/x-raw,format=I420,width=320,height=240,framerate=15/1 \
         ! x264enc tune=zerolatency key-int-max=5 \
         ! video/x-h264,profile=constrained-baseline,stream-format=byte-stream,alignment=au \
         ! appsink name=out sync=false"
    ))
    .expect("encoder pipeline")
    .downcast::<gst::Pipeline>()
    .unwrap();
    let out = pipeline
        .by_name("out")
        .unwrap()
        .downcast::<gst_app::AppSink>()
        .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut units = Vec::new();
    while let Ok(sample) = out.pull_sample() {
        let buffer = sample.buffer().unwrap();
        units.push(buffer.map_readable().unwrap().to_vec());
    }
    pipeline.set_state(gst::State::Null).unwrap();
    units
}

#[test]
fn access_units_come_out_as_raw_frames_of_the_announced_size() {
    gst::init().unwrap();
    if gst::ElementFactory::find("x264enc").is_none() {
        panic!("x264enc (gst-plugins-ugly) is needed to make test H.264");
    }
    let units = access_units(10);
    assert!(units.len() >= 5, "the encoder made {} units", units.len());

    let sink = gst_app::AppSink::builder().sync(false).build();
    // The phone announced 640x360: the chain scales to what it announced.
    let camera = CameraLinkPipeline::new(640, 360, 15, sink.clone().upcast()).unwrap();
    for unit in &units {
        camera.push(unit).unwrap();
    }
    let sample = sink
        .try_pull_sample(gst::ClockTime::from_seconds(10))
        .expect("a decoded frame");
    let caps = sample.caps().unwrap().structure(0).unwrap().to_owned();
    assert_eq!(caps.get::<&str>("format").unwrap(), CAMERA_LINK_FORMAT);
    assert_eq!(caps.get::<i32>("width").unwrap(), 640);
    assert_eq!(caps.get::<i32>("height").unwrap(), 360);
    // YUY2: two bytes a pixel.
    assert_eq!(sample.buffer().unwrap().size(), 640 * 360 * 2);
    assert!(!camera.failed());
    camera.stop();
}

#[test]
fn garbage_is_not_a_frame_and_does_not_panic() {
    gst::init().unwrap();
    let sink = gst_app::AppSink::builder().sync(false).build();
    let camera = CameraLinkPipeline::new(320, 240, 15, sink.clone().upcast()).unwrap();
    for _ in 0..5 {
        // A push either is taken or fails; it never panics.
        let _ = camera.push(&[0, 0, 0, 1, 0x65, 0xff, 0x00, 0x13]);
    }
    assert!(sink
        .try_pull_sample(gst::ClockTime::from_mseconds(500))
        .is_none());
    std::thread::sleep(Duration::from_millis(10));
    camera.stop();
}

#[test]
fn without_v4l2sink_or_a_device_nothing_is_built() {
    gst::init().unwrap();
    // On a machine without v4l2sink (macOS) this fails at the element; on
    // Linux with no such node it fails to start. Either way: an error, no
    // device made.
    assert!(CameraLinkPipeline::v4l2loopback("/dev/video255", 320, 240, 15).is_err());
}

/// On a Linux desktop with PipeWire: an app sees the camera, gets pictures of
/// the announced size, and the camera is gone when the stream ends. Needs a
/// user session with a session manager, so not in CI:
/// `cargo test -p openplay-pipeline --test camera_link_pipeline -- --ignored`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a desktop session with PipeWire"]
fn an_app_sees_the_desktop_camera_only_while_it_streams() {
    fn listed() -> bool {
        let out = std::process::Command::new("pw-dump").output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains("\"openplay-camera\"")
    }
    gst::init().unwrap();
    assert!(CameraLinkPipeline::desktop_available());
    assert!(!listed(), "another OpenPlay camera is up");
    let units = access_units(150);
    let camera = CameraLinkPipeline::desktop("OpenPlay Camera", 640, 360, 15).unwrap();
    let app = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        assert!(listed(), "the camera is not listed");
        let reader = gst::parse::launch(
            "pipewiresrc target-object=openplay-camera ! video/x-raw ! videoconvert \
             ! appsink name=out sync=false",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let out = reader.by_name("out").unwrap();
        let out = out.downcast::<gst_app::AppSink>().unwrap();
        reader.set_state(gst::State::Playing).unwrap();
        let mut sizes = Vec::new();
        for _ in 0..20 {
            let sample = out
                .try_pull_sample(gst::ClockTime::from_seconds(3))
                .expect("a picture");
            let caps = sample.caps().unwrap().structure(0).unwrap().to_owned();
            sizes.push((
                caps.get::<i32>("width").unwrap(),
                caps.get::<i32>("height").unwrap(),
            ));
        }
        reader.set_state(gst::State::Null).unwrap();
        sizes
    });
    for unit in &units {
        camera.push(unit).unwrap();
        assert!(!camera.failed());
        std::thread::sleep(Duration::from_millis(66));
        if app.is_finished() {
            break;
        }
    }
    assert!(app.join().unwrap().iter().all(|s| *s == (640, 360)));
    drop(camera);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!listed(), "the camera outlived the stream");
}
