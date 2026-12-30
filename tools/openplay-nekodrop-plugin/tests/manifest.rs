//! `plugin.json` against the rules of NekoDrop's manifest schema that matter
//! for this plugin, and against the crate itself.

use serde_json::Value;

fn manifest() -> Value {
    serde_json::from_str(include_str!("../plugin.json")).unwrap()
}

fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

#[test]
fn the_manifest_fits_the_schema_and_this_crate() {
    let manifest = manifest();
    for required in ["id", "name", "version", "kind"] {
        assert!(manifest[required].is_string(), "{required}");
    }
    assert_eq!(manifest["api"], 2);
    assert_eq!(manifest["kind"], "transport");
    assert_eq!(manifest["category"], "protocol");
    assert!(manifest.get("builtin").is_none());

    let id = manifest["id"].as_str().unwrap();
    assert!((3..=64).contains(&id.len()));
    assert!(id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-'));
    assert!(id.as_bytes()[0].is_ascii_alphanumeric());
    assert!(!id.starts_with("org.nekodrop."));

    // The version of the crate, without what follows a dash: NekoDrop takes
    // numbers only.
    let version = manifest["version"].as_str().unwrap();
    assert!(is_version(version));
    let ours = env!("CARGO_PKG_VERSION");
    assert_eq!(version, ours.split('-').next().unwrap());
    // The loopback permission needs this version, by the documentation.
    assert_eq!(manifest["minNekodrop"], "2.8.0");

    assert_eq!(manifest["entry"]["type"], "exe");
    assert_eq!(
        manifest["entry"]["program"],
        concat!(env!("CARGO_PKG_NAME"), ".exe")
    );
    assert_eq!(manifest["entry"]["args"], serde_json::json!([]));
    // Where the source is: the package's notice gives the same address.
    let homepage = manifest["homepage"].as_str().unwrap();
    assert!(homepage.starts_with("https://github.com/"), "{homepage}");
}

#[test]
fn it_asks_for_no_more_than_it_needs() {
    let manifest = manifest();
    // Devices and sends, and the OpenPlay app on 127.0.0.1. No internet, no
    // receiving, no ports of its own.
    assert_eq!(
        manifest["permissions"],
        serde_json::json!(["send-files", "local-apps"])
    );
    assert!(manifest.get("firewall").is_none());
}

#[test]
fn the_token_is_a_secret_setting() {
    let manifest = manifest();
    let settings = manifest["settings"].as_array().unwrap();
    assert!(settings.len() <= 20);
    for setting in settings {
        let key = setting["key"].as_str().unwrap();
        assert!((1..=32).contains(&key.len()));
        assert!(key.as_bytes()[0].is_ascii_alphabetic());
        assert!(key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        assert!(setting["label"].is_string());
    }
    let by_key = |key: &str| settings.iter().find(|s| s["key"] == key).unwrap();
    let token = by_key("token");
    assert_eq!(token["type"], "secret");
    assert_eq!(token["maxLength"], 64);
    assert!(token.get("default").is_none());
    let port = by_key("port");
    assert_eq!(port["type"], "number");
    assert_eq!(
        port["default"],
        openplay_local_send::DEFAULT_LOCAL_SEND_PORT
    );
    assert_eq!((&port["min"], &port["max"]), (&1024.into(), &65535.into()));
}
