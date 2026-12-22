//! Compiles UxPlay's FairPlay C (`third_party/uxplay/lib/playfair/`,
//! `fairplay_playfair.c`), unmodified, into a static library for the tests.
//!
//! Not on Windows (UxPlay's C is not written for MSVC): there the crate is
//! empty and every accessor returns `None`. Elsewhere a failure to compile is
//! a build failure, never a silent skip.
//!
//! The pairing and stream-cipher C (`crypto.c`, `srp.c`, `pairing.c`,
//! `mirror_buffer.c`) needs OpenSSL's headers. They are looked up with
//! pkg-config; without them that part is left out, said so in a cargo
//! warning, and its accessor returns `None`.

use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(uxplay_c)");
    println!("cargo::rustc-check-cfg=cfg(uxplay_openssl)");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        println!("cargo::warning=uxplay-ref: UxPlay's C is not built on Windows; the comparison tests are skipped there");
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let lib = manifest.join("../../third_party/uxplay/lib");
    let pf = lib.join("playfair");
    let files = [
        pf.join("playfair.c"),
        pf.join("omg_hax.c"),
        pf.join("hand_garble.c"),
        pf.join("modified_md5.c"),
        pf.join("sap_hash.c"),
        lib.join("fairplay_playfair.c"),
        manifest.join("c/tables.c"),
    ];
    for f in &files {
        println!("cargo::rerun-if-changed={}", f.display());
    }
    println!("cargo::rerun-if-changed={}", pf.join("omg_hax.h").display());
    cc::Build::new()
        .files(&files)
        .include(&lib)
        // UxPlay's own code, compiled as it is: its warnings are not ours to fix.
        .warnings(false)
        .flag_if_supported("-w")
        .opt_level(2)
        .compile("uxplay_ref_playfair");
    if target_os != "macos" {
        // sin() and fabs() in modified_md5.c
        println!("cargo::rustc-link-lib=m");
    }
    println!("cargo::rustc-cfg=uxplay_c");

    let Ok(ssl) = pkg_config::Config::new()
        .atleast_version("1.1.1")
        .probe("openssl")
    else {
        println!("cargo::warning=uxplay-ref: OpenSSL headers not found (pkg-config openssl); the pairing comparisons with UxPlay's C are skipped");
        return;
    };
    let crypto = [
        lib.join("crypto.c"),
        lib.join("srp.c"),
        lib.join("pairing.c"),
        lib.join("mirror_buffer.c"),
    ];
    for f in &crypto {
        println!("cargo::rerun-if-changed={}", f.display());
    }
    let mut build = cc::Build::new();
    build
        .files(&crypto)
        .include(&lib)
        .warnings(false)
        .flag_if_supported("-w")
        .opt_level(2);
    for inc in &ssl.include_paths {
        build.include(inc);
    }
    build.compile("uxplay_ref_crypto");
    // pkg-config's probe already printed the link lines for libssl/libcrypto.
    println!("cargo::rustc-cfg=uxplay_openssl");
}
