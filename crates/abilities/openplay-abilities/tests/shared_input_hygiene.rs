//! A scan of the Shared Keyboard and Mouse source: nothing in it may write
//! a key anywhere. The tests are here, not in the module, so the module's own
//! files contain none of the forbidden text.

use std::path::Path;

const FORBIDDEN: [&str; 8] = [
    "tracing",
    "log::",
    "println!",
    "eprintln!",
    "dbg!",
    "format!(\"{:?}\"",
    "impl std::fmt::Display",
    "impl fmt::Display",
];

fn sources() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/input");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            out.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
    out
}

#[test]
fn the_module_never_logs_or_displays() {
    let files = sources();
    assert!(files.len() >= 7, "the scan found too few files");
    for (name, text) in files {
        for bad in FORBIDDEN {
            assert!(!text.contains(bad), "{name} contains {bad}");
        }
        // Any format string with a debug placeholder is a way to print an
        // event; none is needed here.
        assert!(!text.contains("{:?}"), "{name} has a debug placeholder");
        assert!(!text.contains("{:#?}"), "{name} has a debug placeholder");
    }
}

#[test]
fn the_module_adds_no_dependency_on_a_logger() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest.split("[dev-dependencies]").next().unwrap();
    assert!(!deps.contains("tracing"));
    assert!(!deps.contains("\nlog"));
}
