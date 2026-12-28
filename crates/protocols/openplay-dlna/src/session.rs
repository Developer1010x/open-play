//! One file playing on one renderer: the file server, the SOAP calls and the
//! polling that notices when playback ends.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use crate::description::{sanitize_name, Renderer};
use crate::http::socket_addr;
use crate::server::FileServer;
use crate::soap::{didl_lite, AvTransport, TransportState};
use crate::DlnaError;

const POLL_EVERY: Duration = Duration::from_secs(2);
/// Polls in a row that may fail before the TV is given up on.
const MAX_POLL_FAILURES: u32 = 3;
/// How long the TV may sit in STOPPED before it has ever played.
const START_GRACE: Duration = Duration::from_secs(30);

/// What the user can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Play,
    Pause,
    Stop,
}

/// Where a session is, for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Buffering,
    Playing,
    Paused,
    /// Over, normally: finished or stopped.
    Ended(String),
    /// Over, because something went wrong.
    Failed(String),
}

impl Phase {
    /// True once playback has ended or failed.
    pub fn is_over(&self) -> bool {
        matches!(self, Phase::Ended(_) | Phase::Failed(_))
    }
}

/// A file playing on a renderer. Dropping it stops playback and the file server.
pub struct MediaSession {
    cmd_tx: mpsc::UnboundedSender<Command>,
    phase_rx: watch::Receiver<Phase>,
}

impl MediaSession {
    /// Starts playing `file` on `renderer` from a task on `rt`. Returns at once;
    /// watch [`MediaSession::phase`] for progress.
    pub fn spawn(rt: &tokio::runtime::Handle, renderer: Renderer, file: PathBuf) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (phase_tx, phase_rx) = watch::channel(Phase::Starting);
        rt.spawn(async move {
            let end = match run(&renderer, file, cmd_rx, &phase_tx).await {
                Ok(phase) => phase,
                Err(e) => Phase::Failed(e.to_string()),
            };
            info!("media session on {} over: {end:?}", renderer.name);
            let _ = phase_tx.send(end);
        });
        Self { cmd_tx, phase_rx }
    }

    /// Sends a command to the session task; nothing happens if the task has ended.
    pub fn send(&self, cmd: Command) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// The phase the session is in at this moment.
    pub fn phase(&self) -> Phase {
        self.phase_rx.borrow().clone()
    }
}

/// The local address the OS would use to reach `target`. Connecting a UDP
/// socket sends nothing; it only picks a route.
fn local_ip_for(target: IpAddr) -> std::io::Result<IpAddr> {
    let any: IpAddr = match target {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0))?;
    socket.connect((target, 9))?;
    Ok(socket.local_addr()?.ip())
}

async fn run(
    renderer: &Renderer,
    file: PathBuf,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    phase_tx: &watch::Sender<Phase>,
) -> Result<Phase, DlnaError> {
    let tv = socket_addr(&renderer.location)?.ip();
    let local = local_ip_for(tv)?;
    // Only the TV may fetch the file.
    let server = FileServer::start(&file, local, Some(tv)).await?;
    let title = sanitize_name(
        file.file_stem()
            .map(|s| s.to_string_lossy())
            .as_deref()
            .unwrap_or("Media"),
    );
    let avt = AvTransport::new(renderer.av_transport.clone());

    // A TV still playing something else may refuse a new URI; Stop first and
    // ignore its answer.
    let _ = avt.stop().await;
    avt.set_uri(
        server.url(),
        &didl_lite(&title, server.url(), server.mime()),
    )
    .await?;
    avt.play().await?;

    let started = tokio::time::Instant::now();
    let mut has_played = false;
    let mut failures = 0;
    let mut tick = tokio::time::interval(POLL_EVERY);
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let result = match cmd {
                    // The UI dropped the session or asked to stop.
                    None | Some(Command::Stop) => {
                        let _ = avt.stop().await;
                        return Ok(Phase::Ended("Stopped".into()));
                    }
                    Some(Command::Play) => avt.play().await,
                    Some(Command::Pause) => avt.pause().await,
                };
                if let Err(e) = result {
                    warn!("media control failed: {e}");
                }
            }
            _ = tick.tick() => {
                let info = match avt.transport_info().await {
                    Ok(i) => { failures = 0; i }
                    Err(e) => {
                        failures += 1;
                        warn!("GetTransportInfo failed ({failures}): {e}");
                        if failures >= MAX_POLL_FAILURES {
                            return Ok(Phase::Failed("The TV stopped answering".into()));
                        }
                        continue;
                    }
                };
                let phase = match info.state {
                    TransportState::Playing => { has_played = true; Phase::Playing }
                    TransportState::PausedPlayback => { has_played = true; Phase::Paused }
                    TransportState::Transitioning => Phase::Buffering,
                    TransportState::Stopped | TransportState::NoMediaPresent => {
                        if has_played {
                            return Ok(Phase::Ended("Finished".into()));
                        }
                        if started.elapsed() > START_GRACE {
                            return Ok(Phase::Failed("The TV did not start playing the file".into()));
                        }
                        Phase::Starting
                    }
                    _ => continue,
                };
                let _ = phase_tx.send(phase);
            }
        }
    }
    // `server` drops here on every return path, which stops it.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_loopback_route_for_loopback() {
        assert_eq!(
            local_ip_for("127.0.0.1".parse().unwrap()).unwrap(),
            "127.0.0.1".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn only_ended_and_failed_are_over() {
        assert!(Phase::Ended("x".into()).is_over());
        assert!(Phase::Failed("x".into()).is_over());
        assert!(!Phase::Playing.is_over());
        assert!(!Phase::Starting.is_over());
    }
}
