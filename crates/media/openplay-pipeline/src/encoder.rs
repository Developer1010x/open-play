//! Encoder choice and setup: `EncoderType`, `probe_best_encoder`, bitrate settings,
//! and the capture source and H.264 decoder element of each platform.
use gstreamer as gst;
use gstreamer::prelude::*;
use tracing::{debug, info, warn};

use crate::PipelineError;

/// Encoders we support, in order of priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderType {
    /// VA-API hardware encoder on Linux (Intel and AMD via Mesa).
    VaH264,
    /// VA-API low-power hardware encoder (Linux).
    ///
    /// Many Intel generations, Tiger Lake also, have only the low-power H.264
    /// entrypoint, so the `va` plugin registers `vah264lpenc` and not
    /// `vah264enc`. If we probe only `vah264enc`, these machines fall back to
    /// software encoding even though a working hardware encoder is there.
    VaH264Lp,
    /// Old `gstreamer-vaapi` hardware encoder (Linux).
    ///
    /// The `va` plugin has replaced it, but on distributions having
    /// `gstreamer1.0-vaapi` without a new enough `gst-plugins-bad`, this is the
    /// only VA-API encoder available.
    VaapiH264,
    /// NVENC hardware encoder of NVIDIA (Linux/Windows).
    NvH264,
    /// VideoToolbox hardware encoder of Apple (macOS).
    VtH264,
    /// Media Foundation hardware encoder (Windows).
    MfH264,
    /// x264 software encoder. Fallback on all platforms.
    X264,
}

impl EncoderType {
    /// GStreamer element factory name.
    pub fn factory_name(&self) -> &'static str {
        match self {
            EncoderType::VaH264 => "vah264enc",
            EncoderType::VaH264Lp => "vah264lpenc",
            EncoderType::VaapiH264 => "vaapih264enc",
            EncoderType::NvH264 => "nvh264enc",
            EncoderType::VtH264 => "vtenc_h264",
            EncoderType::MfH264 => "mfh264enc",
            EncoderType::X264 => "x264enc",
        }
    }

    /// Readable name of the encoder.
    pub fn label(&self) -> &'static str {
        match self {
            EncoderType::VaH264 => "VA-API H.264 (Hardware)",
            EncoderType::VaH264Lp => "VA-API H.264 low-power (Hardware)",
            EncoderType::VaapiH264 => "VA-API H.264 legacy (Hardware)",
            EncoderType::NvH264 => "NVENC H.264 (Hardware)",
            EncoderType::VtH264 => "VideoToolbox H.264 (Hardware)",
            EncoderType::MfH264 => "Media Foundation H.264 (Hardware)",
            EncoderType::X264 => "x264 (Software)",
        }
    }

    /// True if it is a hardware encoder.
    pub fn is_hardware(&self) -> bool {
        !matches!(self, EncoderType::X264)
    }
}

/// Looks up the GStreamer registry and picks the best H.264 encoder available on
/// this platform.
///
/// Priority on each platform:
/// - **Linux**: vah264enc (VA-API) → vah264lpenc (VA-API low-power) →
///   vaapih264enc (old `gstreamer-vaapi`) → nvh264enc (NVENC) → x264enc
/// - **macOS**: vtenc_h264 (VideoToolbox) → x264enc
/// - **Windows**: mfh264enc (Media Foundation) → nvh264enc (NVENC) → x264enc
/// - **Anything else**: x264enc
pub fn probe_best_encoder() -> Result<EncoderType, PipelineError> {
    let candidates = platform_encoder_candidates();
    let registry = gst::Registry::get();

    for encoder in candidates {
        let factory_name = encoder.factory_name();
        if registry
            .find_feature(factory_name, gst::ElementFactory::static_type())
            .is_some()
        {
            debug!(encoder = factory_name, "Found encoder in registry");
            if gst::ElementFactory::make(factory_name).build().is_ok() {
                info!(
                    encoder = factory_name,
                    label = encoder.label(),
                    hw = encoder.is_hardware(),
                    "Selected encoder"
                );
                return Ok(*encoder);
            } else {
                warn!(
                    encoder = factory_name,
                    "Encoder found in registry but failed to instantiate"
                );
            }
        }
    }

    Err(PipelineError::NoEncoder)
}

