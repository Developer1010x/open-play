//! The file-name rule for names a remote sender announces.

use thiserror::Error;

/// Longest name accepted, in UTF-8 bytes. Under the usual 255-byte limit so
/// that " (9999)" fits after it.
pub const MAX_NAME_BYTES: usize = 200;

/// Why a name was refused. Never holds the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NameError {
    #[error("the file name is empty")]
    Empty,
    #[error("the file name is too long")]
    TooLong,
    #[error("the file name has a folder part (a slash, backslash, `..` or a drive)")]
    PathLike,
    #[error("the file name has a control, hidden or direction-changing character")]
    HiddenCharacter,
    #[error("the file name has a character Windows does not allow")]
    BadCharacter,
    #[error("the file name is reserved on Windows")]
    Reserved,
}

/// Turn a name from the network into one safe file name, or refuse it.
///
/// Refused: empty, `.` and `..`, any `/` or `\`, any `:` (drive letters and
/// Windows data streams), NUL and other control characters, hidden and
/// bidi characters, `<>"|?*`, Windows device names (`CON`, `NUL`, `COM1`,
/// also with an extension: `con.txt`), and more than [`MAX_NAME_BYTES`].
///
/// Only one thing is repaired, because it is harmless: spaces at the start
/// and spaces and dots at the end are trimmed (Windows drops them silently,
/// so keeping them would make the stored name differ from the checked one).
/// A name that is empty after that is refused.
pub fn sanitize_file_name(raw: &str) -> Result<String, NameError> {
    if raw.len() > MAX_NAME_BYTES * 4 {
        return Err(NameError::TooLong); // do not scan a huge string
    }
    // Hostile characters first, so the error is the most telling one.
    if raw.contains(['/', '\\', ':']) {
        return Err(NameError::PathLike);
    }
    if raw.chars().any(openplay_protocol::is_hidden_or_misleading) {
        return Err(NameError::HiddenCharacter);
    }
    if raw.contains(['<', '>', '"', '|', '?', '*']) {
        return Err(NameError::BadCharacter);
    }
    // Our own temporary files are `.openplay-<run>-<id>-<n>.part`; a sender must not
    // be able to occupy one of those names.
    if raw
        .trim_start()
        .to_ascii_lowercase()
        .starts_with(".openplay-")
    {
        return Err(NameError::BadCharacter);
    }
    let name = raw.trim_start_matches(' ').trim_end_matches([' ', '.']);
    if name.is_empty() {
        // "", "   ", ".", ".." and "..." all end here.
        return Err(if raw.is_empty() {
            NameError::Empty
        } else if raw.chars().all(|c| c == '.' || c == ' ') && raw.contains("..") {
            NameError::PathLike
        } else {
            NameError::Empty
        });
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if is_reserved(name) {
        return Err(NameError::Reserved);
    }
    Ok(name.to_string())
}

fn is_reserved(name: &str) -> bool {
    // The device name is what comes before the first dot ("con.txt" is CON).
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let up = stem.to_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    // COM1-9 and LPT1-9, including the superscript digits Windows also treats
    // as device numbers.
    for prefix in ["COM", "LPT"] {
        if let Some(rest) = up.strip_prefix(prefix) {
            let mut it = rest.chars();
            if let (Some(c), None) = (it.next(), it.next()) {
                if matches!(c, '1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}') {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_refused() {
        for bad in [
            "../../etc/passwd",
            "/etc/passwd",
            "C:\\x",
            "C:x",
            "a\\b",
            "a/b",
            "..",
            ".",
            "...",
            "a\0b",
            "a\nb",
            "a\u{202e}txt.exe",
            "",
            "   ",
            "CON",
            "con.txt",
            "Nul",
            "COM1",
            "lpt9.log",
            "COM\u{b9}",
            "CONIN$",
            "a:stream",
            "a<b",
            "a?b",
        ] {
            assert!(sanitize_file_name(bad).is_err(), "{bad:?} must be refused");
        }
        assert_eq!(sanitize_file_name(".."), Err(NameError::PathLike));
        assert_eq!(
            sanitize_file_name("../../etc/passwd"),
            Err(NameError::PathLike)
        );
        assert_eq!(sanitize_file_name("a\0b"), Err(NameError::HiddenCharacter));
        assert_eq!(sanitize_file_name("CON"), Err(NameError::Reserved));
        assert_eq!(sanitize_file_name(""), Err(NameError::Empty));
    }

    #[test]
    fn our_own_temporary_names_cannot_be_claimed_by_a_sender() {
        assert!(sanitize_file_name(".openplay-1-0.part").is_err());
        assert!(sanitize_file_name("  .OpenPlay-7-2.part").is_err());
        assert!(sanitize_file_name(".openplay").is_ok());
    }

    #[test]
    fn very_long_names_are_refused() {
        assert_eq!(
            sanitize_file_name(&"a".repeat(MAX_NAME_BYTES + 1)),
            Err(NameError::TooLong)
        );
        assert_eq!(
            sanitize_file_name(&"a".repeat(1_000_000)),
            Err(NameError::TooLong)
        );
        assert!(sanitize_file_name(&"a".repeat(MAX_NAME_BYTES)).is_ok());
        // Bytes, not characters.
        assert_eq!(
            sanitize_file_name(&"é".repeat(MAX_NAME_BYTES / 2 + 1)),
            Err(NameError::TooLong)
        );
    }

    #[test]
    fn plain_names_pass_and_harmless_ends_are_trimmed() {
        assert_eq!(sanitize_file_name("photo.jpg").unwrap(), "photo.jpg");
        assert_eq!(
            sanitize_file_name("my file (2).txt").unwrap(),
            "my file (2).txt"
        );
        assert_eq!(sanitize_file_name(".bashrc").unwrap(), ".bashrc");
        assert_eq!(sanitize_file_name("日本語.txt").unwrap(), "日本語.txt");
        assert_eq!(sanitize_file_name("  a.txt. . ").unwrap(), "a.txt");
        assert_eq!(sanitize_file_name("console.txt").unwrap(), "console.txt");
        assert_eq!(sanitize_file_name("COM10").unwrap(), "COM10");
    }
}
