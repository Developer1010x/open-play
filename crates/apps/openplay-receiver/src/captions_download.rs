//! The real [`ModelInstaller`](crate::captions_model::ModelInstaller): the
//! pinned `ggml-tiny.bin` from `openplay-captions`' downloader, saved in the
//! models folder under the data directory (`<data dir>/models/`, design note
//! section 5).
//!
//! Built only with the `captions-download` feature. The app creates one only
//! with `captions-whisper`, so no download can start from any other build.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use openplay_captions::{download_model, model::find_spec};

use crate::captions_model::ModelInstaller;

/// The default model (design note section 5): small, multilingual.
pub(crate) const DEFAULT_MODEL: &str = "ggml-tiny.bin";

/// The one folder the model lives in: `<data dir>/models/`. The installer
/// writes to it and the caption provider reads from it.
pub(crate) fn models_dir() -> PathBuf {
    openplay_common::data_dir().join("models")
}

/// The installer that downloads the pinned speech model into the models folder.
pub struct PinnedModelInstaller {
    dir: PathBuf,
}

impl PinnedModelInstaller {
    /// Downloads into `<data dir>/models/`.
    pub fn new() -> Self {
        Self { dir: models_dir() }
    }

    /// Downloads into `dir` (for tests).
    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl Default for PinnedModelInstaller {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelInstaller for PinnedModelInstaller {
    fn megabytes(&self) -> u64 {
        // The pinned size, rounded to the nearest megabyte (77,691,713 is 78).
        find_spec(DEFAULT_MODEL).map_or(0, |s| (s.bytes + 500_000) / 1_000_000)
    }

    fn source(&self) -> &'static str {
        "Hugging Face"
    }

    /// The file is there with the pinned size. Not the hash: that costs a read
    /// of the whole file, and the engine's own check runs before it opens it.
    fn installed(&self) -> bool {
        let Some(spec) = find_spec(DEFAULT_MODEL) else {
            return false;
        };
        std::fs::metadata(self.dir.join(spec.name))
            .map(|m| m.is_file() && m.len() == spec.bytes)
            .unwrap_or(false)
    }

    fn download(
        &self,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        download_model(&self.dir, DEFAULT_MODEL, cancel, progress)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_offers_the_pinned_default_and_says_78() {
        let i = PinnedModelInstaller::in_dir(PathBuf::from("/nonexistent/openplay-test"));
        assert_eq!(i.megabytes(), 78);
        assert_eq!(i.source(), "Hugging Face");
        assert!(!i.installed());
    }

    #[test]
    fn a_file_of_the_wrong_size_is_not_installed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(DEFAULT_MODEL), b"short").unwrap();
        assert!(!PinnedModelInstaller::in_dir(d.path().to_path_buf()).installed());
    }
}
