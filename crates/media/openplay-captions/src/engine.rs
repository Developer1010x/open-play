//! The engine seam and a fake that tests can make fail.

use std::fmt;

/// One piece of recognised text. The text is untrusted (a model fed arbitrary
/// audio wrote it): pass it through [`crate::sanitise_caption`] before showing.
#[derive(Clone, PartialEq, Eq)]
pub struct Segment {
    text: String,
}

impl Segment {
    /// A segment holding `text` as the engine gave it.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
    /// The raw, unsanitised text.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Fixed text and length only, so a log line cannot carry what was said.
impl fmt::Debug for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Segment(<{} bytes>)", self.text.len())
    }
}

/// An engine failed. Carries no text and no audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("the caption engine failed")]
    Failed,
}

/// Turns 16 kHz mono `f32` audio into text. Called on a dedicated thread, one
/// window at a time.
pub trait CaptionEngine: Send {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError>;
}

/// A scripted engine. It answers by the **number of samples in the call**, so a
/// test can tell whether the right amount of audio reached it, and it records
/// everything it was fed so order and content can be asserted.
#[derive(Default)]
pub struct FakeEngine {
    script: Vec<(usize, Vec<String>)>,
    fail_on: Option<usize>,
    fed: Vec<f32>,
    calls: Vec<usize>,
}

impl FakeEngine {
    pub fn new() -> Self {
        Self::default()
    }
    /// A call with exactly `samples` samples returns `lines` as segments.
    pub fn on_samples(mut self, samples: usize, lines: &[&str]) -> Self {
        self.script
            .push((samples, lines.iter().map(|s| s.to_string()).collect()));
        self
    }
    /// A call with exactly `samples` samples fails.
    pub fn fail_on_samples(mut self, samples: usize) -> Self {
        self.fail_on = Some(samples);
        self
    }
    /// Every sample received, in order, across all calls.
    pub fn fed(&self) -> &[f32] {
        &self.fed
    }
    /// The size of each call, in order.
    pub fn call_sizes(&self) -> &[usize] {
        &self.calls
    }
}

impl CaptionEngine for FakeEngine {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError> {
        self.fed.extend_from_slice(pcm);
        self.calls.push(pcm.len());
        if self.fail_on == Some(pcm.len()) {
            return Err(EngineError::Failed);
        }
        Ok(self
            .script
            .iter()
            .find(|(n, _)| *n == pcm.len())
            .map(|(_, lines)| lines.iter().map(Segment::new).collect())
            .unwrap_or_default())
    }
}

impl fmt::Debug for FakeEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FakeEngine(calls: {})", self.calls.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_by_sample_count_only() {
        let mut e = FakeEngine::new().on_samples(3, &["hello"]);
        assert!(e.transcribe(&[0.1; 2]).unwrap().is_empty());
        let got = e.transcribe(&[0.1; 3]).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text(), "hello");
        assert_eq!(e.call_sizes(), &[2, 3]);
        assert_eq!(e.fed().len(), 5);
    }

    #[test]
    fn scripted_failure() {
        let mut e = FakeEngine::new().fail_on_samples(4);
        assert!(e.transcribe(&[0.0; 3]).is_ok());
        assert_eq!(e.transcribe(&[0.0; 4]), Err(EngineError::Failed));
    }

    #[test]
    fn debug_has_no_text() {
        let s = Segment::new("SECRETMARKER");
        assert!(!format!("{s:?}").contains("SECRETMARKER"));
        assert!(!format!("{:?}", vec![s]).contains("SECRETMARKER"));
        let e = FakeEngine::new().on_samples(1, &["SECRETMARKER"]);
        assert!(!format!("{e:?}").contains("SECRETMARKER"));
    }
}