/// Encoder candidates for this platform, in order.
fn platform_encoder_candidates() -> &'static [EncoderType] {
    #[cfg(target_os = "linux")]
    {
        &[
            EncoderType::VaH264,
            EncoderType::VaH264Lp,
            EncoderType::VaapiH264,
            EncoderType::NvH264,
            EncoderType::X264,
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &[EncoderType::VtH264, EncoderType::X264]
    }
    #[cfg(target_os = "windows")]
    {
        &[EncoderType::MfH264, EncoderType::NvH264, EncoderType::X264]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        &[EncoderType::X264]
    }
}

/// Sets an enum property to the first nick which the element accepts.
///
/// `set_property_from_str` panics for an unknown property *and* for a nick which
/// the enum does not have. This is risky with VA encoders: the `va` plugin makes
/// `rate-control` a driver-specific enum (the type name is literally
/// `GstVaEncoderRateControl_H264_LP_renderD128`) with only the values the
/// hardware reports. A Tiger Lake iGPU gives only `cqp` on `vah264lpenc`, so the
/// hardcoded `"cbr"` broke the whole cast:
///
///
/// ```text
/// property 'rate-control' of type 'GstVaH264LPEnc' can't be set from string 'cbr'
/// ```
///
/// `probe_best_encoder` could not catch this. It only creates each candidate,
/// and creation succeeds. The failure comes one step later, while configuring.
///
/// Returns the nick which was set. Returns `None` if the property is not there
/// or none of `preferred` is available, and then the element keeps its default.
fn set_enum_property(element: &gst::Element, property: &str, preferred: &[&str]) -> Option<String> {
    let Some(pspec) = element.find_property(property) else {
        debug!(property, "Encoder has no such property — leaving it unset");
        return None;
    };

    let Some(enum_class) = gst::glib::EnumClass::with_type(pspec.value_type()) else {
        // Not an enum, so use the string setter. It is safe now because we know
        // the property exists.
        if let Some(first) = preferred.first() {
            element.set_property_from_str(property, first);
            return Some((*first).to_string());
        }
        return None;
    };

    for nick in preferred {
        if enum_class.value_by_nick(nick).is_some() {
            element.set_property_from_str(property, nick);
            debug!(property, nick, "Set encoder property");
            return Some((*nick).to_string());
        }
    }

    let available: Vec<&str> = enum_class
        .values()
        .iter()
        .filter_map(|v| v.nick().into())
        .collect();
    warn!(
        property,
        wanted = ?preferred,
        ?available,
        "Encoder supports none of the preferred values — keeping its default"
    );
    None
}

