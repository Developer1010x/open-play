//! `openplay-relay`: see the library for what it does.

#![forbid(unsafe_code)]

use clap::Parser;
use openplay_relay::{cli::Args, logging, RelayServer};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    logging::init(args.verbose, std::io::stderr);

    let tls = args.tls_config()?;
    let server = RelayServer::bind(args.listen, tls, args.relay_config()?).await?;
    server.run(stop_requested()).await;
    Ok(())
}

/// Ctrl-C, or SIGTERM, which is what systemd and containers send.
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        // Without a signal to wait for, run until killed instead of stopping now.
        std::future::pending::<()>().await;
    }
}
