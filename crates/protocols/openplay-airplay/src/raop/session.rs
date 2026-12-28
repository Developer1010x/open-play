//! One RAOP audio session: handshake, streaming, teardown.
//!
//! Request order and headers follow [nto] 5.1 and [owntone]
//! (`raop_send_req_options` → `_announce` → `_setup` → `_record` →
//! SET_PARAMETER volume; FLUSH and TEARDOWN on stop):
//!
//! 1. `OPTIONS *`
//! 2. `ANNOUNCE <url>` with the SDP ([`super::sdp`]); `Apple-Challenge` only
//!    when encrypting, as [owntone] does
//! 3. `SETUP <url>` with `Transport: RTP/AVP/UDP;unicast;interleaved=0-1;
//!    mode=record;control_port=N;timing_port=M` ([owntone]
//!    `raop_send_req_setup`, [nto]'s example). Our UDP sockets are bound
//!    before SETUP: [libraop] notes Apple TV wants the timing port open by then.
//! 4. `RECORD <url>` with `Range: npt=0-` and `RTP-Info: seq=S;rtptime=T`
//! 5. `SET_PARAMETER` volume, if asked
//! 6. audio packets to `server_port`, a sync packet to `control_port` first
//!    and then every 44100 frames ([owntone] `sync_each_nsamples` defaults to
//!    the sample rate; [nto]: "sent once per second"), replies to timing
//!    requests, and `OPTIONS *` every 25 s to keep the connection alive
//!    ([owntone] `RAOP_KEEP_ALIVE_INTERVAL`; [libraop] `raopcl_keepalive`
//!    sends OPTIONS)
//! 7. on stop: `FLUSH` with `RTP-Info`, then `TEARDOWN`
//!
//! The URL is `rtsp://<our address>/<session id>` ([owntone]); OPTIONS uses
//! `*`.
//!
//! [nto]: super
//! [owntone]: super
//! [libraop]: super

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use rand::RngCore;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use super::alac::encode_uncompressed;
use super::crypto::{AudioKey, RsaPublicKey};
use super::rtp::{self, NtpTime};
use super::rtsp::{parse_transport, RtspClient};
use super::sdp::{announce_sdp, base64_no_pad, SdpKey};
use super::volume::set_parameter_body;
use super::{FRAMES_PER_PACKET, MIN_LATENCY_FRAMES, PCM_BYTES_PER_PACKET, SAMPLE_RATE};
use crate::session::SessionEvent;
use crate::AirPlayError;

/// How long to wait for the TCP connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait for any one RTSP reply.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// [owntone] `RAOP_KEEP_ALIVE_INTERVAL`, seconds.
///
/// [owntone]: super
const KEEP_ALIVE: Duration = Duration::from_secs(25);

/// How to protect the audio.
#[derive(Debug, Clone)]
pub enum RaopEncryption {
    /// Plain ALAC. Preferred whenever the receiver allows it.
    Clear,
    /// AES-128-CBC, the key wrapped with this RSA public key. For a real
    /// receiver it is [`RsaPublicKey::apple_raop`].
    Rsa(RsaPublicKey),
}

/// What a session needs to start.
#[derive(Debug, Clone)]
pub struct RaopConfig {
    /// The receiver's RAOP (RTSP) address: the `_raop._tcp` port, which on
    /// newer devices is the same as the AirPlay port.
    pub receiver: SocketAddr,
    pub encryption: RaopEncryption,
    /// Volume to set after RECORD, 0-100. `None` leaves the receiver's own.
    pub initial_volume_percent: Option<f32>,
}

enum Command {
    Pcm(Vec<u8>),
    Volume(f32),
    Stop,
}

/// A running audio session. Feed it PCM; it sends `SessionEvent::Ready` once
/// the receiver accepted RECORD and `SessionEvent::Ended` when it is over.
pub struct RaopSession {
    cmd_tx: mpsc::Sender<Command>,
    event_rx: mpsc::Receiver<SessionEvent>,
}

