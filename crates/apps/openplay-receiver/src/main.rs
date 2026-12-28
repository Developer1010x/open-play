//! The `openplay-receiver` binary: reads the command line and the config,
//! applies the system-wide config, starts GStreamer and opens the window (`app.rs`).
mod app;

use clap::Parser;
use tracing::info;

/// OpenPlay Receiver — Shows incoming screen casts.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Use this config file instead of the default one.
    #[arg(long)]
    config: Option<std::path::PathBuf>,

    /// Change the display name (shown in the receiver window).
    ///
    /// Senders see this name. It is published as the mDNS `dn` TXT key and shown in
    /// the approval prompt on this screen.
    #[arg(long)]
    name: Option<String>,

    /// Change the signaling port to which senders connect.
    ///
    /// It is also published over mDNS, so senders find this port and not the default.
    #[arg(long)]
    port: Option<u16>,

    /// Start in fullscreen, for a TV or meeting room screen.
    #[arg(long)]
    fullscreen: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    openplay_common::close_own_console();
    openplay_common::init_logging();

    info!("OpenPlay Receiver starting");

    let mut config = match &args.config {
        Some(path) => openplay_common::AppConfig::load_or_create_at(path)?,
        None => openplay_common::AppConfig::load_or_create()?,
    };

    if let Some(name) = &args.name {
        config.display_name = name.clone();
    }
    if let Some(port) = args.port {
        config.port = port;
    }

    // The system-wide file IT deploys goes last, so it wins over the user's
    // config and over the command line alike.
    let mut locked = Vec::new();
    if let Some(path) = openplay_common::AppConfig::system_receiver_config_path() {
        let (merged, keys) = config.with_system_overlay(&path)?;
        config = merged;
        if !keys.is_empty() {
            info!(path = %path.display(), keys = ?keys, "System config applied");
        }
        locked = keys;
    }

    // Validate again after CLI overrides. `--port 0` and `--name ""` are as invalid
    // as the same values in the file, and only this check catches them.
    config.validate()?;

    openplay_common::ensure_dirs()?;

    // Initialise GStreamer before building any pipeline. The receiver builds one as
    // soon as a sender's offer comes.
    openplay_pipeline::init().map_err(|e| anyhow::anyhow!("GStreamer init failed: {e}"))?;

    let config_path = args
        .config
        .unwrap_or_else(openplay_common::AppConfig::default_path);
    app::run(config, config_path, locked, args.fullscreen)
}