/// Sets up encoder properties for low-latency streaming.
pub fn configure_encoder(encoder: &gst::Element, encoder_type: EncoderType, bitrate_kbps: u32) {
    match encoder_type {
        // The two `va` plugin encoders take the same properties.
        EncoderType::VaH264 | EncoderType::VaH264Lp => {
            // A live cast needs constant bitrate. If the driver has only cqp, we
            // take vbr if present, else keep its default. The cast must not
            // fail for this.
            set_enum_property(encoder, "rate-control", &["cbr", "vbr", "cqp"]);
            encoder.set_property("bitrate", bitrate_kbps);
            encoder.set_property("key-int-max", 60u32);
            encoder.set_property_from_str("b-frames", "0");
            encoder.set_property("ref-frames", 1u32);
            encoder.set_property_from_str("target-usage", "6");
        }
        EncoderType::VaapiH264 => {
            // The old plugin names these differently from the `va` one, and has
            // no target-usage or ref-frames property.
            set_enum_property(encoder, "rate-control", &["cbr", "vbr"]);
            encoder.set_property("bitrate", bitrate_kbps);
            encoder.set_property("keyframe-period", 60u32);
            encoder.set_property("max-bframes", 0u32);
        }
        EncoderType::NvH264 => {
            set_enum_property(encoder, "rc-mode", &["cbr", "vbr"]);
            encoder.set_property("bitrate", bitrate_kbps);
            encoder.set_property("gop-size", 60i32);
            encoder.set_property("bframes", 0u32);
            encoder.set_property("zerolatency", true);
        }
        EncoderType::VtH264 => {
            // macOS: VideoToolbox
            // kbps, like the others: "Target video bitrate in kbps (0 = auto)"
            // (gst-inspect-1.0 vtenc_h264). It used to be multiplied by 1000.
            encoder.set_property("bitrate", bitrate_kbps);
            // In the default `abr` mode VideoToolbox can ignore the bitrate
            // outright: on GStreamer 1.28 / macOS, noise at 640x480 came out at
            // ~33 Mbps whether 300 or 4000 kbps was asked. `cbr` follows it.
            // Older GStreamer has no `rate-control`, and then this is skipped.
            set_enum_property(encoder, "rate-control", &["cbr"]);
            encoder.set_property("max-keyframe-interval", 60i32);
            encoder.set_property("realtime", true);
            encoder.set_property("allow-frame-reordering", false);
        }
        EncoderType::MfH264 => {
            // Windows: Media Foundation
            // kbps: "Bitrate in kbit/sec", range 1..=G_MAXUINT>>10. Bits/s here
            // would be out of range for any bitrate above 4.2 Mbps.
            encoder.set_property("bitrate", bitrate_kbps);
            set_enum_property(encoder, "rc-mode", &["cbr", "vbr"]);
            encoder.set_property("low-latency", true);
        }
        EncoderType::X264 => {
            encoder.set_property("bitrate", bitrate_kbps);
            encoder.set_property("key-int-max", 60u32);
            encoder.set_property("bframes", 0u32);
            encoder.set_property_from_str("tune", "zerolatency");
            encoder.set_property_from_str("speed-preset", "ultrafast");
        }
    }
}

/// Changes the bitrate of a running encoder.
///
/// Every encoder [`probe_best_encoder`] can return names the property `bitrate`
/// and takes it as a `guint` in **kbps** (checked against each element's docs:
/// `x264enc`, `vtenc_h264`, `vah264enc`, `vah264lpenc`, `vaapih264enc`,
/// `nvh264enc`, `mfh264enc`). How soon the new value bites differs: `x264enc`
/// and `nvh264enc` reconfigure on the next frame, `vaapih264enc` reconfigures
/// the running encoder, `vah264enc` applies its rate control at the next IDR
/// (at most `key-int-max` later: 60 frames for AirPlay and Miracast, 3 s for
/// OpenPlay to a receiver that repairs losses, 1 s to one that does not; see
/// `SenderPipeline::receiver_repairs_losses`), `mfh264enc` marks the encoder for
/// reconfiguration. With a VA driver that offers only `cqp`, the bitrate is
/// ignored by the driver.
///
/// Returns `false`, and logs, if the element has no such property of the
/// expected type. Nothing is set then.
pub fn set_encoder_bitrate(
    encoder: &gst::Element,
    encoder_type: EncoderType,
    bitrate_kbps: u32,
) -> bool {
    let factory = encoder_type.factory_name();
    let usable = encoder
        .find_property("bitrate")
        .is_some_and(|pspec| pspec.value_type() == u32::static_type());
    if !usable {
        warn!(
            encoder = factory,
            "Encoder has no kbps `bitrate` property — ignoring the bitrate change"
        );
        return false;
    }
    encoder.set_property("bitrate", bitrate_kbps);
    info!(encoder = factory, bitrate_kbps, "Encoder bitrate changed");
    true
}

