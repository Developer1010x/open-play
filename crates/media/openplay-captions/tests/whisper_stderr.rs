//! Proves whisper.cpp prints nothing to stderr when an engine is made and used
//! (design note, "Slice 0 findings": without the logging hooks it wrote 33
//! lines, including the model path). Needs the real `ggml-tiny.bin`, so both
//! tests are `#[ignore]`d; run with
//! `OPENPLAY_WHISPER_TEST_DIR=<folder holding ggml-tiny.bin> cargo test -p
//! openplay-captions --features whisper --test whisper_stderr -- --ignored`.
//!
//! The engine runs in a child process (this same test binary), because stderr
//! of the test process itself cannot be captured without `unsafe` fd games.

#![cfg(feature = "whisper")]

use std::path::PathBuf;
use std::process::{Command, Stdio};

use openplay_captions::{model::find_spec, verify_model, CaptionEngine, WhisperEngine};

const CHILD_FLAG: &str = "OPENPLAY_STDERR_CHILD";
const CHILD_TEST: &str = "child_makes_and_uses_an_engine";

fn model_dir() -> PathBuf {
    std::env::var_os("OPENPLAY_WHISPER_TEST_DIR")
        .map(PathBuf::from)
        .expect("set OPENPLAY_WHISPER_TEST_DIR to the folder holding ggml-tiny.bin")
}

/// Runs only as the child of the test below; a plain `--ignored` run skips it.
#[test]
#[ignore = "needs the real model; run by nothing_reaches_stderr"]
fn child_makes_and_uses_an_engine() {
    if std::env::var_os(CHILD_FLAG).is_none() {
        return;
    }
    let spec = find_spec("ggml-tiny.bin").expect("pinned");
    let model = verify_model(&model_dir(), spec).expect("model verifies");
    // Two engines: the hooks must hold for the second one as well.
    for _ in 0..2 {
        let mut engine = WhisperEngine::open_verified(&model, 2, None).expect("engine opens");
        // Five seconds of a tone with a little deterministic noise: the engine
        // really decodes. What it says is not looked at.
        let mut seed = 1u32;
        let pcm: Vec<f32> = (0..5 * 16_000)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 16) as f32 / 65_536.0 - 0.5;
                0.2 * (i as f32 * 0.05).sin() + 0.02 * noise
            })
            .collect();
        let _ = engine.transcribe(&pcm).expect("decodes");
    }
}

#[test]
#[ignore = "needs the real model"]
fn nothing_reaches_stderr_when_an_engine_is_made_and_used() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            CHILD_TEST,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_FLAG, "1")
        .env("OPENPLAY_WHISPER_TEST_DIR", model_dir())
        .stdin(Stdio::null())
        .output()
        .expect("child starts");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the child failed");
    // The child must really have run the engine, not skipped.
    assert!(
        stdout.contains("1 passed"),
        "the child did not run its test"
    );
    assert_eq!(
        out.stderr.len(),
        0,
        "{} bytes reached stderr",
        out.stderr.len()
    );
}
