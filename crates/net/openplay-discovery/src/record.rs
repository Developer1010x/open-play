//! The TXT record of an OpenPlay receiver's mDNS service, and the cleaning of
//! names and fingerprints that come from the network.
/// TXT record fields for mDNS service advertisement.
#[derive(Debug, Clone)]
pub struct TxtRecord {
    /// Protocol version.
    pub version: u32,
    /// Human-readable display name.
    pub display_name: String,
    /// Supported capabilities (comma-separated: "audio,cursor").
    pub capabilities: String,
    /// Supported video codecs (comma-separated).
    pub video_codecs: String,
    /// Supported audio codecs (comma-separated).
    pub audio_codecs: String,
    /// Maximum resolution ("WIDTHxHEIGHT").
    pub resolution: String,
    /// Maximum framerate.
    pub max_fps: u32,
    /// Certificate fingerprint.
    pub fingerprint: String,
    /// Signaling port.
    pub port: u16,
}

/// Longest display name we keep (characters).
const MAX_NAME: usize = 64;
/// Longest value of any other text field we keep (characters).
const MAX_FIELD: usize = 128;

/// True for characters which can fake or hide text on screen: controls, bidi
/// overrides, zero-width and other format characters, line separators.
fn is_hostile(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Strips hostile characters, trims, and caps the length. The names come
/// from the network and end up on the sender's screen, so they are untrusted.
pub(crate) fn clean_text(raw: &str, max: usize) -> String {
    let kept: String = raw.chars().filter(|c| !is_hostile(*c)).collect();
    kept.trim().chars().take(max).collect()
}

/// Display name for a discovered device: the advertised name, or the
/// instance name when nothing printable is left.
pub(crate) fn clean_display_name(raw: &str, instance: &str) -> String {
    let name = clean_text(raw, MAX_NAME);
    if name.is_empty() {
        clean_text(instance, MAX_NAME)
    } else {
        name
    }
}

/// First label of an mDNS full name ("Board._openplay._tcp.local." -> "Board").
pub(crate) fn instance_name(fullname: &str) -> &str {
    fullname.split('.').next().unwrap_or(fullname)
}

/// A SHA-256 fingerprint: exactly 64 hex digits, colons allowed between bytes.
pub(crate) fn is_valid_fingerprint(fp: &str) -> bool {
    let digits = fp.chars().filter(|c| *c != ':').count();
    digits == 64 && fp.len() <= 95 && fp.chars().all(|c| c == ':' || c.is_ascii_hexdigit())
}

impl TxtRecord {
    /// Converts to key=value pairs for mDNS TXT record.
    pub fn to_properties(&self) -> Vec<(String, String)> {
        vec![
            ("v".to_string(), self.version.to_string()),
            ("dn".to_string(), self.display_name.clone()),
            ("cap".to_string(), self.capabilities.clone()),
            ("vc".to_string(), self.video_codecs.clone()),
            ("ac".to_string(), self.audio_codecs.clone()),
            ("res".to_string(), self.resolution.clone()),
            ("fps".to_string(), self.max_fps.to_string()),
            ("fp".to_string(), self.fingerprint.clone()),
            ("port".to_string(), self.port.to_string()),
        ]
    }

    /// Parses TXT record from key=value pairs.
    pub fn from_properties(props: &[(String, String)]) -> Option<Self> {
        let get = |key: &str| -> Option<String> {
            props.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };

        Some(Self {
            version: get("v")?.parse().ok()?,
            display_name: clean_text(&get("dn")?, MAX_NAME),
            capabilities: clean_text(&get("cap").unwrap_or_default(), MAX_FIELD),
            video_codecs: clean_text(&get("vc").unwrap_or_else(|| "h264".to_string()), MAX_FIELD),
            audio_codecs: clean_text(&get("ac").unwrap_or_else(|| "opus".to_string()), MAX_FIELD),
            resolution: parse_resolution(get("res").as_deref()),
            max_fps: get("fps").and_then(|f| f.parse().ok()).unwrap_or(30),
            fingerprint: clean_text(&get("fp").unwrap_or_default(), MAX_FIELD),
            port: get("port")
                .and_then(|p| p.parse().ok())
                .unwrap_or(super::DEFAULT_PORT),
        })
    }
}

/// "WIDTHxHEIGHT" with sane numbers, else the default.
fn parse_resolution(raw: Option<&str>) -> String {
    raw.and_then(|r| {
        let (w, h) = r.split_once('x')?;
        let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
        ((1..=16384).contains(&w) && (1..=16384).contains(&h)).then(|| format!("{w}x{h}"))
    })
    .unwrap_or_else(|| "1920x1080".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP64: &str = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";

    #[test]
    fn hostile_characters_are_stripped_from_names() {
        let nasty = "\u{202E}Ev\u{200B}il\u{2066}\u{FEFF}\n\u{2028}\u{0007} TV ";
        assert_eq!(clean_display_name(nasty, "inst"), "Evil TV");
    }

    #[test]
    fn names_are_capped_and_empty_falls_back_to_instance() {
        assert_eq!(
            clean_display_name(&"a".repeat(500), "i").chars().count(),
            64
        );
        assert_eq!(clean_display_name(" \u{200B}\u{202E} ", "Board"), "Board");
    }

    #[test]
    fn fingerprints_must_be_64_hex_digits() {
        assert!(is_valid_fingerprint(FP64));
        assert!(is_valid_fingerprint(&FP64.replace(':', "")));
        assert!(!is_valid_fingerprint(""));
        assert!(!is_valid_fingerprint("A3:B2:C1"));
        assert!(!is_valid_fingerprint(&FP64.replace("AA", "ZZ")));
        assert!(!is_valid_fingerprint(&format!("{FP64}00")));
        assert!(!is_valid_fingerprint(&"::".repeat(100)));
    }

    #[test]
    fn hostile_record_fields_are_cleaned_or_defaulted() {
        let props = vec![
            ("v".to_string(), "1".to_string()),
            ("dn".to_string(), "\u{202E}x".repeat(100)),
            ("res".to_string(), "99999999x1".to_string()),
            ("vc".to_string(), "h264".repeat(1000)),
            ("fp".to_string(), "f".repeat(5000)),
        ];
        let r = TxtRecord::from_properties(&props).unwrap();
        assert_eq!(r.display_name.chars().count(), 64);
        assert!(!r.display_name.contains('\u{202E}'));
        assert_eq!(r.resolution, "1920x1080");
        assert_eq!(r.video_codecs.chars().count(), 128);
        assert_eq!(r.fingerprint.chars().count(), 128);
    }

    #[test]
    fn test_txt_record_roundtrip() {
        let record = TxtRecord {
            version: 1,
            display_name: "Living Room TV".to_string(),
            capabilities: "audio,cursor".to_string(),
            video_codecs: "h264".to_string(),
            audio_codecs: "opus".to_string(),
            resolution: "3840x2160".to_string(),
            max_fps: 60,
            fingerprint: "A3:B2:C1".to_string(),
            port: 7290,
        };

        let props = record.to_properties();
        let parsed = TxtRecord::from_properties(&props).unwrap();

        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.display_name, "Living Room TV");
        assert_eq!(parsed.capabilities, "audio,cursor");
        assert_eq!(parsed.resolution, "3840x2160");
        assert_eq!(parsed.max_fps, 60);
        assert_eq!(parsed.fingerprint, "A3:B2:C1");
        assert_eq!(parsed.port, 7290);
    }
}