/// Makes the screen capture source element for this platform.
///
/// - **Linux**: `pipewiresrc` with the PipeWire fd and node_id from XDG portal.
/// - **Windows**: `d3d11screencapturesrc` (GStreamer Windows plugin).
/// - **macOS**: `screencapturesrc` if GStreamer has it, else `avfvideosrc`,
///   for the main display. A display chosen by `capture.display_id` (the
///   extra one of a Second Screen) is read by `display_source.rs` instead:
///   `avfvideosrc` gets no picture of it in a program with a window.
pub fn build_capture_element(
    #[cfg(target_os = "linux")] pw_fd: i32,
    #[cfg(target_os = "linux")] node_id: u32,
    #[cfg(target_os = "macos")] capture: &crate::CaptureConfig,
) -> Result<gst::Element, PipelineError> {
    #[cfg(target_os = "linux")]
    {
        gst::ElementFactory::make("pipewiresrc")
            .property("fd", pw_fd)
            .property("path", node_id.to_string())
            .property("do-timestamp", true)
            // Copy each frame to system memory. Otherwise the portal may give
            // DMABuf/shared buffers which the CPU-side `videoconvert` reads as
            // zeros, and all-zero YUV shows as a full green picture at the
            // receiver. One memcpy per frame is cheap compared to encoding.
            .property("always-copy", true)
            // The portal sends a frame only when the screen changes, and
            // `videorate` holds it till the next one comes. So we resend the
            // last frame, then a single change does not wait for another one.
            .property("keepalive-time", 33i32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("pipewiresrc: {e}")))
    }

    #[cfg(target_os = "windows")]
    {
        gst::ElementFactory::make("d3d11screencapturesrc")
            .property("show-cursor", true)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("d3d11screencapturesrc: {e}")))
    }

    #[cfg(target_os = "macos")]
    {
        // A chosen display never falls back to the main one.
        if let Some(display) = capture.display_id {
            return crate::display_source::display_source(
                display,
                (capture.width, capture.height),
                capture.framerate,
            );
        }
        // First try screencapturesrc (GStreamer 1.22+), else use avfvideosrc.
        if let Ok(elem) = gst::ElementFactory::make("screencapturesrc")
            .property("show-cursor", true)
            .build()
        {
            return Ok(elem);
        }
        gst::ElementFactory::make("avfvideosrc")
            .property("capture-screen", true)
            .property("capture-screen-cursor", true)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("avfvideosrc: {e}")))
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        Err(PipelineError::MissingElement(
            "No screen capture element available for this platform".to_string(),
        ))
    }
}

