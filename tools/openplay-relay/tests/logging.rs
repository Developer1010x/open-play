//! What must never be in the log. One test, because logging is set up once for the
//! whole process.

mod common;

use common::{TestRelay, STEP};
use openplay_reach::ReachId;
use openplay_relay::logging;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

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

/// The most the relay can be made to log, during a pipe, a wrong ID and a refusal.
#[tokio::test]
async fn inner_bytes_ids_and_addresses_are_never_logged() {
    const MARKER: &str = "INNER-BYTES-MARKER";
    // It must not help to ask for everything.
    std::env::set_var("RUST_LOG", "trace");
    let log = Log::default();
    let writer = log.clone();
    logging::init(true, move || writer.clone());

    let relay = TestRelay::start(|c| {
        c.failures_per_ip = 1;
        c.stats_interval = Duration::from_millis(20);
    })
    .await;
    let parked = relay.client().park().await.expect("park");
    let used = parked.id().clone();
    let client = relay.client();
    let (receiver, sender) = tokio::join!(parked.paired(), client.connect(&used));
    let (mut receiver, mut sender) = (receiver.unwrap(), sender.unwrap());
    let mut got = vec![0; MARKER.len()];
    let crossing = async {
        sender.write_all(MARKER.as_bytes()).await.unwrap();
        sender.flush().await.unwrap();
        receiver.read_exact(&mut got).await.unwrap();
    };
    timeout(STEP, crossing).await.expect("the pipe is stuck");
    assert_eq!(got, MARKER.as_bytes(), "the marker went through the relay");
    let wrong = ReachId::random();
    assert!(client.connect(&wrong).await.is_err());
    assert!(client.connect(&wrong).await.is_err());
    drop((receiver, sender));
    let waiting = relay.client().park().await.expect("park");
    let waiting_id = waiting.id().clone();
    relay.stop().await;

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    // It does log: the events with a cut ID, and the counters.
    let cut = &used.to_text()[..2];
    assert!(log.contains(&format!("Paired id=ReachId({cut}…)")), "{log}");
    assert!(
        log.contains("Counters") && log.contains("wrong_ids=1"),
        "{log}"
    );

    let hex: String = MARKER.bytes().map(|b| format!("{b:02x}")).collect();
    let mut secrets = vec![MARKER.to_string(), hex, "127.0.0.1".to_string()];
    for id in [&used, &wrong, &waiting_id] {
        secrets.push(id.to_text());
        secrets.push(id.to_text().replace('-', ""));
        secrets.push(id.to_text()[..4].to_string());
    }
    for secret in secrets {
        assert!(!log.contains(&secret), "{secret} is in the log:\n{log}");
    }
}
