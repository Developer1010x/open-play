//! Builds GStreamer pipelines and selects the encoder.
//!
//! Sending: [`SenderPipeline`] (WebRTC), [`SoundSenderPipeline`] (audio-only
//! WebRTC), [`DataOnlyPipeline`] (WebRTC with data channels and no media),
//! [`AirPlaySenderPipeline`], [`AirPlayAudioPipeline`] and
//! [`MiracastSenderPipeline`]. Receiving: [`ReceiverPipeline`] (WebRTC) and
//! [`AirPlayReceiverPipeline`]. [`CameraLinkPipeline`] is for Camera Link.
//! The three screen-capturing senders (`SenderPipeline`,
//! `AirPlaySenderPipeline`, `MiracastSenderPipeline`) take a [`CaptureConfig`]
//! which has the PipeWire node ID, file descriptor, resolution and framerate.
//!
//! [`probe_best_encoder`] looks up the GStreamer registry at runtime and also
//! tries to create each candidate, because a factory can be registered even when
//! the hardware is not available. Order of preference is VA-API (`vah264enc`,
//! `vah264lpenc`, then the old `vaapih264enc`) then NVENC on Linux,
//! VideoToolbox on macOS, Media Foundation then NVENC on Windows, and x264 as
//! the fallback everywhere.
//!
//! **Never hardcode an encoder type.**

mod airplay_audio_pipeline;
mod airplay_receiver_pipeline;
mod airplay_sender_pipeline;
mod bitrate;
mod camera_link_pipeline;
mod capture_config;
mod data_channel;
mod data_only_pipeline;
#[cfg(target_os = "macos")]
mod display_source;
mod encoder;
mod frame_dump;
mod miracast_sender_pipeline;
mod pace;
mod quick_send_channel;
mod receiver_pipeline;
mod sender_pipeline;
mod sound_sender_pipeline;
mod stats;
mod steady;
mod webrtc;
mod whole_pictures;

pub use airplay_audio_pipeline::{
    AirPlayAudioPipeline, AIRPLAY_AUDIO_CHANNELS, AIRPLAY_AUDIO_RATE,
};
pub use airplay_receiver_pipeline::{
    AirPlayReceiverPipeline, DecoderFactory, Pushed, MAX_QUEUED_FRAMES,
};
pub use airplay_sender_pipeline::AirPlaySenderPipeline;
pub use bitrate::{AdaptReason, BitrateController, BitrateTarget, NetworkSample};
pub use camera_link_pipeline::{CameraLinkPipeline, CAMERA_LINK_FORMAT};
pub use capture_config::{CaptureConfig, Crop};
pub use data_channel::{
    accept_data_channels, create_data_channel, data_channels_available, valid_label, DataChannel,
    DataChannelEvent, DataChannelEvents, OpenedChannel, BASE_CHANNEL_LABEL, LABEL_GRACE,
    MAX_BUFFERED_BYTES, MAX_DATA_MESSAGE_BYTES, MAX_LABEL_BYTES, MAX_QUEUED_BYTES,
};
pub use data_only_pipeline::DataOnlyPipeline;
pub use encoder::{probe_best_encoder, set_encoder_bitrate, EncoderType};
pub use frame_dump::{FrameColours, DUMP_FRAME_ENV};
pub use miracast_sender_pipeline::MiracastSenderPipeline;
pub use receiver_pipeline::{
    AudioControl, CaptionTap, FrameHandler, ReceiverPipeline, VideoFrame, CAPTION_SAMPLE_RATE,
};
pub use sender_pipeline::{
    attach_audio, system_audio_source, system_audio_supported, video_has_nack, SenderPipeline,
};
pub use sound_sender_pipeline::SoundSenderPipeline;
pub use stats::StreamCounters;
pub use webrtc::{
    bus_handler_with_events, bus_handler_with_events_until, log_bus_message, Role, SdpKind,
    WebRtcEvent, WebRtcPeer,
};

use thiserror::Error;

/// Errors from building or running a pipeline.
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

    #[error("Data channel error: {0}")]
    DataChannel(String),

    /// Too much is already waiting to be sent. Wait, then send again.
    #[error("Data channel is busy; try again shortly")]
    DataChannelBusy,
}

/// Initializes GStreamer. Call this before doing anything with pipelines.
pub fn init() -> Result<(), PipelineError> {
    gstreamer::init().map_err(|e| PipelineError::Gstreamer(e.to_string()))
}