/// Makes the H.264 decoder element for this platform.
///
/// Hardware decoders are tried first, then software.
pub fn build_decoder_element() -> Result<gst::Element, PipelineError> {
    // First the hardware decoders of this platform
    #[cfg(target_os = "linux")]
    let hw_candidates = &["vah264dec", "nvh264dec"];
    #[cfg(target_os = "macos")]
    let hw_candidates = &["vtdec_hw", "vtdec"];
    #[cfg(target_os = "windows")]
    let hw_candidates = &["d3d11h264dec", "nvh264dec", "mfdec"];
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let hw_candidates: &[&str] = &[];

    for name in hw_candidates {
        if let Ok(elem) = gst::ElementFactory::make(name).build() {
            info!(decoder = name, "Using hardware decoder");
            return Ok(elem);
        }
    }

    // Software decoder, for all platforms
    gst::ElementFactory::make("avdec_h264")
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("avdec_h264 (software): {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encoder_type_properties() {
        assert_eq!(EncoderType::VaH264.factory_name(), "vah264enc");
        assert_eq!(EncoderType::VaH264Lp.factory_name(), "vah264lpenc");
        assert_eq!(EncoderType::VaapiH264.factory_name(), "vaapih264enc");
        assert_eq!(EncoderType::NvH264.factory_name(), "nvh264enc");
        assert_eq!(EncoderType::VtH264.factory_name(), "vtenc_h264");
        assert_eq!(EncoderType::MfH264.factory_name(), "mfh264enc");
        assert_eq!(EncoderType::X264.factory_name(), "x264enc");
        assert!(EncoderType::VaH264.is_hardware());
        assert!(EncoderType::VaH264Lp.is_hardware());
        assert!(EncoderType::VaapiH264.is_hardware());
        assert!(EncoderType::NvH264.is_hardware());
        assert!(EncoderType::VtH264.is_hardware());
        assert!(EncoderType::MfH264.is_hardware());
        assert!(!EncoderType::X264.is_hardware());
    }

    /// CI's Windows job has the GStreamer version which the installer ships. A
    /// renamed element or property would otherwise show only when a person casts.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_chosen_display_is_read_by_our_own_source_and_never_by_avfvideosrc() {
        gst::init().unwrap();
        // Building the element opens nothing: no screen is captured here.
        let mut capture = crate::CaptureConfig::new(1280, 720, 30);
        capture.display_id = Some(7);
        let src = build_capture_element(&capture).unwrap();
        assert!(src.is::<gstreamer_app::AppSrc>());
        assert_eq!(src.name(), "display_src");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_main_display_is_read_by_gstreamers_own_element() {
        gst::init().unwrap();
        if gst::ElementFactory::find("avfvideosrc").is_none() {
            eprintln!("SKIP: GStreamer element `avfvideosrc` is not installed");
            return;
        }
        let src = build_capture_element(&crate::CaptureConfig::new(1280, 720, 30)).unwrap();
        let factory = src.factory().unwrap().name();
        assert!(
            factory == "screencapturesrc" || factory == "avfvideosrc",
            "{factory}"
        );
        if factory == "avfvideosrc" {
            // The element's default: the main display.
            assert_eq!(src.property::<i32>("device-index"), -1);
            assert!(src.property::<bool>("capture-screen"));
            assert!(src.property::<bool>("capture-screen-cursor"));
        }
    }

    /// Really adds a display to this Mac and captures it for 3 seconds.
    /// Needs the Screen Recording permission for the program that runs it.
    /// Run it by hand:
    /// `cargo test -p openplay-pipeline --lib -- --ignored --nocapture a_real_second_screen`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "adds a real, empty display to this Mac and captures it for 3 seconds"]
    fn a_real_second_screen_is_captured() {
        use gst::prelude::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::{Arc, Mutex};

        gst::init().unwrap();
        let session = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(openplay_capture::CaptureSession::start_second_screen(Some(
                (1280, 720),
            )))
            .expect("the extra screen");
        let display = session.display_id();
        println!(
            "extra screen: display {display:?}, {}x{}",
            session.width(),
            session.height()
        );
        assert!(display.is_some());

        // The source as a cast builds it, then a filter only the extra screen's
        // size passes: a picture of a screen of another size fails here.
        let mut capture = crate::CaptureConfig::new(session.width(), session.height(), 30);
        capture.display_id = display;
        let src = build_capture_element(&capture).unwrap();
        let size = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("width", session.width() as i32)
                    .field("height", session.height() as i32)
                    .build(),
            )
            .build()
            .unwrap();
        let sink = gst::ElementFactory::make("fakesink").build().unwrap();
        let pipeline = gst::Pipeline::new();
        pipeline.add_many([&src, &size, &sink]).unwrap();
        gst::Element::link_many([&src, &size, &sink]).unwrap();

        let buffers = Arc::new(AtomicU32::new(0));
        let caps_seen = Arc::new(Mutex::new(None::<String>));
        let (count, seen) = (buffers.clone(), caps_seen.clone());
        let pad = sink.static_pad("sink").unwrap();
        pad.add_probe(gst::PadProbeType::BUFFER, move |pad, _| {
            if count.fetch_add(1, Ordering::Relaxed) == 0 {
                *seen.lock().unwrap() = pad.current_caps().map(|c| c.to_string());
            }
            gst::PadProbeReturn::Ok
        });

        pipeline.set_state(gst::State::Playing).unwrap();
        let bus = pipeline.bus().unwrap();
        let problem = bus
            .timed_pop_filtered(gst::ClockTime::from_seconds(3), &[gst::MessageType::Error])
            .map(|m| match m.view() {
                gst::MessageView::Error(e) => format!("{} ({:?})", e.error(), e.debug()),
                _ => unreachable!(),
            });
        pipeline.set_state(gst::State::Null).unwrap();
        drop(session);

        let buffers = buffers.load(Ordering::Relaxed);
        println!("buffers in 3 seconds: {buffers}");
        println!("caps: {:?}", caps_seen.lock().unwrap());
        assert_eq!(problem, None, "the pipeline reported an error");
        assert!(buffers > 0, "no picture came from the extra screen");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_has_a_capture_an_encoder_and_a_decoder_element() {
        gst::init().unwrap();
        build_capture_element().expect("screen capture");
        probe_best_encoder().expect("H.264 encoder");
        build_decoder_element().expect("H.264 decoder");
    }
}
