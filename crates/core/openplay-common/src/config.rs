use serde::{Deserialize, Serialize};
use std::path::Path;
use tracing::{info, warn};

use crate::error::OpenPlayError;
use crate::paths::config_dir;
use crate::DEFAULT_PORT;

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
        }
    }
}

impl AppConfig {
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
        Ok(())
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

fn hostname() -> String {
    gethostname::gethostname()
        .into_string()
        .unwrap_or_else(|_| "OpenPlay Device".to_string())
}
