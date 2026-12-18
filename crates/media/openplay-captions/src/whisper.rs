//! The whisper.cpp engine, behind the `whisper` feature (spike for #117).
//!
//! No text and no audio is logged here. whisper.cpp's own log output is routed
//! into the `log` facade, which this crate does not enable, so it goes nowhere.

use std::path::Path;
use std::sync::Once;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::engine::{CaptionEngine, EngineError, Segment};
use crate::model::VerifiedModel;

static HOOKS: Once = Once::new();

/// Routes whisper.cpp's and ggml's own log lines into the `log` facade, which
/// this crate does not enable, so they go nowhere. Without it they are written
/// to stderr, model path included (measured, design note "Slice 0 findings").
/// Runs once per process, before the first engine is made.
fn silence_whisper_logging() {
    HOOKS.call_once(whisper_rs::install_logging_hooks);
}

/// A loaded Whisper model. Build one from a [`VerifiedModel`] only.
pub struct WhisperEngine {
    // The state borrows nothing from the context in whisper-rs 0.16 (it holds
    // an Arc), but keep the context alive explicitly for clarity.
    _ctx: WhisperContext,
    state: WhisperState,
    threads: i32,
    language: Option<String>,
    audio_ctx: i32,
}

impl WhisperEngine {
    /// `language` is `Some("en")` etc., or `None` to let the model detect it.
    pub fn open(path: &Path, threads: i32, language: Option<&str>) -> Result<Self, EngineError> {
        silence_whisper_logging();
        let path = path.to_str().ok_or(EngineError::Failed)?;
        let ctx = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|_| EngineError::Failed)?;
        let state = ctx.create_state().map_err(|_| EngineError::Failed)?;
        Ok(Self {
            _ctx: ctx,
            state,
            threads,
            language: language.map(str::to_owned),
            audio_ctx: 0,
        })
    }

    /// Shrink the encoder window to `window_secs` of audio (0 = whisper's
    /// default 30 s). Cuts cost a lot for short windows; accuracy cost is
    /// measured only on one clip.
    pub fn with_window_secs(mut self, window_secs: u32) -> Self {
        self.audio_ctx = (window_secs * 50) as i32;
        self
    }

    /// Open a file whose digest [`crate::verify_model`] has already checked.
    pub fn open_verified(
        model: &VerifiedModel,
        threads: i32,
        language: Option<&str>,
    ) -> Result<Self, EngineError> {
        Self::open(model.path(), threads, language)
    }
}

impl CaptionEngine for WhisperEngine {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError> {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(self.threads);
        params.set_language(self.language.as_deref());
        if self.audio_ctx > 0 {
            params.set_audio_ctx(self.audio_ctx);
        }
        params.set_translate(false);
        params.set_no_context(true);
        params.set_single_segment(false);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        self.state
            .full(params, pcm)
            .map_err(|_| EngineError::Failed)?;
        let mut out = Vec::new();
        for seg in self.state.as_iter() {
            let text = seg.to_str_lossy().map_err(|_| EngineError::Failed)?;
            out.push(Segment::new(text.trim()));
        }
        Ok(out)
    }
}