impl RaopSession {
    /// Starts the handshake in the background.
    pub fn start(config: RaopConfig) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(128);
        let (evt_tx, event_rx) = mpsc::channel(4);
        tokio::spawn(async move {
            let result = run(config, cmd_rx, &evt_tx).await;
            if let Err(e) = &result {
                warn!(%e, "AirPlay audio session ended with an error");
            }
            let _ = evt_tx.send(SessionEvent::Ended(result.err())).await;
        });
        Self { cmd_tx, event_rx }
    }

    /// Queues interleaved S16LE stereo PCM at 44100 Hz, any length. It is cut
    /// into packets of 352 frames; a remainder waits for the next call.
    pub async fn send_pcm(&self, pcm: Vec<u8>) -> Result<(), AirPlayError> {
        self.cmd_tx
            .send(Command::Pcm(pcm))
            .await
            .map_err(|_| AirPlayError::SessionClosed)
    }

    /// Sets the receiver's volume, 0-100 (0 is muted).
    pub async fn set_volume(&self, percent: f32) -> Result<(), AirPlayError> {
        self.cmd_tx
            .send(Command::Volume(percent))
            .await
            .map_err(|_| AirPlayError::SessionClosed)
    }

    /// Sends FLUSH and TEARDOWN, then ends the session.
    pub async fn stop(&self) -> Result<(), AirPlayError> {
        self.cmd_tx
            .send(Command::Stop)
            .await
            .map_err(|_| AirPlayError::SessionClosed)
    }

    /// Session lifecycle events.
    pub fn events(&mut self) -> &mut mpsc::Receiver<SessionEvent> {
        &mut self.event_rx
    }
}

/// Turns a refused request into words a person can act on.
fn explain(e: AirPlayError) -> AirPlayError {
    let AirPlayError::HttpStatus {
        request,
        code,
        status_line,
    } = &e
    else {
        return e;
    };
    let why = match code {
        401 => "it asks for a password, which OpenPlay cannot send for audio yet",
        403 | 470 => {
            "it wants pairing or Apple authentication (FairPlay or MFi), \
             which OpenPlay does not do for audio"
        }
        453 => "it is busy: another sender is playing to it",
        _ => "",
    };
    if why.is_empty() {
        return e;
    }
    AirPlayError::Raop(format!(
        "the receiver refused {request} ({status_line}): {why}"
    ))
}

async fn with_timeout<T>(
    what: &str,
    f: impl std::future::Future<Output = Result<T, AirPlayError>>,
) -> Result<T, AirPlayError> {
    tokio::time::timeout(REPLY_TIMEOUT, f)
        .await
        .map_err(|_| AirPlayError::Raop(format!("no reply to {what}")))?
        .map_err(explain)
}

fn unspecified_like(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    }
}

/// Answers the receiver's timing requests until aborted. Only packets from the
/// receiver's address are answered, so this port cannot be used to reflect
/// traffic at someone else.
fn spawn_timing_responder(socket: UdpSocket, receiver_ip: IpAddr) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf = [0u8; 128];
        loop {
            let (len, from) = match socket.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(e) => {
                    warn!(%e, "AirPlay audio timing socket failed");
                    return;
                }
            };
            let received = NtpTime::now();
            if from.ip() != receiver_ip {
                debug!(%from, "timing packet from a stranger, ignored");
                continue;
            }
            match rtp::timing_reply(&buf[..len], received, NtpTime::now()) {
                Some(reply) => {
                    if let Err(e) = socket.send_to(&reply, from).await {
                        warn!(%e, "could not answer a timing request");
                    }
                }
                None => debug!(len, "not a timing request, ignored"),
            }
        }
    })
}

/// Aborts the timing task however `run` returns.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Where the stream is, in RTP terms.
struct Stream {
    data: UdpSocket,
    control: UdpSocket,
    server_addr: SocketAddr,
    control_addr: SocketAddr,
    key: Option<AudioKey>,
    ssrc: u32,
    seq: u16,
    rtptime: u32,
    latency: u32,
    first_packet: bool,
    frames_since_sync: u32,
    pending: Vec<u8>,
    sent: u64,
}

impl Stream {
    async fn send_sync(&mut self, first: bool) -> Result<(), AirPlayError> {
        let p = rtp::sync_packet(
            first,
            self.rtptime.wrapping_sub(self.latency),
            NtpTime::now(),
            self.rtptime,
        );
        self.control.send_to(&p, self.control_addr).await?;
        self.frames_since_sync = 0;
        Ok(())
    }

