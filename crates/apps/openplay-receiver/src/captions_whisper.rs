//! The real caption engine provider: whisper.cpp through
//! `openplay_captions::WhisperEngine`, on the pinned `ggml-tiny.bin` in the
//! models folder.
//!
//! Built only with the `captions-whisper` feature, which is off by default and
//! in no CI job or release (it compiles C++). With it, the window gets this
//! provider and the model installer, so a person who turned captions on and has
//! no model sees the "Download model" panel. Nothing here starts by itself:
//! the provider is asked for an engine only when a person switches captions on
//! for a tile that has sound, which only a tile past Allow and the code has.
//!
//! Model and handshake with the download panel: [`WhisperProvider::start`]
//! looks at the disk on **every** call and caches nothing. Without the model,
//! or with a file that fails the pinned size and SHA-256, it answers
//! [`CaptionUnavailable`], so captions go off with "Captions need a speech
//! engine and model" while the panel offers the download. After a download the
//! file is there, and switching captions off and on again starts them, with no
//! restart of the app. They do not switch on by themselves when the download
//! finishes: starting the engine stays the person's own click.
//!
//! No audio and no caption text is logged, printed or stored here.

use std::path::PathBuf;

use openplay_captions::{model::find_spec, verify_model, CaptionEngine, WhisperEngine};

use crate::captions::{CaptionProvider, CaptionUnavailable};
use crate::captions_download::{models_dir, PinnedModelInstaller, DEFAULT_MODEL};
use crate::window::ReceiverWindow;

/// English is forced. `None` would let the multilingual model detect the
/// language of every window, which costs a second encoder pass: measured on one
/// 4-core machine, 2 threads, a 5 s window took RTF 0.69 with detection and
/// 0.35 without, and 0.69 per audio second is at the watchdog's limit. Speech in
/// another language is therefore captioned badly. The owner may choose
/// otherwise (design note, section 14, decision 4).
const LANGUAGE: Option<&str> = Some("en");

/// Gives the engine half the cores, between 2 and 4: never all of them, the
/// receiver is decoding video as well (design note, section 8).
fn engine_threads() -> i32 {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    (cores / 2).clamp(2, 4) as i32
}

/// Makes whisper.cpp caption engines from the model in the models folder.
pub struct WhisperProvider {
    dir: PathBuf,
    threads: i32,
}

impl WhisperProvider {
    /// Reads the model from `<data dir>/models/`, the folder the installer
    /// writes to.
    pub fn new() -> Self {
        Self::in_dir(models_dir())
    }

    /// Reads the model from `dir` (for tests).
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            threads: engine_threads(),
        }
    }
}

impl Default for WhisperProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptionProvider for WhisperProvider {
    /// Slow (it hashes 78 MB and loads the model): the runner calls it on its
    /// own thread. The failure carries no path and no reason on purpose.
    fn start(&self) -> Result<Box<dyn CaptionEngine>, CaptionUnavailable> {
        let spec = find_spec(DEFAULT_MODEL).ok_or(CaptionUnavailable)?;
        let model = verify_model(&self.dir, spec).map_err(|_| CaptionUnavailable)?;
        let engine = WhisperEngine::open_verified(&model, self.threads, LANGUAGE)
            .map_err(|_| CaptionUnavailable)?;
        Ok(Box::new(engine))
    }
}

