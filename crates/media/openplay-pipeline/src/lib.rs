//! Builds GStreamer pipelines and selects the encoder.
//!
//! There is one pipeline type for each casting path (`AirPlaySenderPipeline`,
//! `MiracastSenderPipeline`, `SenderPipeline` for WebRTC,
//! `SoundSenderPipeline` for audio-only WebRTC, and `ReceiverPipeline`). All of them take a [`CaptureConfig`] which has the
//! PipeWire node ID, file descriptor, resolution and framerate.
//!
//! [`probe_best_encoder`] looks up the GStreamer registry at runtime and also
//! tries to create each candidate, because a factory can be registered even when
//! the hardware is not available. Order of preference is VA-API then NVENC on
//! Linux, VideoToolbox on macOS, Media Foundation then NVENC on Windows, and
//! x264 as the fallback everywhere.
//!
//! **Never hardcode an encoder type.**

mod airplay_audio_pipeline;
mod airplay_sender_pipeline;
mod bitrate;
mod capture_config;
mod encoder;
mod miracast_sender_pipeline;
mod receiver_pipeline;
mod sender_pipeline;
mod sound_sender_pipeline;
mod stats;
mod webrtc;

pub use airplay_audio_pipeline::{
    AirPlayAudioPipeline, AIRPLAY_AUDIO_CHANNELS, AIRPLAY_AUDIO_RATE,
};
pub use airplay_sender_pipeline::AirPlaySenderPipeline;
pub use bitrate::{AdaptReason, BitrateController, BitrateTarget, NetworkSample};
pub use capture_config::{CaptureConfig, Crop};
pub use encoder::{probe_best_encoder, set_encoder_bitrate, EncoderType};
pub use miracast_sender_pipeline::MiracastSenderPipeline;
pub use receiver_pipeline::{AudioControl, FrameHandler, ReceiverPipeline, VideoFrame};
pub use sender_pipeline::{attach_audio, system_audio_source, SenderPipeline};
pub use sound_sender_pipeline::SoundSenderPipeline;
pub use stats::StreamCounters;
pub use webrtc::{
    bus_handler_with_events, log_bus_message, Role, SdpKind, WebRtcEvent, WebRtcPeer,
};

use thiserror::Error;

#[derive(Error, Debug)]
pub enum PipelineError {
    #[error("GStreamer error: {0}")]
    Gstreamer(String),

    #[error("No suitable encoder found")]
    NoEncoder,

    #[error("Pipeline element not found: {0}")]
    MissingElement(String),

    #[error("Pipeline state change failed: {0}")]
    StateChange(String),

    #[error("SDP error: {0}")]
    Sdp(String),
}

/// Initializes GStreamer. Call this before doing anything with pipelines.
pub fn init() -> Result<(), PipelineError> {
    gstreamer::init().map_err(|e| PipelineError::Gstreamer(e.to_string()))
}
