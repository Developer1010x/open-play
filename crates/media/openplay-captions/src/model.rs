//! The pinned model table and the check that runs before any engine opens a
//! model file. The file is looked up by **name from the table**, never by a path
//! from config. The size is checked first (exact bytes), then the SHA-256, and
//! only a file that passes is returned as a [`VerifiedModel`]. Nothing the user
//! placed is ever deleted or modified, and a mismatch is never loaded.
//!
//! Limit: the engine re-opens the file by path after this check. Someone who can
//! write to the data directory can already replace the receiver's keys, so that
//! race is the same trust level as the directory (design note, section 10).

use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// One pinned model file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub name: &'static str,
    /// Exact size in bytes.
    pub bytes: u64,
    /// Lowercase hex SHA-256.
    pub sha256: &'static str,
}

/// The pinned table, copied from `docs/live-captions-design.md` section 5
/// (Hugging Face `ggerganov/whisper.cpp`, LFS object ids, read 2026-12-15).
///
/// Only `ggml-tiny.bin` was recomputed from a real download (2026-12-17, by the
/// `download` module); the other rows are still from the Hugging Face API. A
/// test keeps this table equal to the note, but only a download can show the
/// note is right.
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        name: "ggml-tiny.bin",
        bytes: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    },
    ModelSpec {
        name: "ggml-tiny.en.bin",
        bytes: 77_704_715,
        sha256: "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
    },
    ModelSpec {
        name: "ggml-base.bin",
        bytes: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    ModelSpec {
        name: "ggml-base.en.bin",
        bytes: 147_964_211,
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    },
    ModelSpec {
        name: "ggml-tiny-q5_1.bin",
        bytes: 32_152_673,
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
    },
    ModelSpec {
        name: "ggml-base-q5_1.bin",
        bytes: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    },
];

/// Why a model was refused. No file contents in any variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("the model name is not in the pinned table")]
    UnknownName,
    #[error("the model name is not a plain file name")]
    BadName,
    #[error("the model file is missing or cannot be read")]
    Unreadable,
    #[error("the model path is a link or not a regular file")]
    NotRegularFile,
    #[error("the model file is larger than its pinned size")]
    TooLarge,
    #[error("the model file is not its pinned size")]
    WrongSize,
    #[error("the model file does not match its pinned hash")]
    HashMismatch,
}

/// A model that passed [`verify_model`]. Only this type should reach an engine.
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedModel {
    name: &'static str,
    path: PathBuf,
}

impl VerifiedModel {
    /// For the downloader only: it has just compared the SHA-256 of exactly the
    /// pinned number of bytes with the pinned digest, and renamed the file to
    /// `path`. Nothing else may call this.
    #[cfg(feature = "download")]
    pub(crate) fn proven_by_download(name: &'static str, path: PathBuf) -> Self {
        Self { name, path }
    }

    /// The model's name in the pinned table.
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// Where the verified file is on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Debug for VerifiedModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VerifiedModel({})", self.name)
    }
}

/// Finds a pinned entry by exact name.
pub fn find_spec(name: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.name == name)
}

/// Verifies `dir/<spec.name>` against `spec`. Callers pass an entry from
/// [`MODELS`] (see [`find_spec`]); tests pass a synthetic one.
pub fn verify_model(dir: &Path, spec: &ModelSpec) -> Result<VerifiedModel, ModelError> {
    let name = spec.name;
    if name.is_empty()
        || name == "."
        || name.contains("..")
        || name.contains(['/', '\\', '\0'])
        || name.ends_with(".part")
    {
        return Err(ModelError::BadName);
    }
    let path = dir.join(name);

    let link = fs::symlink_metadata(&path).map_err(|_| ModelError::Unreadable)?;
    if !link.file_type().is_file() {
        return Err(ModelError::NotRegularFile);
    }
    let file = File::open(&path).map_err(|_| ModelError::Unreadable)?;
    // Size from the open handle, so what is hashed is what was measured.
    let len = file.metadata().map_err(|_| ModelError::Unreadable)?.len();
    if len > spec.bytes {
        return Err(ModelError::TooLarge);
    }
    if len != spec.bytes {
        return Err(ModelError::WrongSize);
    }

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut seen: u64 = 0;
    // `take` bounds the read even if the file grows while it is hashed.
    let mut reader = file.take(spec.bytes + 1);
    loop {
        let n = reader.read(&mut buf).map_err(|_| ModelError::Unreadable)?;
        if n == 0 {
            break;
        }
        seen += n as u64;
        hasher.update(&buf[..n]);
    }
    if seen > spec.bytes {
        return Err(ModelError::TooLarge);
    }
    if seen != spec.bytes {
        return Err(ModelError::WrongSize);
    }
    if !hex_eq_constant_time(&hasher.finalize(), spec.sha256) {
        return Err(ModelError::HashMismatch);
    }
    Ok(VerifiedModel { name, path })
}

