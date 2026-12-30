//! `AppConfig`: the `config.toml` model with its defaults and limits, loading
//! (with creation on first run), validation, the system overlay for a receiver,
//! and saving. Also `stun_uri`, the check of a typed STUN server.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

use crate::error::OpenPlayError;
use crate::paths::config_dir;
use crate::{DEFAULT_LOCAL_SEND_PORT, DEFAULT_PORT};

/// Lowest video bitrate (kbps) that produces a usable stream.
pub const MIN_BITRATE_KBPS: u32 = 100;

/// Upper limit for the configured video bitrate (kbps), as a sanity check.
///
/// 100 Mbps is much more than any screen cast needs, and almost always means a
/// typo (e.g. bytes taken as kbps).
pub const MAX_BITRATE_KBPS: u32 = 100_000;

/// Minimum framerate which still gives motion that most users would accept.
pub const MIN_FRAMERATE: u32 = 1;

/// Upper limit for the configured framerate, as a sanity check.
pub const MAX_FRAMERATE: u32 = 240;

/// Most senders a receiver can show together. More tiles than this are too small
/// to read, and too much decoding for a smart board.
pub const MAX_SCREENS: u32 = 5;

/// Default for [`AppConfig::max_screens`].
pub const DEFAULT_SCREENS: u32 = 4;

/// Shortest and longest accepted [`AppConfig::room_admin_pin`], in digits.
const ROOM_PIN_DIGITS: std::ops::RangeInclusive<usize> = 4..=12;

/// Application configuration, loaded from `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Human-readable display name for this device.
    pub display_name: String,

    /// Signaling port (receiver only).
    pub port: u16,

    /// Maximum video bitrate in kbps.
    pub max_bitrate_kbps: u32,

    /// Target framerate.
    pub framerate: u32,

    /// Force software encoding (disable HW encoder probing).
    pub force_sw_encode: bool,

    /// Enable AirPlay protocol support.
    pub airplay_enabled: bool,

    /// Enable Miracast protocol support.
    pub miracast_enabled: bool,

    /// How many senders may be on the receiver's screen together.
    pub max_screens: u32,

    /// Sender only: silence this computer's desktop notifications while a cast
    /// runs, so pop-ups do not show on the shared screen.
    pub do_not_disturb_while_casting: bool,

    /// Sender only: offer to send Quick Send files compressed. Used only when
    /// the receiver can unpack them.
    pub compress_files: bool,

    /// Room mode for a board or meeting-room screen (receiver only): fullscreen,
    /// not closable without [`AppConfig::room_admin_pin`]. Never accepts a sender
    /// by itself; the Allow prompt and the code are unchanged.
    pub room_mode: bool,

    /// Digits that unlock a receiver in room mode. Empty means not set, and then
    /// room mode refuses to start rather than lock everyone out.
    pub room_admin_pin: String,

    /// Reach (EXPERIMENTAL): the relay to fill in when Reach is turned on, such as
    /// `relay.example.org`. Empty by default. It never turns Reach on by itself.
    pub reach_relay: String,

    /// Reach only: STUN server to fill in, as `stun://host:port`. Empty by default.
    /// It learns this computer's public address. Never used for a cast on the LAN.
    pub reach_stun_server: String,

    /// PC app only: other programs on this computer may ask to Quick Send files
    /// (`openplay-local-send`). Off unless the person switched it on. Each send is
    /// still asked in the window.
    pub local_send_enabled: bool,

    /// The port for that, on 127.0.0.1 only.
    pub local_send_port: u16,

    /// No opening animation and no moving widgets.
    #[serde(deserialize_with = "lenient")]
    pub reduce_motion: bool,

    /// Colour of the app icon, by name. `openplay-ui` knows the names; an unknown
    /// one means the default there, so it is not checked here.
    #[serde(deserialize_with = "lenient")]
    pub icon_colour: String,

    /// Keyboard shortcuts that differ from the defaults: action name to keys.
    /// Checked by `openplay-ui`, where a bad entry falls back to its default.
    /// Last, as a TOML table must come after the plain keys.
    #[serde(deserialize_with = "lenient_table")]
    pub shortcuts: BTreeMap<String, String>,
}

/// Reads a setting which only changes the look. A value of the wrong type is
/// logged and left at its default, rather than stop the app from starting.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.clone().try_into().unwrap_or_else(|_| {
        warn!(%value, "Setting of the wrong type in the config, ignored");
        T::default()
    }))
}

