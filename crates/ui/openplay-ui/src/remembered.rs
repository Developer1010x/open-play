//! What a window remembers by itself between two starts: the page that was open
//! and the size of the text.
//!
//! It is one small file beside the config file, `config.window.toml` for
//! `config.toml`, with one `key = "value"` on each line. The config file itself is
//! the person's: nothing is written there that they did not choose. Nothing in this
//! file is needed to start. A file that is missing, damaged or too large counts as
//! empty, and a value that no window knows counts as not there.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use tracing::warn;

/// Largest file read. Two short lines are far under it.
const MAX_FILE_BYTES: u64 = 4 * 1024;
/// Longest key or value.
const MAX_WORD_CHARS: usize = 40;

/// The remembered words of one window.
pub(crate) struct Remembered {
    path: PathBuf,
    values: BTreeMap<String, String>,
}

/// Only plain words are kept, so nothing has to be escaped.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_WORD_CHARS
        && text.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
            let key = key.trim();
            (is_word(key) && is_word(value)).then(|| (key.to_string(), value.to_string()))
        })
        .collect()
}

fn read(path: &Path) -> BTreeMap<String, String> {
    let text = std::fs::metadata(path).and_then(|meta| {
        if meta.len() > MAX_FILE_BYTES {
            return Err(io::Error::other("the file is too large"));
        }
        std::fs::read_to_string(path)
    });
    match text {
        Ok(text) => parse(&text),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                warn!("Cannot read what the window remembered: {e}");
            }
            BTreeMap::new()
        }
    }
}

impl Remembered {
    /// Reads what is remembered for the window with this config file.
    pub(crate) fn beside(config_path: &Path) -> Self {
        let path = config_path.with_extension("window.toml");
        Self {
            values: read(&path),
            path,
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// Remembers `value`, a plain word, for this run and in the file.
    pub(crate) fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        debug_assert!(is_word(key) && is_word(value));
        self.values.insert(key.to_string(), value.to_string());
        // Read again: another OpenPlay window may have written meanwhile.
        let mut all = read(&self.path);
        all.insert(key.to_string(), value.to_string());
        let text: String = all
            .iter()
            .map(|(k, v)| format!("{k} = \"{v}\"\n"))
            .collect();
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Under another name first, so that a crash leaves the old file whole.
        let temp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let saved = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &self.path));
        if saved.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_survives_a_restart_and_two_windows_keep_each_others() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "display_name = \"Desk\"\n").unwrap();
        let mut a = Remembered::beside(&config);
        let mut b = Remembered::beside(&config);
        assert_eq!(a.get("page"), None);
        a.set("page", "share").unwrap();
        b.set("text_size", "large").unwrap();
        let later = Remembered::beside(&config);
        assert_eq!(later.get("page"), Some("share"));
        assert_eq!(later.get("text_size"), Some("large"));
        // The person's own file is not touched, and nothing is left lying about.
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "display_name = \"Desk\"\n"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_damaged_file_counts_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let path = dir.path().join("config.window.toml");
        for damaged in [
            &b"\xff\xfe\x00"[..],
            b"page",
            b"page = share",
            b"page = \"../../etc\"",
            b"= \"share\"",
            &[b'x'; 10_000],
        ] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(Remembered::beside(&config).get("page"), None);
        }
        // One good line among bad ones is used.
        std::fs::write(&path, "???\npage = \"receive\"\n").unwrap();
        assert_eq!(Remembered::beside(&config).get("page"), Some("receive"));
    }
}
