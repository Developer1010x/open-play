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
    src.split("#[cfg(test)]\nmod tests").next().unwrap()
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
    // `download.rs` only exists in a build with that feature, so its own test
    // scans it; the six files always present are checked here.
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
    // The one allowed mention: the optional engine dependency (spike, #117
    // slice 0). It must stay optional, so a default build has no whisper.
    let mut kept = String::new();
    for line in deps.lines() {
        if line.starts_with("whisper-rs") || line.starts_with("ureq") || line.starts_with("rustls")
        {
            assert!(line.contains("optional = true"), "{line} must be optional");
        } else if !line.trim_start().starts_with('#')
            && !line.starts_with("whisper =")
            && !line.starts_with("download =")
        {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    let deps = kept.as_str();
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
        manifest.contains("default = []"),
        "the whisper and download features must stay off by default"
    );
    // `download` is its own feature: `whisper` must not switch it on.
    let whisper = manifest
        .lines()
        .find(|l| l.starts_with("whisper = "))
        .unwrap();
    assert!(!whisper.contains("ureq") && !whisper.contains("download"));
}

/// The normal-dependency tree of this crate with exactly `features`, as crate
/// names. `--offline` is tried first so a developer's machine stays off the
/// network; a clean CI runner has not downloaded the crates of a feature it
/// never builds (whisper-rs-sys), and `cargo tree` needs their manifests, so
/// the second attempt is allowed to fetch them.
fn tree(features: &str) -> Vec<String> {
    let run = |offline: bool| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut cmd = std::process::Command::new(cargo);
        cmd.args(["tree", "--locked", "-e", "normal", "--prefix", "none"]);
        if offline {
            cmd.arg("--offline");
        }
        cmd.arg("--manifest-path")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .arg("--no-default-features");
        if !features.is_empty() {
            cmd.args(["--features", features]);
        }
        cmd.output().expect("cargo tree could not run")
    };
    let mut out = run(true);
    if !out.status.success() {
        out = run(false);
    }
    assert!(
        out.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut names: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Crates which make an HTTP request or speak TLS, or which could.
const NETWORK: &[&str] = &[
    "ureq",
    "ureq-proto",
    "reqwest",
    "hyper",
    "http",
    "httparse",
    "h2",
    "rustls",
    "rustls-native-certs",
    "webpki-roots",
    "webpki-root-certs",
    "native-tls",
    "openssl",
    "tokio",
];

#[test]
fn only_the_download_feature_brings_an_http_crate() {
    for features in ["", "whisper"] {
        let names = tree(features);
        assert!(names.iter().any(|n| n == "openplay-captions"));
        for bad in NETWORK {
            assert!(
                !names.iter().any(|n| n == bad),
                "{bad} is in the tree with features `{features}`"
            );
        }
    }
    let names = tree("download");
    // Positive control: the check can see an HTTP crate when there is one.
    assert!(names.iter().any(|n| n == "ureq"), "{names:?}");
    // The banned stacks never come with it (deny.toml bans them too).
    for bad in [
        "openssl",
        "native-tls",
        "reqwest",
        "hyper",
        "tokio",
        "webpki-roots",
        "webpki-root-certs",
    ] {
        assert!(!names.iter().any(|n| n == bad), "{bad} with download");
    }
    // `whisper` and `download` do not imply each other.
    assert!(!names.iter().any(|n| n.starts_with("whisper-rs")));
}

#[cfg(feature = "download")]
#[test]
fn the_downloader_source_has_no_logging_or_printing() {
    let src =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/download.rs")).unwrap();
    for line in non_test(&src)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
    {
        for b in [
            "tracing",
            "println!",
            "eprintln!",
            "dbg!",
            "log::",
            "print!(",
        ] {
            assert!(!line.contains(b), "download.rs: `{b}` in `{line}`");
        }
    }
}
