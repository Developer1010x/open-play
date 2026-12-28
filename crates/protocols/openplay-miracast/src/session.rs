//! One Miracast session as a background task: reaches the sink (directly, or on Linux
//! through a Wi-Fi Direct group), negotiates over RTSP and reports `SessionEvent`s.
use std::net::SocketAddr;
// These are needed only by the Wi-Fi Direct path. It listens for the sink,
// logs warnings, and gives the P2P group to a Drop guard.
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(target_os = "linux")]
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
#[cfg(target_os = "linux")]
use tracing::warn;
use tracing::{error, info};

use crate::rtsp_server;
use crate::wfd_params::WfdVideoFormats;
#[cfg(target_os = "linux")]
use crate::wifi_direct::{self, WifiDirectEvent, WifiDirectManager};
use crate::MiracastError;

/// Time we wait for the sink to accept the RTSP connection.
const SINK_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Events sent by a Miracast session.
#[derive(Debug)]
pub enum SessionEvent {
    /// Negotiation is done, we can start streaming.
    Ready {
        width: u32,
        height: u32,
        fps: u32,
        rtp_port: u16,
        sink_addr: SocketAddr,
    },
    /// Session ended.
    Ended(Option<MiracastError>),
}

/// Runs one Miracast (WFD) casting session.
///
/// In MICE (Miracast over Infrastructure) the user gives the sink IP. We connect
/// over TCP, do the RTSP negotiation (M1-M7) and then stream MPEG2-TS over
/// RTP/UDP.
pub struct MiracastSession {
    event_rx: mpsc::Receiver<SessionEvent>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl MiracastSession {
    /// Starts a Miracast session by connecting to the sink over MICE
    /// (infrastructure network).
    ///
    /// # Arguments
    /// * `sink_addr` - RTSP address of the sink (IP:7236)
    pub async fn start(sink_addr: SocketAddr) -> Result<Self, MiracastError> {
        let (evt_tx, evt_rx) = mpsc::channel(16);
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();

        tokio::spawn(async move {
            tokio::select! {
                result = run_session(sink_addr, evt_tx.clone()) => {
                    if let Err(e) = result {
                        error!(%e, "Miracast session error");
                        let _ = evt_tx.send(SessionEvent::Ended(Some(e))).await;
                    }
                }
                _ = &mut shutdown_rx => {
                    info!("Miracast session shutdown requested");
                    let _ = evt_tx.send(SessionEvent::Ended(None)).await;
                }
            }
        });

        Ok(Self {
            event_rx: evt_rx,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Gives the receiver for session lifecycle events.
    pub fn events(&mut self) -> &mut mpsc::Receiver<SessionEvent> {
        &mut self.event_rx
    }

    /// Stops the session and ends the cast.
    ///
    /// The session task keeps the RTSP control connection open as long as the cast is
    /// running, so it will not end by itself. The sender ends it by calling this, or
    /// by dropping the session (which calls this). In both cases the task sends
    /// [`SessionEvent::Ended`] and releases the socket. That is how the sink knows
    /// the session is over.
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }

    /// Starts a Miracast session over a Wi-Fi Direct P2P connection.
    ///
    /// It discovers the peer, forms a P2P group, finds the peer IP and then does the
    /// RTSP negotiation.
    ///
    /// # Arguments
    /// * `peer_address` - Wi-Fi Direct device address (MAC) of the sink
    /// * `rtsp_port` - RTSP port (default 7236)
    ///
    /// Linux only, because peer discovery and P2P group formation are done through
    /// wpa_supplicant over D-Bus. See [`crate::wifi_direct`].
    #[cfg(target_os = "linux")]
    pub async fn start_wifi_direct(
        peer_address: &str,
        rtsp_port: u16,
    ) -> Result<Self, MiracastError> {
        let (evt_tx, evt_rx) = mpsc::channel(16);
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();

        let peer_addr = peer_address.to_string();

        tokio::spawn(async move {
            tokio::select! {
                result = run_wifi_direct_session(&peer_addr, rtsp_port, evt_tx.clone()) => {
                    if let Err(e) = result {
                        error!(%e, "Miracast Wi-Fi Direct session error");
                        let _ = evt_tx.send(SessionEvent::Ended(Some(e))).await;
                    }
                }
                _ = &mut shutdown_rx => {
                    info!("Miracast Wi-Fi Direct session shutdown requested");
                    let _ = evt_tx.send(SessionEvent::Ended(None)).await;
                }
            }
        });

        Ok(Self {
            event_rx: evt_rx,
            shutdown_tx: Some(shutdown_tx),
        })
    }
}

impl Drop for MiracastSession {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_session(
    sink_addr: SocketAddr,
    evt_tx: mpsc::Sender<SessionEvent>,
) -> Result<(), MiracastError> {
    info!(%sink_addr, "Connecting to Miracast sink");

    // If the address is wrong and the network drops packets instead of refusing,
    // the kernel keeps retrying for minutes and the UI shows "Connecting" all that
    // time. Ten seconds is already plenty to reach a device on the same LAN.
    let stream = tokio::time::timeout(SINK_CONNECT_TIMEOUT, TcpStream::connect(sink_addr))
        .await
        .map_err(|_| {
            MiracastError::Connection(format!(
                "No answer from {sink_addr} within {SINK_CONNECT_TIMEOUT:?}"
            ))
        })?
        .map_err(|e| MiracastError::Connection(format!("Failed to connect to {sink_addr}: {e}")))?;

    let source_formats = WfdVideoFormats::default();

    let mut conn = rtsp_server::RtspConnection::new(stream);
    let result = rtsp_server::negotiate(&mut conn, sink_addr, &source_formats).await?;

    info!(
        width = result.width,
        height = result.height,
        fps = result.fps,
        rtp_port = result.rtp_port,
        "Miracast negotiation complete"
    );

    let _ = evt_tx
        .send(SessionEvent::Ready {
            width: result.width,
            height: result.height,
            fps: result.fps,
            rtp_port: result.rtp_port,
            sink_addr: result.sink_addr,
        })
        .await;

    // On this Ready the caller starts its GStreamer pipeline (mpegtsmux →
    // rtpmp2tpay → udpsink) and streams over UDP. UDP does not tell the sink whether
    // we are still alive. The session lives on this RTSP connection, so the cast
    // lasts only as long as the call below. It pings the sink, replies to whatever
    // the sink asks, and returns only when the sink ends the session or the
    // connection breaks.
    //
    // If we do anything else here, the cast ends within milliseconds. Sending Ended
    // will do that, and so will just returning. Returning drops `conn` (the sink
    // gets a FIN on a session for which we promised timeout=30) and drops `evt_tx`.
    // A closed channel reads as `None` in the select of run_miracast_pipeline, which
    // breaks the loop the same way as Ended.
    rtsp_server::serve_control_channel(&mut conn).await?;

    info!("Miracast session ended by the sink");
    let _ = evt_tx.send(SessionEvent::Ended(None)).await;

    Ok(())
}

/// Runs a Miracast session over Wi-Fi Direct P2P.
///
/// We use wpa_supplicant D-Bus directly (not NetworkManager) with GO intent=0,
/// that is, we prefer the client role, like miraclecast. After the P2P group is
/// formed we listen on the RTSP port (7236 by default) for the sink to connect,
/// because as per WFD spec the source is the RTSP server.
#[cfg(target_os = "linux")]
async fn run_wifi_direct_session(
    peer_address: &str,
    rtsp_port: u16,
    evt_tx: mpsc::Sender<SessionEvent>,
) -> Result<(), MiracastError> {
    info!(peer = %peer_address, "Starting Wi-Fi Direct Miracast session");

    // Step 1: Start WifiDirectManager with P2P Find running (Connect needs it)
    let (manager, mut wfd_events) = WifiDirectManager::start_for_connect()
        .await
        .map_err(|e| MiracastError::Connection(format!("Failed to start P2P manager: {e}")))?;
    // Shared, so that P2PGroupGuard can use it from its Drop even after this
    // function's stack is gone.
    let manager = Arc::new(manager);

    // Step 2: Wait some time for the peer to be discovered
    info!("Waiting for peer discovery...");
    let discovery_timeout = Duration::from_secs(15);
    let discovery_start = tokio::time::Instant::now();
    let mut peer_found = false;

    while discovery_start.elapsed() < discovery_timeout {
        tokio::select! {
            Some(event) = wfd_events.recv() => {
                match event {
                    WifiDirectEvent::PeerFound(peer) => {
                        if peer.device_address.eq_ignore_ascii_case(peer_address) {
                            info!(name = %peer.name, wfd = peer.wfd_supported, "Target peer discovered");
                            peer_found = true;
                            break;
                        }
                    }
                    WifiDirectEvent::Error(e) => {
                        warn!(error = %e, "P2P discovery error");
                    }
                    _ => {}
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }

    if !peer_found {
        info!("Peer not seen in discovery, attempting connect anyway (may already be cached)");
    }

    // Step 3: Start P2P Connect with GO intent=0 (prefer client role)
    info!(peer = %peer_address, "Initiating P2P Connect (go_intent=0, pbc)");
    manager
        .connect(peer_address)
        .await
        .map_err(|e| MiracastError::Connection(format!("P2P Connect failed: {e}")))?;

    // Step 4: Wait for the P2P group to form
    info!("Waiting for P2P group formation...");
    let group_timeout = Duration::from_secs(60);
    let group_start = tokio::time::Instant::now();
    let mut group_info = None;

    while group_start.elapsed() < group_timeout {
        match tokio::time::timeout(Duration::from_secs(5), wfd_events.recv()).await {
            Ok(Some(event)) => match event {
                WifiDirectEvent::GroupFormed(info) => {
                    info!(
                        iface = %info.interface_name,
                        peer_ip = %info.peer_ip,
                        "P2P group formed!"
                    );
                    group_info = Some(info);
                    break;
                }
                WifiDirectEvent::Error(e) => {
                    error!(error = %e, "P2P group formation error");
                    manager.disconnect().await.ok();
                    return Err(MiracastError::Connection(format!(
                        "P2P group formation failed: {e}"
                    )));
                }
                WifiDirectEvent::GroupRemoved => {
                    error!("P2P group removed unexpectedly");
                    return Err(MiracastError::Connection(
                        "P2P group removed before session started".to_string(),
                    ));
                }
                other => {
                    info!(event = ?other, "P2P event during group formation");
                }
            },
            Ok(None) => {
                error!("P2P event channel closed");
                return Err(MiracastError::Connection(
                    "P2P event channel closed".to_string(),
                ));
            }
            Err(_) => {
                // Only this recv timed out, keep waiting
                info!(
                    elapsed_s = group_start.elapsed().as_secs(),
                    "Still waiting for P2P group..."
                );
            }
        }
    }

    let group = group_info.ok_or_else(|| {
        MiracastError::Connection("Timeout (60s) waiting for P2P group formation".to_string())
    })?;

    // A group exists now, so it has to be cleaned up however we exit.
    let _group_guard = P2PGroupGuard {
        manager: manager.clone(),
    };

    // Step 5: Find the peer IP address
    // If the GroupStarted signal did not give the IP, get it from ARP/DHCP
    let peer_ip = if group.peer_ip.is_unspecified() {
        info!(iface = %group.interface_name, "Resolving peer IP via ARP...");
        // First give DHCP time to assign addresses
        tokio::time::sleep(Duration::from_secs(3)).await;

        wifi_direct::resolve_peer_ip(&group.interface_name, Duration::from_secs(30))
            .await
            .map_err(|e| MiracastError::Connection(format!("Failed to resolve peer IP: {e}")))?
    } else {
        group.peer_ip
    };

    info!(peer_ip = %peer_ip, "Peer IP resolved");

    // Step 6: Start the RTSP server and wait for the sink
    // As per WFD spec the SOURCE is the RTSP server, and the SINK connects to us
    // (port 7236 by default)
    let bind_addr = format!("0.0.0.0:{rtsp_port}");
    info!(bind = %bind_addr, "Starting RTSP server, waiting for sink...");

    let listener = TcpListener::bind(&bind_addr).await.map_err(|e| {
        MiracastError::Connection(format!("RTSP listen on {bind_addr} failed: {e}"))
    })?;

    // Wait for the sink to connect. If it does not, we connect to the sink.
    let (stream, sink_tcp_addr) = tokio::select! {
        result = async {
            tokio::time::timeout(Duration::from_secs(30), listener.accept()).await
        } => {
            match result {
                Ok(Ok((stream, addr))) => {
                    info!(sink = %addr, "Sink connected to our RTSP server");
                    Ok((stream, addr))
                }
                Ok(Err(e)) => Err(MiracastError::Connection(format!("Accept failed: {e}"))),
                Err(_) => {
                    // Timed out, try connecting to the sink as a fallback
                    info!(peer_ip = %peer_ip, "No incoming connection after 30s, connecting to sink");
                    let sink_addr = SocketAddr::new(peer_ip, rtsp_port);
                    let stream = tokio::time::timeout(SINK_CONNECT_TIMEOUT, TcpStream::connect(sink_addr))
                        .await
                        .map_err(|_| MiracastError::Connection(format!(
                            "The screen did not answer in {} seconds",
                            SINK_CONNECT_TIMEOUT.as_secs()
                        )))?
                        .map_err(|e| MiracastError::Connection(
                            format!("Both listen and connect failed. Connect error: {e}")
                        ))?;
                    info!(sink = %sink_addr, "Connected to sink (fallback)");
                    Ok((stream, sink_addr))
                }
            }
        }
    }?;

    let sink_addr = SocketAddr::new(sink_tcp_addr.ip(), rtsp_port);

    // Step 7: RTSP negotiation (M1-M7)
    info!("Starting WFD RTSP negotiation (M1-M7)");
    let source_formats = WfdVideoFormats::default();
    let mut conn = rtsp_server::RtspConnection::new(stream);
    let result = rtsp_server::negotiate(&mut conn, sink_addr, &source_formats).await?;

    info!(
        width = result.width,
        height = result.height,
        fps = result.fps,
        rtp_port = result.rtp_port,
        "Miracast (Wi-Fi Direct) negotiation complete"
    );

    let _ = evt_tx
        .send(SessionEvent::Ready {
            width: result.width,
            height: result.height,
            fps: result.fps,
            rtp_port: result.rtp_port,
            sink_addr: result.sink_addr,
        })
        .await;

    // Step 8: keep the control connection open as long as the cast runs. See
    // run_session. Returning from here, by any path, ends the cast.
    rtsp_server::serve_control_channel(&mut conn).await?;

    info!("Miracast (Wi-Fi Direct) session ended by the sink");
    let _ = evt_tx.send(SessionEvent::Ended(None)).await;

    // P2PGroupGuard::drop removes the P2P group. It runs on every exit from this
    // point, including the cancellation caused by stop().
    Ok(())
}

/// Removes the P2P group when the Wi-Fi Direct session ends, in whatever way.
///
/// Usually it ends by cancellation. `stop()` triggers the shutdown branch of the
/// select in [`MiracastSession::start_wifi_direct`], and that drops the session
/// future wherever it is waiting. Normally that is in the control channel, before
/// any cleanup line written after it. If the group is left up, the sink stays
/// attached to a source which is no longer sending, and the next cast has to
/// fight with it.
#[cfg(target_os = "linux")]
struct P2PGroupGuard {
    manager: Arc<WifiDirectManager>,
}

#[cfg(target_os = "linux")]
impl Drop for P2PGroupGuard {
    fn drop(&mut self) {
        // Drop cannot await, and teardown is a D-Bus round trip, so we hand it to the
        // runtime. If no runtime is left, the group stays up until somebody tells
        // wpa_supplicant to remove it. Log that, do not panic inside a destructor.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            warn!("No async runtime left to tear the P2P group down on");
            return;
        };
        let manager = self.manager.clone();
        handle.spawn(async move {
            if let Err(e) = manager.disconnect().await {
                warn!(%e, "P2P group teardown failed");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtsp_server::test_sink::{run_negotiation, FakePeer};
    use std::time::Duration as StdDuration;
    use tokio::net::TcpListener;

    /// Binds a loopback listener and acts as the sink for M1–M7 on the first
    /// connection.
    ///
    /// The handle returns the sink connection *still open* after PLAY is answered,
    /// because the whole cast runs in that state.
    async fn fake_sink() -> (SocketAddr, tokio::task::JoinHandle<FakePeer<TcpStream>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut peer = FakePeer::new(stream);
            run_negotiation(&mut peer, "19000-19001").await;
            peer
        });
        (addr, task)
    }

    async fn expect_ready(session: &mut MiracastSession) -> u16 {
        match tokio::time::timeout(StdDuration::from_secs(5), session.events().recv()).await {
            Ok(Some(SessionEvent::Ready { rtp_port, .. })) => rtp_port,
            other => panic!("expected Ready, got {other:?}"),
        }
    }

    async fn next_event(session: &mut MiracastSession) -> Option<SessionEvent> {
        tokio::time::timeout(StdDuration::from_secs(5), session.events().recv())
            .await
            .expect("session should have reported an event")
    }

    #[tokio::test]
    async fn session_stays_alive_after_ready() {
        let (addr, sink) = fake_sink().await;
        let mut session = MiracastSession::start(addr).await.unwrap();

        assert_eq!(expect_ready(&mut session).await, 19000);
        let _peer = sink.await.unwrap();

        // This guards against a regression which breaks the whole cast. If Ended is
        // queued right after Ready, or the session task returns and drops evt_tx,
        // run_miracast_pipeline stops in its first loop iteration, milliseconds after
        // the pipeline starts.
        let next =
            tokio::time::timeout(StdDuration::from_millis(300), session.events().recv()).await;
        assert!(
            next.is_err(),
            "the session ended itself right after Ready: {next:?}"
        );
    }

    #[tokio::test]
    async fn stop_ends_the_session_and_closes_the_control_connection() {
        let (addr, sink) = fake_sink().await;
        let mut session = MiracastSession::start(addr).await.unwrap();
        expect_ready(&mut session).await;
        let mut peer = sink.await.unwrap();

        session.stop();

        assert!(
            matches!(
                next_event(&mut session).await,
                Some(SessionEvent::Ended(None))
            ),
            "stop() should end the session cleanly"
        );
        tokio::time::timeout(StdDuration::from_secs(5), peer.wait_for_close())
            .await
            .expect("the source should let go of the control connection on stop");
    }

    #[tokio::test]
    async fn a_sink_teardown_ends_the_session() {
        let (addr, sink) = fake_sink().await;
        let mut session = MiracastSession::start(addr).await.unwrap();
        expect_ready(&mut session).await;
        let mut peer = sink.await.unwrap();

        peer.send("TEARDOWN rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 9\r\nSession: 1\r\n\r\n")
            .await;
        assert!(peer.recv().await.starts_with("RTSP/1.0 200"));

        assert!(matches!(
            next_event(&mut session).await,
            Some(SessionEvent::Ended(None))
        ));
    }

    #[tokio::test]
    async fn a_sink_that_vanishes_ends_the_session_with_an_error() {
        let (addr, sink) = fake_sink().await;
        let mut session = MiracastSession::start(addr).await.unwrap();
        expect_ready(&mut session).await;
        drop(sink.await.unwrap());

        match next_event(&mut session).await {
            Some(SessionEvent::Ended(Some(e))) => {
                assert!(e.to_string().contains("Connection closed"), "{e}");
            }
            other => panic!("expected Ended(Some(_)), got {other:?}"),
        }
    }
}