/// [`lenient`] for `shortcuts`: one bad entry does not take the others with it.
fn lenient_table<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let table: toml::Table = lenient(deserializer)?;
    let mut shortcuts = BTreeMap::new();
    for (name, value) in table {
        match value {
            toml::Value::String(keys) => {
                shortcuts.insert(name, keys);
            }
            other => warn!(%name, value = %other, "Shortcut is not a text, ignored"),
        }
    }
    Ok(shortcuts)
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            display_name: hostname(),
            port: DEFAULT_PORT,
            max_bitrate_kbps: 6000,
            framerate: 30,
            force_sw_encode: false,
            airplay_enabled: true,
            miracast_enabled: true,
            max_screens: DEFAULT_SCREENS,
            do_not_disturb_while_casting: true,
            compress_files: false,
            room_mode: false,
            room_admin_pin: String::new(),
            reach_relay: String::new(),
            reach_stun_server: String::new(),
            local_send_enabled: false,
            local_send_port: DEFAULT_LOCAL_SEND_PORT,
            reduce_motion: false,
            icon_colour: "indigo".to_string(),
            shortcuts: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    /// `config.toml` in [`config_dir`], used when no other file is asked for.
    pub fn default_path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Loads config from `$XDG_CONFIG_HOME/openplay/config.toml`.
    /// Returns default config if the file doesn't exist.
    pub fn load() -> anyhow::Result<Self> {
        let path = config_dir().join("config.toml");
        Self::load_from(&path)
    }

    /// Loads config from a specific path.
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let contents = std::fs::read_to_string(path)?;
        let config: Self = toml::from_str(&contents)?;
        Ok(config)
    }

    /// Loads config from the default path and validates it.
    ///
    /// [`AppConfig::load`] passes out-of-range values to the pipeline silently, but
    /// this one rejects them. It returns an [`OpenPlayError::Config`] describing the
    /// first invalid field.
    pub fn load_validated() -> Result<Self, OpenPlayError> {
        let path = config_dir().join("config.toml");
        Self::load_validated_from(&path)
    }

    /// Loads config from a specific path and validates it.
    pub fn load_validated_from(path: &Path) -> Result<Self, OpenPlayError> {
        let config = Self::load_from(path).map_err(|e| OpenPlayError::Config(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// Loads config from the default path. If there is no file yet, it first writes
    /// the defaults.
    ///
    /// The binaries call this at startup. After the first run the user has a real
    /// `config.toml` to edit, and not just a path mentioned in the README which never
    /// gets created.
    pub fn load_or_create() -> Result<Self, OpenPlayError> {
        let path = config_dir().join("config.toml");
        Self::load_or_create_at(&path)
    }

    /// Loads config from the given path. If the file does not exist, it first writes
    /// the defaults.
    ///
    /// If writing fails we only log it and continue, as a read-only or unwritable
    /// config directory should not stop the app from starting with working defaults.
    /// But if an existing file fails to *parse* or *validate*, that is still an error,
    /// because the user asked for something specific and we cannot do it.
    pub fn load_or_create_at(path: &Path) -> Result<Self, OpenPlayError> {
        if !path.exists() {
            let config = Self::default();
            match config.save_to(path) {
                Ok(()) => info!(path = %path.display(), "Wrote default config"),
                Err(e) => warn!(
                    path = %path.display(),
                    error = %e,
                    "Could not write default config, continuing with in-memory defaults"
                ),
            }
            // Defaults are always valid, still validate them so that this path stays in line
            // with load_validated_from.
            config.validate()?;
            return Ok(config);
        }

        Self::load_validated_from(path)
    }

    /// Checks that every field has a value which the rest of the system can use.
    ///
    /// This catches typos in a hand-edited `config.toml` (empty display name, zero
    /// bitrate, very high framerate, …) which would otherwise show up as a confusing
    /// failure deep inside the GStreamer pipeline. Returns the first problem found as
    /// an [`OpenPlayError::Config`].
    pub fn validate(&self) -> Result<(), OpenPlayError> {
        if self.display_name.trim().is_empty() {
            return Err(OpenPlayError::Config(
                "display_name must not be empty".to_string(),
            ));
        }

        // For the OS port 0 means "any port", and then the receiver practically cannot
        // be discovered. So an explicit port is required.
        if self.port == 0 {
            return Err(OpenPlayError::Config(
                "port must be between 1 and 65535".to_string(),
            ));
        }

        // As above. A helper program must know which port to call.
        if self.local_send_port == 0 {
            return Err(OpenPlayError::Config(
                "local_send_port must be between 1 and 65535".to_string(),
            ));
        }

        if !(MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(&self.max_bitrate_kbps) {
            return Err(OpenPlayError::Config(format!(
                "max_bitrate_kbps must be between {MIN_BITRATE_KBPS} and {MAX_BITRATE_KBPS}, got {}",
                self.max_bitrate_kbps
            )));
        }

        if !(MIN_FRAMERATE..=MAX_FRAMERATE).contains(&self.framerate) {
            return Err(OpenPlayError::Config(format!(
                "framerate must be between {MIN_FRAMERATE} and {MAX_FRAMERATE}, got {}",
                self.framerate
            )));
        }

        if !(1..=MAX_SCREENS).contains(&self.max_screens) {
            return Err(OpenPlayError::Config(format!(
                "max_screens must be between 1 and {MAX_SCREENS}, got {}",
                self.max_screens
            )));
        }

        // Empty means "not set"; anything else must be a PIN the pad can type.
        let pin = &self.room_admin_pin;
        let pin_ok = pin.is_empty()
            || (ROOM_PIN_DIGITS.contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit()));
        if !pin_ok {
            return Err(OpenPlayError::Config(format!(
                "room_admin_pin must be {} to {} digits",
                ROOM_PIN_DIGITS.start(),
                ROOM_PIN_DIGITS.end()
            )));
        }

        if self.reach_relay.chars().any(char::is_whitespace) {
            return Err(OpenPlayError::Config(
                "reach_relay must be the name of a relay, such as relay.example.org".to_string(),
            ));
        }
        stun_uri(&self.reach_stun_server)
            .map_err(|e| OpenPlayError::Config(format!("reach_stun_server {e}")))?;
        Ok(())
    }

    /// Where IT puts the receiver's system-wide config, whose keys win over the
    /// user's. `None` on an OS that has no such place yet (only Linux has one).
    pub fn system_receiver_config_path() -> Option<PathBuf> {
        if cfg!(target_os = "linux") {
            Some(PathBuf::from("/etc/openplay/receiver.toml"))
        } else {
            None
        }
    }

    /// Lays the system-wide file at `path` over this config: every key it sets
    /// replaces the user's value, the rest stay. A missing file changes nothing.
    ///
    /// The file uses the same keys as `config.toml` and must pass the same
    /// [`AppConfig::validate`] on its own. Returns the merged config and the keys
    /// the file set, so the caller can say what was locked.
    pub fn with_system_overlay(self, path: &Path) -> Result<(Self, Vec<String>), OpenPlayError> {
        if !path.exists() {
            return Ok((self, Vec::new()));
        }
        let bad =
            |e: &dyn std::fmt::Display| OpenPlayError::Config(format!("{}: {e}", path.display()));
        let contents = std::fs::read_to_string(path).map_err(|e| bad(&e))?;
        let system: toml::Table = toml::from_str(&contents).map_err(|e| bad(&e))?;
        // Alone, with defaults for what it leaves out: the same rules as the
        // user's file, and an error that names the system file.
        let alone: Self = system.clone().try_into().map_err(|e| bad(&e))?;
        alone.validate().map_err(|e| bad(&e))?;

        let mut merged = toml::Table::try_from(&self).map_err(|e| bad(&e))?;
        let mut locked = Vec::new();
        for (key, value) in system {
            if merged.contains_key(&key) {
                merged.insert(key.clone(), value);
                locked.push(key);
            } else {
                warn!(path = %path.display(), key = %key, "Unknown key in system config, ignored");
            }
        }
        let mut merged: Self = merged.try_into().map_err(|e| bad(&e))?;
        // A board locked by IT must not unlock with a PIN the user chose. If the
        // system file turns room mode on without its own PIN, drop the user's:
        // the receiver then refuses room mode and says why, rather than locking
        // the screen behind a PIN anyone with the user's account can set.
        let system_sets = |key: &str| locked.iter().any(|k| k == key);
        if system_sets("room_mode") && merged.room_mode && !system_sets("room_admin_pin") {
            warn!(path = %path.display(), "System config turns on room_mode without room_admin_pin; the user's PIN is not used");
            merged.room_admin_pin.clear();
        }
        Ok((merged, locked))
    }

    /// Saves config to `$XDG_CONFIG_HOME/openplay/config.toml`.
    pub fn save(&self) -> anyhow::Result<()> {
        let path = config_dir().join("config.toml");
        self.save_to(&path)
    }

    /// Saves config to a specific path.
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let contents = toml::to_string_pretty(self)?;
        std::fs::write(path, contents)?;
        Ok(())
    }
}

/// Checks a STUN server typed by the user, and writes it the way `webrtcbin` wants
/// it: `stun://host:port`. Empty means none. The port is 3478 if not given.
///
/// `webrtcbin` only logs a server it cannot read and goes on without it, so a typing
/// mistake has to be caught here.
pub fn stun_uri(text: &str) -> Result<Option<String>, &'static str> {
    const DEFAULT_STUN_PORT: u16 = 3478;
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    // Browsers write `stun:host`, without the slashes.
    let server = ["stun://", "stun:"]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .unwrap_or(text);
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, port.parse().ok().filter(|port| *port != 0)),
        None => (server, Some(DEFAULT_STUN_PORT)),
    };
    let host_ok = host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    match port {
        Some(port) if host_ok => Ok(Some(format!("stun://{host}:{port}"))),
        _ => Err("must look like stun://host:port"),
    }
}

fn hostname() -> String {
    gethostname::gethostname()
        .into_string()
        .unwrap_or_else(|_| "OpenPlay Device".to_string())
}
