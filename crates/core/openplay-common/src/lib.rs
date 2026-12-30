//! Common base for all OpenPlay crates.
//!
//! It has [`AppConfig`] (the `config.toml` model, with validation and creation on
//! first run), XDG style config and data paths, `tracing` setup, and constants
//! shared between crates like mDNS service types and the default signaling port.
//!
//! See `docs/configuration.md` for what each key means to the user.

mod config;
mod console;
mod error;
mod logging;
mod net;
mod paths;
mod ui_settings;

pub use config::{
    stun_uri, AppConfig, DEFAULT_SCREENS, MAX_BITRATE_KBPS, MAX_FRAMERATE, MAX_SCREENS,
    MIN_BITRATE_KBPS, MIN_FRAMERATE,
};
pub use console::close_own_console;
pub use error::OpenPlayError;
pub use logging::{init_logging, init_logging_to_stderr};
pub use net::is_tailscale_range;
pub use paths::{
    config_dir, data_dir, downloads_dir, ensure_dirs, launcher_icon_path, local_data_dir,
};
pub use ui_settings::{save_ui_settings, UiSettings};

/// Default signaling port for OpenPlay receivers.
pub const DEFAULT_PORT: u16 = 7290;

/// Default port, on 127.0.0.1 only, for Quick Send from helper programs on the
/// same computer (`openplay-local-send`).
pub const DEFAULT_LOCAL_SEND_PORT: u16 = 7295;

/// Protocol version for signaling messages.
pub const PROTOCOL_VERSION: u32 = 3;

/// mDNS service type.
pub const MDNS_SERVICE_TYPE: &str = "_openplay._tcp.local.";

/// AirPlay mDNS service type.
pub const AIRPLAY_MDNS_SERVICE_TYPE: &str = "_airplay._tcp.local.";

/// AirPlay NTP server port.
pub const AIRPLAY_NTP_PORT: u16 = 7010;

/// AirPlay default TCP port for HTTP + mirror stream.
pub const AIRPLAY_DEFAULT_PORT: u16 = 7000;
