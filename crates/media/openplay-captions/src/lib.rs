//! On-device live captions, core logic only (slice 1 of #117).
//!
//! See `docs/live-captions-design.md`. This crate holds the parts that need no
//! GStreamer, no model and no UI: the [`CaptionEngine`] trait and a
//! [`FakeEngine`], the pinned-model check ([`model`]), the caption text
//! sanitiser ([`text`]), the page-by-page showing of long text ([`pager`]), the bounded drop-oldest audio queue ([`queue`]) and
//! the realtime-factor watchdog ([`watchdog`]).
//!
//! Network code exists only in `download`, behind the `download` feature (off
//! by default, not part of `whisper`): one pinned https URL per model, run only
//! when a person asks. Nothing in this crate is called by either app unless the
//! app is built with the feature that asks for it.
//!
//! Privacy rule for every type here: no audio and no caption text in `Debug`,
//! errors or logs. This crate has no `tracing` dependency on purpose, and a
//! test scans the source for log and print macros.

pub mod commit;
#[cfg(feature = "download")]
pub mod download;
pub mod engine;
pub mod model;
pub mod pager;
pub mod queue;
pub mod text;
pub mod watchdog;
#[cfg(feature = "whisper")]
pub mod whisper;

pub use commit::Committer;
#[cfg(feature = "download")]
pub use download::{download_model, model_url, DownloadError};
pub use engine::{CaptionEngine, EngineError, FakeEngine, Segment};
pub use model::{verify_model, ModelError, ModelSpec, VerifiedModel, MODELS};
pub use pager::Pager;
pub use queue::{is_silent, AudioQueue, QueueStats};
pub use text::{sanitise_caption, CaptionLimits, CaptionText};
pub use watchdog::{RtfWatchdog, Verdict};
#[cfg(feature = "whisper")]
pub use whisper::WhisperEngine;

/// The sample rate the engine is fed: 16 kHz, mono, `f32`.
pub const SAMPLE_RATE: usize = 16_000;
