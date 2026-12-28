//! AirPlay audio pipeline: this computer's sound as raw PCM on an appsink.
//! Chain: sound source → queue → audioconvert → audioresample → capsfilter → appsink.
use anyhow::Result;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use tracing::{error, info};

use crate::sender_pipeline::system_audio_source;
use crate::PipelineError;

/// Sample rate AirPlay audio (RAOP) is sent at.
pub const AIRPLAY_AUDIO_RATE: i32 = 44_100;
/// Channels AirPlay audio is sent with.
pub const AIRPLAY_AUDIO_CHANNELS: i32 = 2;

/// Sound for AirPlay audio: raw PCM, not encoded.
///
/// Pipeline: [sound source] → queue → audioconvert → audioresample →
/// capsfilter(S16LE, 44100 Hz, stereo, interleaved) → appsink
///
/// It gives PCM rather than ALAC on purpose. RAOP wants 352 frames in each
/// packet, and `avenc_alac` puts 4096 frames in every buffer whatever its
/// `frame-size` is set to (seen with gst-libav 1.28: its `codec_data` says
/// frame length 0x1000). So `openplay-airplay` cuts the PCM into 352-frame
/// packets and wraps each one in an uncompressed ALAC frame itself.
///
/// The sound source is this computer's output (`pulsesrc` on
/// `@DEFAULT_MONITOR@`), which exists only on Linux; elsewhere [`Self::new`]
/// fails with a clear error.
pub struct AirPlayAudioPipeline {
    pipeline: gst::Pipeline,
    appsink: gst_app::AppSink,
}

impl AirPlayAudioPipeline {
    /// Captures the sound playing on this computer. Linux only.
    pub fn new() -> Result<Self> {
        Self::with_source(system_audio_source()?)
    }

    /// Uses `source` for the sound. Tests give `audiotestsrc`.
    pub fn with_source(source: gst::Element) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-airplay-audio");
        let make = |factory: &str| {
            gst::ElementFactory::make(factory)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("{factory}: {e}")))
        };
        let queue = make("queue")?;
        let convert = make("audioconvert")?;
        let resample = make("audioresample")?;
        let caps = gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", AIRPLAY_AUDIO_RATE)
            .field("channels", AIRPLAY_AUDIO_CHANNELS)
            .build();
        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property("caps", &caps)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("capsfilter: {e}")))?;
        // A stalled network must not stall the capture: old buffers are
        // dropped here, which is a short gap in the sound.
        let appsink = gst_app::AppSink::builder()
            .name("airplay_audio_sink")
            .caps(&caps)
            .max_buffers(32)
            .drop(true)
            .sync(false)
            .build();

        pipeline
            .add_many([
                &source,
                &queue,
                &convert,
                &resample,
                &capsfilter,
                appsink.upcast_ref(),
            ])
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;
        gst::Element::link_many([
            &source,
            &queue,
            &convert,
            &resample,
            &capsfilter,
            appsink.upcast_ref(),
        ])
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;

        info!("AirPlay audio pipeline created");
        Ok(Self { pipeline, appsink })
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    /// Where the PCM comes out: S16LE, 44100 Hz, stereo, interleaved.
    pub fn appsink(&self) -> &gst_app::AppSink {
        &self.appsink
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("AirPlay audio pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Null)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("AirPlay audio pipeline stopped");
        Ok(())
    }
}

impl Drop for AirPlayAudioPipeline {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            error!("Failed to stop AirPlay audio pipeline on drop: {e}");
        }
    }
}