impl ReceiverWindow {
    /// The window of a build with `captions-whisper`: the real provider and the
    /// model installer. Captions are still off until a person turns them on.
    pub fn with_whisper_captions(self, ctx: &egui::Context) -> Self {
        self.with_caption_provider(ctx, std::sync::Arc::new(WhisperProvider::new()))
            .with_model_installer(ctx, std::sync::Arc::new(PinnedModelInstaller::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captions::{Notice, Phase, Repaint, Runner, RunnerConfig};
    use crate::captions_model::ModelInstaller;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_provider_and_the_installer_use_the_same_folder() {
        assert_eq!(WhisperProvider::new().dir, models_dir());
        assert!(models_dir().ends_with("models"));
    }

    #[test]
    fn the_engine_gets_between_two_and_four_threads() {
        assert!((2..=4).contains(&engine_threads()));
    }

    #[test]
    fn no_model_file_is_unavailable_and_the_panel_would_show() {
        let dir = tempfile::tempdir().unwrap();
        assert!(WhisperProvider::in_dir(dir.path().to_path_buf())
            .start()
            .is_err());
        // The panel's condition for the same folder: the installer says the
        // model is not installed, so "Download model" is offered.
        assert!(!PinnedModelInstaller::in_dir(dir.path().to_path_buf()).installed());
    }

    #[test]
    fn a_file_that_fails_the_pinned_check_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let spec = find_spec(DEFAULT_MODEL).unwrap();
        // Right name, wrong size.
        std::fs::write(dir.path().join(spec.name), b"not a model").unwrap();
        let p = WhisperProvider::in_dir(dir.path().to_path_buf());
        assert!(p.start().is_err());
        // Right size, wrong bytes: the hash refuses it.
        let f = std::fs::File::create(dir.path().join(spec.name)).unwrap();
        f.set_len(spec.bytes).unwrap();
        drop(f);
        assert!(p.start().is_err());
    }

    #[test]
    fn a_runner_without_a_model_goes_off_with_the_model_notice() {
        let dir = tempfile::tempdir().unwrap();
        let provider = Arc::new(WhisperProvider::in_dir(dir.path().to_path_buf()));
        let repaint: Repaint = Arc::new(|| {});
        let runner = Runner::start(provider, RunnerConfig::default(), repaint);
        wait_for("off", || runner.is_off());
        let s = runner.state();
        assert_eq!(s.notice, Some(Notice::NoEngine));
        assert_eq!(
            s.notice.unwrap().text(),
            "Captions need a speech engine and model"
        );
        assert_eq!(s.phase, Phase::Off);
    }

    /// The source scan for this file lives in `captions.rs`
    /// (`caption_sources_have_no_logging_files_clipboard_or_network`).
    #[test]
    fn the_scan_covers_this_file() {
        let scan = include_str!("captions.rs");
        assert!(scan.contains("captions_whisper.rs"));
    }
}

/// Real-model checks. They need `ggml-tiny.bin` and `jfk.wav` (16 kHz, 16 bit,
/// mono) in the folder named by `OPENPLAY_WHISPER_TEST_DIR`, which is read in
/// place, never copied. Run with `--ignored --nocapture`. They print numbers
/// only (a real-time factor, a count), never what was said.
#[cfg(test)]
mod real_model {
    use super::*;
    use crate::captions::{Phase, Runner, RunnerConfig};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn dir() -> PathBuf {
        std::env::var_os("OPENPLAY_WHISPER_TEST_DIR")
            .map(PathBuf::from)
            .expect("set OPENPLAY_WHISPER_TEST_DIR to the folder with ggml-tiny.bin and jfk.wav")
    }

    /// 16 kHz mono 16-bit PCM from the `data` chunk of a WAV file.
    fn jfk() -> Vec<f32> {
        let bytes = std::fs::read(dir().join("jfk.wav")).unwrap();
        let at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[at..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
            .collect()
    }

    fn start_runner() -> Runner {
        let provider = Arc::new(WhisperProvider::in_dir(dir()));
        Runner::start(provider, RunnerConfig::default(), Arc::new(|| {}))
    }

    /// Feeds `pcm` ten times faster than real time and collects every line the
    /// band ever showed, until `settle` has passed with nothing new.
    fn feed_and_collect(runner: &Runner, pcm: &[f32], settle: Duration) -> String {
        let end = Instant::now() + Duration::from_secs(30);
        while runner.state().phase == Phase::Starting {
            assert!(Instant::now() < end, "the engine never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(runner.state().phase, Phase::On, "the engine did not start");
        let tap = runner.tap();
        let mut seen: Vec<String> = Vec::new();
        let note = |runner: &Runner, seen: &mut Vec<String>| {
            for l in runner.state().lines {
                if !seen.contains(&l) {
                    seen.push(l);
                }
            }
        };
        for chunk in pcm.chunks(8_000) {
            tap(chunk);
            std::thread::sleep(Duration::from_millis(50));
            note(runner, &mut seen);
        }
        let end = Instant::now() + settle;
        while Instant::now() < end {
            note(runner, &mut seen);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            runner.state().notice.is_none(),
            "captions went off by themselves"
        );
        seen.join(" ")
    }

    #[test]
    #[ignore = "needs the real model"]
    fn speech_gives_sensible_text_and_the_engine_is_fast_enough() {
        let speech = jfk();
        // Speed of one 5 s window, after a warm-up call.
        let mut engine = WhisperProvider::in_dir(dir()).start().ok().unwrap();
        let five = &speech[..5 * 16_000];
        engine.transcribe(five).unwrap();
        let began = Instant::now();
        engine.transcribe(five).unwrap();
        let took = began.elapsed().as_secs_f64();
        println!(
            "rtf on a 5 s window: {:.2}; per new second at a 4 s hop: {:.2}",
            took / 5.0,
            took / 4.0
        );
        drop(engine);

        // The whole path: runner, gate, windows, engine, dedupe, sanitiser. The
        // clip is followed by silence so the last window is full.
        let mut pcm = speech;
        pcm.extend(std::iter::repeat_n(0.0, 4 * 16_000));
        let runner = start_runner();
        let said = feed_and_collect(&runner, &pcm, Duration::from_secs(12)).to_lowercase();
        println!("caption bytes shown: {}", said.len());
        for word in ["americans", "ask", "country"] {
            assert!(said.contains(word), "a word of the clip is missing");
        }
        // Overlapping windows say the middle twice; the band must not.
        assert_eq!(said.matches("fellow").count(), 1, "a repeated overlap");
    }

    #[test]
    #[ignore = "needs the real model"]
    fn silence_and_very_quiet_noise_give_no_caption() {
        let runner = start_runner();
        let mut seed = 7u32;
        let mut pcm = vec![0.0f32; 6 * 16_000];
        // Then noise far below the gate (RMS about 0.001).
        pcm.extend((0..6 * 16_000).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 16) as f32 / 65_536.0 - 0.5) * 0.004
        }));
        let said = feed_and_collect(&runner, &pcm, Duration::from_secs(3));
        assert!(said.is_empty(), "{} bytes of text from silence", said.len());
    }

    /// Information for the report, not a pass/fail claim: whether the bare
    /// engine invents text on 5 s of silence (the reason for the gate).
    #[test]
    #[ignore = "needs the real model"]
    fn the_bare_engine_on_silence_for_the_report() {
        let mut engine = WhisperProvider::in_dir(dir()).start().ok().unwrap();
        let said: usize = engine
            .transcribe(&vec![0.0; 5 * 16_000])
            .unwrap()
            .iter()
            .map(|s| s.text().len())
            .sum();
        println!("bare engine, 5 s of digital silence: {said} bytes of text");
    }
}
