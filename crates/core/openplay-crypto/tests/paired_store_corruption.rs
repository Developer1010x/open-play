//! A damaged remembered-devices file must never be turned into an empty store
//! that a later save overwrites. See `PairedStore::load` in `pairing.rs`.

use std::path::{Path, PathBuf};

use openplay_crypto::pairing::PairedStore;

fn corrupt_path(path: &Path) -> PathBuf {
    let mut aside = path.to_path_buf().into_os_string();
    aside.push(".corrupt");
    PathBuf::from(aside)
}

/// A store holding two devices, and the exact bytes on disk.
fn two_devices(dir: &Path) -> (PairedStore, PathBuf, Vec<u8>) {
    let path = dir.join("paired-senders.json");
    let store = PairedStore::new(path.clone());
    store.remember("device-one", "secret-one").unwrap();
    store.remember("device-two", "secret-two").unwrap();
    assert_eq!(store.count(), 2);
    let good = std::fs::read(&path).unwrap();
    (store, path, good)
}

/// Every way a file can be damaged, as the bytes left on disk.
fn damage(good: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("truncated", good[..good.len() / 2].to_vec()),
        ("garbage", b"\x00\xff\xfe not json at all \x01".to_vec()),
        ("empty", Vec::new()),
        ("whitespace only", b"  \n".to_vec()),
        ("json null", b"null".to_vec()),
        ("json array", b"[\"device-one\",\"device-two\"]".to_vec()),
        ("values of the wrong type", br#"{"device-one":1}"#.to_vec()),
        ("trailing garbage", [good, b"}}"].concat()),
    ]
}

#[test]
fn a_damaged_file_is_set_aside_intact_and_never_replaced_by_an_empty_store() {
    for index in 0..damage(b"{\"a\":\"b\"}").len() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path, good) = two_devices(dir.path());
        let (what, bytes) = damage(&good).swap_remove(index);
        std::fs::write(&path, &bytes).unwrap();

        // A save refuses, instead of writing one device over two.
        assert!(store.remember("device-three", "s3").is_err(), "{what}");
        assert!(!path.exists(), "{what}: nothing was written in its place");
        assert_eq!(
            std::fs::read(corrupt_path(&path)).unwrap(),
            bytes,
            "{what}: the damaged bytes are kept exactly"
        );
    }
}

#[test]
fn removing_or_forgetting_on_a_damaged_file_also_refuses_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, path, good) = two_devices(dir.path());
    let broken = good[..good.len() - 3].to_vec();
    std::fs::write(&path, &broken).unwrap();
    assert!(store.forget("device-one").is_err());
    assert_eq!(std::fs::read(corrupt_path(&path)).unwrap(), broken);
}

#[test]
fn a_lookup_on_a_damaged_file_finds_nothing_so_the_code_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let (store, path, good) = two_devices(dir.path());
    std::fs::write(&path, &good[..good.len() / 2]).unwrap();
    // Failing closed: an unreadable file never counts as "remembered".
    assert_eq!(store.secret("device-one"), None);
    assert_eq!(store.count(), 0);
    // The read moved the damaged file aside; it is still recoverable by hand.
    assert_eq!(
        std::fs::read(corrupt_path(&path)).unwrap(),
        &good[..good.len() / 2]
    );
}

#[cfg(unix)]
#[test]
fn the_file_written_after_a_damaged_one_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (store, path, _good) = two_devices(dir.path());
    std::fs::write(&path, b"garbage").unwrap();
    let _ = store.remember("x", "y");
    store.remember("device-three", "s3").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

/// A second damage event replaces the first `.corrupt` copy. If the first one
/// held the only copy of the good data, it is gone.
#[test]
#[ignore = "BUG: pairing.rs:278 renames over an existing <file>.corrupt, so a second damage event destroys the first backup"]
fn a_second_damaged_file_does_not_destroy_the_first_backup() {
    let dir = tempfile::tempdir().unwrap();
    let (store, path, good) = two_devices(dir.path());

    // First damage: half the good file. Set aside as `.corrupt`.
    let first = good[..good.len() / 2].to_vec();
    std::fs::write(&path, &first).unwrap();
    assert!(store.remember("device-three", "s3").is_err());
    // The app carries on and saves a new store.
    store.remember("device-three", "s3").unwrap();

    // Second damage, before anyone recovered the first backup.
    std::fs::write(&path, b"second garbage").unwrap();
    assert!(store.remember("device-four", "s4").is_err());

    let backups: Vec<Vec<u8>> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt"))
        .map(|e| std::fs::read(e.path()).unwrap())
        .collect();
    assert!(
        backups.contains(&first),
        "the first damaged file was lost; backups: {backups:?}"
    );
}