    async fn push(&mut self, pcm: &[u8]) -> Result<(), AirPlayError> {
        self.pending.extend_from_slice(pcm);
        let mut offset = 0;
        while self.pending.len() - offset >= PCM_BYTES_PER_PACKET {
            let chunk = &self.pending[offset..offset + PCM_BYTES_PER_PACKET];
            offset += PCM_BYTES_PER_PACKET;
            let mut payload = encode_uncompressed(chunk);
            if let Some(key) = &self.key {
                key.encrypt_payload(&mut payload);
            }
            if self.first_packet || self.frames_since_sync >= SAMPLE_RATE {
                let first = self.first_packet;
                self.send_sync(first).await?;
            }
            let packet = rtp::audio_packet(
                self.first_packet,
                self.seq,
                self.rtptime,
                self.ssrc,
                &payload,
            );
            self.data.send_to(&packet, self.server_addr).await?;
            self.first_packet = false;
            self.seq = self.seq.wrapping_add(1);
            self.rtptime = self.rtptime.wrapping_add(FRAMES_PER_PACKET);
            self.frames_since_sync += FRAMES_PER_PACKET;
            self.sent += 1;
        }
        self.pending.drain(..offset);
        Ok(())
    }
}

async fn run(
    config: RaopConfig,
    mut cmd_rx: mpsc::Receiver<Command>,
    evt_tx: &mpsc::Sender<SessionEvent>,
) -> Result<(), AirPlayError> {
    let receiver = config.receiver;
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(receiver))
        .await
        .map_err(|_| AirPlayError::Connection(format!("no answer from {receiver}")))?
        .map_err(|e| AirPlayError::Connection(format!("{receiver}: {e}")))?;
    let _ = tcp.set_nodelay(true);

    let mut rng = rand::rngs::OsRng;
    let session_id = rng.next_u32();
    let mut rtsp = RtspClient::new(tcp, rng.next_u64(), rng.next_u32());
    let local_ip = rtsp.local_addr()?.ip();
    let url = match local_ip {
        IpAddr::V4(ip) => format!("rtsp://{ip}/{session_id}"),
        IpAddr::V6(ip) => format!("rtsp://[{ip}]/{session_id}"),
    };

    // UDP sockets before SETUP, so their ports can go in the Transport header.
    let bind = SocketAddr::new(unspecified_like(receiver.ip()), 0);
    let data = UdpSocket::bind(bind).await?;
    let control = UdpSocket::bind(bind).await?;
    let timing = UdpSocket::bind(bind).await?;
    let control_port = control.local_addr()?.port();
    let timing_port = timing.local_addr()?.port();
    let _timing_task = AbortOnDrop(spawn_timing_responder(timing, receiver.ip()));

    info!(%receiver, "AirPlay audio: OPTIONS");
    with_timeout("OPTIONS", rtsp.request("OPTIONS", "*", &[], None)).await?;

    let (key, sdp, challenge) = match &config.encryption {
        RaopEncryption::Clear => (
            None,
            announce_sdp(session_id, local_ip, receiver.ip(), None),
            None,
        ),
        RaopEncryption::Rsa(public) => {
            let key = AudioKey::generate();
            let wrapped = public.encrypt_oaep_sha1(key.key())?;
            let sdp = announce_sdp(
                session_id,
                local_ip,
                receiver.ip(),
                Some(SdpKey {
                    wrapped_key: &wrapped,
                    iv: key.iv(),
                }),
            );
            let mut challenge = [0u8; 16];
            rng.fill_bytes(&mut challenge);
            (Some(key), sdp, Some(base64_no_pad(&challenge)))
        }
    };
    let mut announce_headers: Vec<(&str, &str)> = Vec::new();
    if let Some(c) = &challenge {
        announce_headers.push(("Apple-Challenge", c));
    }
    info!(encrypted = key.is_some(), "AirPlay audio: ANNOUNCE");
    with_timeout(
        "ANNOUNCE",
        rtsp.request(
            "ANNOUNCE",
            &url,
            &announce_headers,
            Some(("application/sdp", sdp.as_bytes())),
        ),
    )
    .await?;

    let transport = format!(
        "RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port={control_port};timing_port={timing_port}"
    );
    let reply = with_timeout(
        "SETUP",
        rtsp.request("SETUP", &url, &[("Transport", &transport)], None),
    )
    .await?;
    let ports = parse_transport(
        reply
            .header("Transport")
            .ok_or(AirPlayError::Raop("SETUP reply has no Transport".into()))?,
    )?;
    if let Some(session) = reply.header("Session") {
        rtsp.set_session(session);
    }
    info!(?ports, "AirPlay audio: SETUP done");

    let ssrc = rng.next_u32();
    let start_seq = (rng.next_u32() & 0xffff) as u16;
    let start_rtptime = rng.next_u32();
    let rtp_info = format!("seq={start_seq};rtptime={start_rtptime}");
    let reply = with_timeout(
        "RECORD",
        rtsp.request(
            "RECORD",
            &url,
            &[("Range", "npt=0-"), ("RTP-Info", &rtp_info)],
            None,
        ),
    )
    .await?;
    let latency = reply
        .header("Audio-Latency")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0)
        .max(MIN_LATENCY_FRAMES);
    info!(latency, "AirPlay audio: RECORD accepted");

    if let Some(percent) = config.initial_volume_percent {
        set_volume(&mut rtsp, &url, percent).await?;
    }

    let mut stream = Stream {
        data,
        control,
        server_addr: SocketAddr::new(receiver.ip(), ports.server),
        control_addr: SocketAddr::new(receiver.ip(), ports.control),
        key,
        ssrc,
        seq: start_seq,
        rtptime: start_rtptime,
        latency,
        first_packet: true,
        frames_since_sync: 0,
        pending: Vec::with_capacity(PCM_BYTES_PER_PACKET * 4),
        sent: 0,
    };

    let _ = evt_tx.send(SessionEvent::Ready).await;

    let mut keep_alive = tokio::time::interval(KEEP_ALIVE);
    keep_alive.tick().await; // the first tick is immediate
    let mut ctrl_buf = [0u8; 64];
    // Some systems report an ICMP error on an unconnected UDP socket as a
    // failed receive. Stop listening then, rather than spin on it.
    let mut control_ok = true;
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => match cmd {
                Some(Command::Pcm(pcm)) => stream.push(&pcm).await?,
                Some(Command::Volume(percent)) => set_volume(&mut rtsp, &url, percent).await?,
                Some(Command::Stop) | None => break,
            },
            got = stream.control.recv_from(&mut ctrl_buf), if control_ok => match got {
                // Retransmit requests (type 85) are not served in this slice.
                Ok((len, from)) => {
                    if ctrl_buf.get(1).map(|b| b & 0x7f) == Some(rtp::PT_RETRANSMIT_REQUEST) {
                        debug!(%from, len, "retransmit request ignored");
                    }
                }
                Err(e) => {
                    debug!(%e, "control socket receive failed; no longer listening");
                    control_ok = false;
                }
            },
            _ = keep_alive.tick() => {
                with_timeout("OPTIONS", rtsp.request("OPTIONS", "*", &[], None)).await?;
            },
        }
    }

    info!(packets = stream.sent, "AirPlay audio: stopping");
    let rtp_info = format!("seq={};rtptime={}", stream.seq, stream.rtptime);
    if let Err(e) = with_timeout(
        "FLUSH",
        rtsp.request("FLUSH", &url, &[("RTP-Info", &rtp_info)], None),
    )
    .await
    {
        warn!(%e, "FLUSH failed");
    }
    if let Err(e) = with_timeout("TEARDOWN", rtsp.request("TEARDOWN", &url, &[], None)).await {
        warn!(%e, "TEARDOWN failed");
    }
    Ok(())
}

async fn set_volume(rtsp: &mut RtspClient, url: &str, percent: f32) -> Result<(), AirPlayError> {
    let body = set_parameter_body(percent);
    with_timeout(
        "SET_PARAMETER",
        rtsp.request(
            "SET_PARAMETER",
            url,
            &[],
            Some(("text/parameters", body.as_bytes())),
        ),
    )
    .await
    .map(|_| ())
}