/// Compares a digest with a lowercase hex string without an early exit.
pub(crate) fn hex_eq_constant_time(digest: &[u8], hex: &str) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let hex = hex.as_bytes();
    if hex.len() != digest.len() * 2 {
        return false;
    }
    let mut diff = 0u8;
    for (i, b) in digest.iter().enumerate() {
        diff |= DIGITS[(b >> 4) as usize] ^ hex[2 * i];
        diff |= DIGITS[(b & 15) as usize] ^ hex[2 * i + 1];
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A synthetic pinned entry for `content`. Leaks the strings: test only.
    fn spec_for(name: &str, content: &[u8]) -> ModelSpec {
        ModelSpec {
            name: Box::leak(name.to_string().into_boxed_str()),
            bytes: content.len() as u64,
            sha256: Box::leak(hex(content).into_boxed_str()),
        }
    }

    fn put(dir: &Path, name: &str, content: &[u8]) {
        File::create(dir.join(name))
            .unwrap()
            .write_all(content)
            .unwrap();
    }

    #[test]
    fn good_file_passes() {
        let d = tempfile::tempdir().unwrap();
        let c = b"pretend model bytes";
        put(d.path(), "m.bin", c);
        let v = verify_model(d.path(), &spec_for("m.bin", c)).unwrap();
        assert_eq!(v.name(), "m.bin");
        assert_eq!(v.path(), d.path().join("m.bin"));
    }

    #[test]
    fn one_flipped_byte_fails() {
        let d = tempfile::tempdir().unwrap();
        let c = b"pretend model bytes".to_vec();
        let spec = spec_for("m.bin", &c);
        let mut bad = c.clone();
        bad[7] ^= 1;
        put(d.path(), "m.bin", &bad);
        assert_eq!(verify_model(d.path(), &spec), Err(ModelError::HashMismatch));
    }

    #[test]
    fn wrong_size_fails_both_ways() {
        let d = tempfile::tempdir().unwrap();
        let c = b"0123456789";
        let spec = spec_for("m.bin", c);
        put(d.path(), "m.bin", b"012345678");
        assert_eq!(verify_model(d.path(), &spec), Err(ModelError::WrongSize));
        put(d.path(), "m.bin", b"0123456789X");
        assert_eq!(verify_model(d.path(), &spec), Err(ModelError::TooLarge));
    }

    #[test]
    fn missing_file_fails() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            verify_model(d.path(), &spec_for("m.bin", b"x")),
            Err(ModelError::Unreadable)
        );
    }

    #[test]
    fn bad_names_are_refused_even_if_the_file_is_right() {
        let d = tempfile::tempdir().unwrap();
        let c = b"data";
        put(d.path(), "m.bin.part", c);
        for name in ["../m.bin", "a/m.bin", "m.bin.part", "", "..", "a\\b"] {
            assert_eq!(
                verify_model(d.path(), &spec_for(name, c)),
                Err(ModelError::BadName),
                "{name}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let c = b"data";
        put(d.path(), "real.bin", c);
        std::os::unix::fs::symlink(d.path().join("real.bin"), d.path().join("m.bin")).unwrap();
        assert_eq!(
            verify_model(d.path(), &spec_for("m.bin", c)),
            Err(ModelError::NotRegularFile)
        );
    }

    #[test]
    fn directory_is_refused() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("m.bin")).unwrap();
        assert_eq!(
            verify_model(d.path(), &spec_for("m.bin", b"x")),
            Err(ModelError::NotRegularFile)
        );
    }

    #[test]
    fn constant_time_compare_agrees_with_equality() {
        let d = Sha256::digest(b"a");
        assert!(hex_eq_constant_time(&d, &hex(b"a")));
        assert!(!hex_eq_constant_time(&d, &hex(b"b")));
        assert!(!hex_eq_constant_time(&d, "abcd"));
        assert!(!hex_eq_constant_time(&d, &hex(b"a").to_uppercase()));
    }

    #[test]
    fn find_spec_is_exact() {
        assert!(find_spec("ggml-tiny.bin").is_some());
        assert!(find_spec("ggml-tiny.bin ").is_none());
        assert!(find_spec("../ggml-tiny.bin").is_none());
    }
}
