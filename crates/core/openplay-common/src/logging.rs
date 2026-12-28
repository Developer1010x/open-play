//! `tracing` setup: `init_logging` for the apps, and a stderr variant for the
//! command line.
use tracing::Subscriber;
use tracing_subscriber::filter::{filter_fn, LevelFilter};
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

/// Initializes the tracing subscriber.
///
/// Respects `RUST_LOG` env var. Defaults to `info` level.
/// Example: `RUST_LOG=openplay_pipeline=debug,openplay_signaling=trace`
pub fn init_logging() {
    subscriber(filter("info"), std::io::stdout).init();
}

/// Like [`init_logging`], but on stderr and with another default level. For a
/// command line, whose stdout is for its output.
pub fn init_logging_to_stderr(default_level: &str) {
    subscriber(filter(default_level), std::io::stderr).init();
}

fn filter(default_level: &str) -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level))
}

fn subscriber<W>(filter: EnvFilter, writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    tracing_subscriber::registry()
        .with(filter)
        // Whatever `RUST_LOG` says: below info the WebSocket library prints whole
        // messages, with the Reach ID and the pairing messages in them.
        .with(filter_fn(|event| {
            let library = event.target().split("::").next();
            !matches!(library, Some("tungstenite" | "tokio_tungstenite"))
                || *event.level() <= LevelFilter::INFO
        }))
        .with(
            fmt::layer()
                .with_writer(writer)
                .with_target(true)
                .with_thread_ids(false)
                .with_file(false)
                .with_line_number(false)
                .compact(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing::{info, trace};

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_websocket_library_cannot_print_messages_whatever_is_asked() {
        for asked in ["trace", "trace,tungstenite::protocol=trace"] {
            let log = Log::default();
            let writer = log.clone();
            let subscriber = subscriber(EnvFilter::new(asked), move || writer.clone());
            tracing::subscriber::with_default(subscriber, || {
                trace!(target: "tungstenite::protocol", "SECRET-1");
                trace!(target: "tokio_tungstenite::compat", "SECRET-2");
                info!(target: "tungstenite::protocol", "seen-1");
                trace!(target: "openplay_signaling", "seen-2");
            });
            let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
            assert!(!log.contains("SECRET"), "{asked}: {log}");
            assert!(log.contains("seen-1") && log.contains("seen-2"), "{log}");
        }
    }
}
