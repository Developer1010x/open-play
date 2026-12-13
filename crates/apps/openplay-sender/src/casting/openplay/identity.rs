//! What a receiver knows this sender by, and where pairings are remembered.

use super::*;

/// File in the data directory listing receivers which need no code again.
pub(super) const PAIRED_FILE: &str = "paired-receivers.json";

/// File which stores the id of this install.
pub(super) const SENDER_ID_FILE: &str = "sender-id";

/// Makes the configured name safe for a `SessionRequest`.
///
/// The receiver rejects the whole request if the name is empty, too long or has
/// control characters. So we clean it here. A wrongly configured name then gets
/// slightly shortened, instead of the cast failing without any explanation.
pub(super) fn sanitise_display_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        // Also bidi overrides, zero-width and format marks: the receiver shows this
        // name on the Allow prompt, so it must not be able to hide or imitate text.
        .filter(|c| !crate::receiver_list::is_hidden_char(*c))
        .take(openplay_protocol::MAX_NAME_CHARS)
        .collect();

    if cleaned.trim().is_empty() {
        "OpenPlay Sender".to_string()
    } else {
        cleaned
    }
}

/// Random id of this install, created on first use. The receiver stores the
/// remembered secret against it.
pub(super) fn sender_id(path: PathBuf) -> String {
    if let Ok(saved) = std::fs::read_to_string(&path) {
        let saved = saved.trim();
        if !saved.is_empty() {
            return saved.to_string();
        }
    }

    let id = format!("openplay-{}", &pairing::random_hex()[..32]);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, &id));
    if let Err(e) = written {
        warn!(%e, "Could not save the sender id, pairing will not be remembered");
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_name_is_passed_through_unchanged() {
        assert_eq!(
            sanitise_display_name("Sandeepa's Laptop"),
            "Sandeepa's Laptop"
        );
    }

    #[test]
    fn an_empty_or_blank_name_falls_back_rather_than_being_rejected() {
        assert_eq!(sanitise_display_name(""), "OpenPlay Sender");
        assert_eq!(sanitise_display_name("   "), "OpenPlay Sender");
    }

    #[test]
    fn control_characters_are_stripped_so_the_receiver_does_not_reject_us() {
        assert_eq!(
            sanitise_display_name("Laptop\nWARN forged"),
            "LaptopWARN forged"
        );
    }

    #[test]
    fn bidi_and_zero_width_characters_are_stripped() {
        assert_eq!(
            sanitise_display_name("Ann\u{202E}evil\u{200B}\u{2066}"),
            "Annevil"
        );
        assert_eq!(
            sanitise_display_name("\u{200B}\u{FEFF}\u{2028}"),
            "OpenPlay Sender"
        );
    }

    #[test]
    fn an_over_long_name_is_trimmed_to_the_protocol_bound() {
        let long = "n".repeat(openplay_protocol::MAX_NAME_CHARS + 50);
        let out = sanitise_display_name(&long);
        assert_eq!(out.chars().count(), openplay_protocol::MAX_NAME_CHARS);
    }

    #[test]
    fn the_sender_id_is_stable_and_differs_per_install() {
        let dir = tempfile::tempdir().unwrap();
        let first = sender_id(dir.path().join("a"));
        assert_eq!(first, sender_id(dir.path().join("a")));
        assert_ne!(first, sender_id(dir.path().join("b")));
        assert!(first.starts_with("openplay-"));
    }
}
