//! On-device live captions, core logic only (slice 1 of #117).
//!
//! See `docs/live-captions-design.md`. This crate holds the parts that need no
//! GStreamer, no model and no UI: the [`CaptionEngine`] trait and a
//! [`FakeEngine`], the pinned-model check ([`model`]), the caption text
//! sanitiser ([`text`]), the bounded drop-oldest audio queue ([`queue`]) and
//! the realtime-factor watchdog ([`watchdog`]).
//!
//! Not here yet: a real engine (no whisper dependency; the owner has not
//! approved one), the pipeline tap, the receiver overlay, any network code.
//! Nothing in this crate is called by either app.
//!
//! Privacy rule for every type here: no audio and no caption text in `Debug`,
//! errors or logs. This crate has no `tracing` dependency on purpose, and a
//! test scans the source for log and print macros.

pub mod engine;
pub mod model;
pub mod queue;
pub mod text;
pub mod watchdog;
#[cfg(feature = "whisper")]
pub mod whisper;

pub use engine::{CaptionEngine, EngineError, FakeEngine, Segment};
pub use model::{verify_model, ModelError, ModelSpec, VerifiedModel, MODELS};
pub use queue::{is_silent, AudioQueue, QueueStats};
pub use text::{sanitise_caption, CaptionLimits, CaptionText};
pub use watchdog::{RtfWatchdog, Verdict};
#[cfg(feature = "whisper")]
pub use whisper::WhisperEngine;

/// The sample rate the engine is fed: 16 kHz, mono, `f32`.
pub const SAMPLE_RATE: usize = 16_000;
