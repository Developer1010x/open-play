//! What the relay writes to its log: counters, and nothing about who or what.
//!
//! No IP address is ever logged, at any level, and an ID only as its first two
//! characters with `--verbose`.

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

/// Only this crate may log. The WebSocket library prints whole frames at trace
/// level, IDs included, so `RUST_LOG` is not read: it could switch that on.
fn filter(verbose: bool) -> EnvFilter {
    let level = if verbose { "debug" } else { "info" };
    EnvFilter::new(format!("off,openplay_relay={level}"))
}

/// Starts logging for the whole process. Does nothing if it was started before.
pub fn init<W>(verbose: bool, writer: W)
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter(verbose))
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
}
