//! Source and dependency hygiene (design note, section 11).

use std::fs;
use std::path::Path;

fn sources() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .collect()
}

/// The test modules may name the macros in strings; scan only non-test code.
fn non_test(src: &str) -> &str {
    src.split("#[cfg(test)]").next().unwrap()
}

#[test]
fn no_logging_or_printing_in_the_crate() {
    let banned = [
        "tracing",
        "println!",
        "eprintln!",
        "dbg!",
        "log::",
        "print!(",
    ];
    let found = sources();
    assert!(found.len() >= 6, "scanned too few files");
    for (name, src) in found {
        // Comments may mention the words; look at code lines only.
        for line in non_test(&src)
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
        {
            for b in banned {
                assert!(!line.contains(b), "{name}: `{b}` in `{line}`");
            }
        }
    }
}

#[test]
fn default_dependencies_have_no_http_or_whisper_crate() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest.split("[dev-dependencies]").next().unwrap();
    for banned in [
        "whisper",
        "reqwest",
        "ureq",
        "hyper",
        "tokio",
        "tracing",
        "cpal",
        "gstreamer",
    ] {
        assert!(!deps.contains(banned), "{banned} in dependencies");
    }
    assert!(
        !manifest.contains("[features]"),
        "a feature needs its own review"
    );
}
