//! An in-process fake RAOP receiver on localhost: TCP for RTSP, three UDP
//! sockets for audio, control and timing. It checks the request sequence and
//! headers, reads the SDP, unwraps the AES key with the *test* key pair,
//! decrypts and decodes the audio, and checks the sync and timing packets.
//!
//! No real device is involved.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UdpSocket};

use super::alac::test_support::decode_uncompressed;
use super::crypto::test_support::{decrypt_oaep_sha1_test_key, decrypt_payload, test_public_key};
use super::rtp::{parse_audio_header, NtpTime};
use super::rtsp::read_message;
use super::*;
use crate::session::SessionEvent;
use crate::AirPlayError;

const WAIT: Duration = Duration::from_secs(5);
const SESSION_ID: &str = "DEADBEEF";

#[derive(Default)]
struct Seen {
    methods: Vec<String>,
    sdp: String,
    challenge: Option<String>,
    key: Option<([u8; 16], [u8; 16])>,
    sender_control_port: u16,
    sender_timing_port: u16,
    record_seq: u16,
    record_rtptime: u32,
    volume_body: Option<String>,
    flush_rtp_info: Option<String>,
    problems: Vec<String>,
}

struct Fake {
    rtsp_addr: SocketAddr,
    server: UdpSocket,
    control: UdpSocket,
    timing: UdpSocket,
    seen: Arc<Mutex<Seen>>,
    task: tokio::task::JoinHandle<()>,
}

fn rtp_info(v: &str) -> Option<(u16, u32)> {
    let mut seq = None;
    let mut rtptime = None;
    for part in v.split(';') {
        match part.split_once('=') {
            Some(("seq", s)) => seq = s.parse().ok(),
            Some(("rtptime", t)) => rtptime = t.parse().ok(),
            _ => {}
        }
    }
    Some((seq?, rtptime?))
}

async fn start_fake(refuse_announce: Option<u16>) -> Fake {
    let lo = Ipv4Addr::LOCALHOST;
    let listener = TcpListener::bind((lo, 0)).await.unwrap();
    let server = UdpSocket::bind((lo, 0)).await.unwrap();
    let control = UdpSocket::bind((lo, 0)).await.unwrap();
    let timing = UdpSocket::bind((lo, 0)).await.unwrap();
    let ports = (
        server.local_addr().unwrap().port(),
        control.local_addr().unwrap().port(),
        timing.local_addr().unwrap().port(),
    );
    let seen = Arc::new(Mutex::new(Seen::default()));
    let rtsp_addr = listener.local_addr().unwrap();

    let seen_task = seen.clone();
    let task = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let mut sock = BufReader::new(sock);
        while let Ok(Some(req)) = read_message(&mut sock).await {
            let method = req.first_line.split(' ').next().unwrap_or("").to_string();
            let (status, extra, cseq) = {
                let mut s = seen_task.lock().unwrap();
                s.methods.push(method.clone());
                for h in [
                    "CSeq",
                    "User-Agent",
                    "Client-Instance",
                    "DACP-ID",
                    "Active-Remote",
                ] {
                    if req.header(h).is_none() {
                        s.problems.push(format!("{method} has no {h}"));
                    }
                }
                let after_setup = s.methods.iter().any(|m| m == "SETUP") && method != "SETUP";
                if after_setup && method != "OPTIONS" && req.header("Session") != Some(SESSION_ID) {
                    s.problems
                        .push(format!("{method} has Session {:?}", req.header("Session")));
                }
                let mut extra = String::new();
                let mut status = "200 OK".to_string();
                match method.as_str() {
                    "OPTIONS" => {
                        if !req.first_line.starts_with("OPTIONS * RTSP/1.0") {
                            s.problems
                                .push(format!("bad OPTIONS line {}", req.first_line));
                        }
                        extra += "Public: ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER\r\n";
                    }
                    "ANNOUNCE" => {
                        if req.header("Content-Type") != Some("application/sdp") {
                            s.problems.push("ANNOUNCE Content-Type".into());
                        }
                        s.sdp = String::from_utf8(req.body.clone()).unwrap();
                        s.challenge = req.header("Apple-Challenge").map(str::to_string);
                        let attr = |name: &str| {
                            s.sdp
                                .lines()
                                .find_map(|l| l.strip_prefix(name))
                                .map(|v| STANDARD_NO_PAD.decode(v).unwrap())
                        };
                        if let (Some(wrapped), Some(iv)) = (attr("a=rsaaeskey:"), attr("a=aesiv:"))
                        {
                            let key = decrypt_oaep_sha1_test_key(&wrapped).unwrap();
                            s.key = Some((key.try_into().unwrap(), iv.try_into().unwrap()));
                        }
                        if let Some(code) = refuse_announce {
                            status = format!("{code} Forbidden");
                        }
                    }
                    "SETUP" => {
                        let t = req.header("Transport").unwrap_or("").to_string();
                        if !t.starts_with("RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;") {
                            s.problems.push(format!("Transport {t}"));
                        }
                        for part in t.split(';') {
                            match part.split_once('=') {
                                Some(("control_port", p)) => {
                                    s.sender_control_port = p.parse().unwrap()
                                }
                                Some(("timing_port", p)) => {
                                    s.sender_timing_port = p.parse().unwrap()
                                }
                                _ => {}
                            }
                        }
                        extra += &format!(
                        "Transport: RTP/AVP/UDP;unicast;mode=record;server_port={};control_port={};timing_port={}\r\nSession: {SESSION_ID};timeout=60\r\nAudio-Jack-Status: connected\r\n",
                        ports.0, ports.1, ports.2
                    );
                    }
                    "RECORD" => {
                        if req.header("Range") != Some("npt=0-") {
                            s.problems.push("RECORD Range".into());
                        }
                        match req.header("RTP-Info").and_then(rtp_info) {
                            Some((seq, t)) => (s.record_seq, s.record_rtptime) = (seq, t),
                            None => s.problems.push("RECORD RTP-Info".into()),
                        }
                        // Lower than our minimum: the sender must keep 11025.
                        extra += "Audio-Latency: 2205\r\n";
                    }
                    "SET_PARAMETER" => {
                        if req.header("Content-Type") != Some("text/parameters") {
                            s.problems.push("SET_PARAMETER Content-Type".into());
                        }
                        s.volume_body = Some(String::from_utf8(req.body.clone()).unwrap());
                    }
                    "FLUSH" => s.flush_rtp_info = req.header("RTP-Info").map(str::to_string),
                    "TEARDOWN" => {}
                    other => s.problems.push(format!("unexpected {other}")),
                }
                let cseq = req.header("CSeq").unwrap_or("0").to_string();
                (status, extra, cseq)
            };
            let reply = format!(
                "RTSP/1.0 {status}\r\nServer: AirTunes/130.14\r\nCSeq: {cseq}\r\n{extra}\r\n"
            );
            if sock.get_mut().write_all(reply.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    Fake {
        rtsp_addr,
        server,
        control,
        timing,
        seen,
        task,
    }
}

async fn recv(sock: &UdpSocket) -> Vec<u8> {
    let mut buf = vec![0u8; 2048];
    let (n, _) = tokio::time::timeout(WAIT, sock.recv_from(&mut buf))
        .await
        .expect("timed out waiting for a UDP packet")
        .unwrap();
    buf.truncate(n);
    buf
}

async fn wait_ready(session: &mut RaopSession) {
    match tokio::time::timeout(WAIT, session.events().recv())
        .await
        .unwrap()
    {
        Some(SessionEvent::Ready) => {}
        Some(SessionEvent::Ended(e)) => panic!("ended before Ready: {e:?}"),
        None => panic!("no event"),
    }
}

/// Runs a whole session against the fake and checks everything it sees.
async fn full_session(encryption: RaopEncryption) {
    let encrypted = matches!(encryption, RaopEncryption::Rsa(_));
    let fake = start_fake(None).await;
    let mut session = RaopSession::start(RaopConfig {
        receiver: fake.rtsp_addr,
        encryption,
        initial_volume_percent: Some(50.0),
    });
    wait_ready(&mut session).await;

    // The receiver asks us the time; we answer on the port we gave in SETUP.
    let timing_port = fake.seen.lock().unwrap().sender_timing_port;
    let mut request = [0u8; 32];
    request[..4].copy_from_slice(&[0x80, 0xd2, 0x00, 0x07]);
    request[24..].copy_from_slice(&[0x83, 0xc1, 0x17, 0xcc, 0xaf, 0xba, 0x9b, 0x32]);
    fake.timing
        .send_to(&request, (Ipv4Addr::LOCALHOST, timing_port))
        .await
        .unwrap();
    let reply = recv(&fake.timing).await;
    assert_eq!(reply.len(), 32);
    assert_eq!(reply[..4], [0x80, 0xd3, 0x00, 0x07]);
    assert_eq!(reply[8..16], request[24..32], "origin = our transmit time");
    let received = NtpTime::from_bytes(reply[16..24].try_into().unwrap());
    assert!(received.seconds > 3_786_825_600, "a real clock");

    // Two whole packets and a bit; the bit must wait.
    let pcm: Vec<u8> = (0..PCM_BYTES_PER_PACKET * 2 + 100)
        .map(|i| (i * 31 + 7) as u8)
        .collect();
    session.send_pcm(pcm[..1000].to_vec()).await.unwrap();
    session.send_pcm(pcm[1000..].to_vec()).await.unwrap();

    let (seq0, rt0) = {
        let s = fake.seen.lock().unwrap();
        (s.record_seq, s.record_rtptime)
    };
    let sync = recv(&fake.control).await;
    assert_eq!(sync.len(), 20);
    assert_eq!(
        sync[..4],
        [0x90, 0xd4, 0x00, 0x07],
        "first sync has extension bit"
    );
    let now_playing = u32::from_be_bytes(sync[4..8].try_into().unwrap());
    let next = u32::from_be_bytes(sync[16..20].try_into().unwrap());
    assert_eq!(next, rt0, "sync names the first packet's timestamp");
    assert_eq!(now_playing, rt0.wrapping_sub(MIN_LATENCY_FRAMES));

    let mut ssrc = None;
    for i in 0..2u16 {
        let packet = recv(&fake.server).await;
        let h = parse_audio_header(&packet).unwrap();
        assert_eq!(h.payload_type, 0x60);
        assert_eq!(h.marker, i == 0, "marker only on the first packet");
        assert_eq!(h.seq, seq0.wrapping_add(i));
        assert_eq!(
            h.timestamp,
            rt0.wrapping_add(u32::from(i) * FRAMES_PER_PACKET)
        );
        assert_eq!(*ssrc.get_or_insert(h.ssrc), h.ssrc);
        let mut payload = packet[12..].to_vec();
        assert_eq!(payload.len(), 1412);
        let key = fake.seen.lock().unwrap().key;
        match key {
            Some((k, iv)) => {
                let start = usize::from(i) * PCM_BYTES_PER_PACKET;
                let plain = alac::encode_uncompressed(&pcm[start..start + PCM_BYTES_PER_PACKET]);
                assert_ne!(payload, plain, "payload is encrypted");
                assert_eq!(payload[1408..], plain[1408..], "tail is clear");
                decrypt_payload(&k, &iv, &mut payload);
            }
            None => assert!(!encrypted, "encrypted session sent no key"),
        }
        let start = usize::from(i) * PCM_BYTES_PER_PACKET;
        assert_eq!(
            decode_uncompressed(&payload).unwrap(),
            pcm[start..start + PCM_BYTES_PER_PACKET]
        );
    }

    session.stop().await.unwrap();
    match tokio::time::timeout(WAIT, session.events().recv())
        .await
        .unwrap()
    {
        Some(SessionEvent::Ended(None)) => {}
        other => panic!("expected a clean end, got {other:?}"),
    }
    tokio::time::timeout(WAIT, fake.task)
        .await
        .unwrap()
        .unwrap();

    let s = fake.seen.lock().unwrap();
    assert!(s.problems.is_empty(), "{:?}", s.problems);
    assert_eq!(
        s.methods,
        [
            "OPTIONS",
            "ANNOUNCE",
            "SETUP",
            "RECORD",
            "SET_PARAMETER",
            "FLUSH",
            "TEARDOWN"
        ]
    );
    assert_ne!(s.sender_control_port, 0);
    assert_eq!(s.volume_body.as_deref(), Some("volume: -15.000000\r\n"));
    assert_eq!(
        s.flush_rtp_info.as_deref(),
        Some(
            format!(
                "seq={};rtptime={}",
                seq0.wrapping_add(2),
                rt0.wrapping_add(704)
            )
            .as_str()
        )
    );
    assert!(s.sdp.contains("a=rtpmap:96 AppleLossless\r\n"));
    assert!(s
        .sdp
        .contains("a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n"));
    assert!(s.sdp.contains("c=IN IP4 127.0.0.1\r\n"));
    if encrypted {
        assert!(s.key.is_some());
        let challenge = STANDARD_NO_PAD
            .decode(s.challenge.as_deref().expect("Apple-Challenge"))
            .unwrap();
        assert_eq!(challenge.len(), 16);
    } else {
        assert!(s.key.is_none());
        assert!(!s.sdp.contains("rsaaeskey") && !s.sdp.contains("aesiv"));
        assert!(s.challenge.is_none());
    }
}

#[tokio::test]
async fn clear_session_against_fake_receiver() {
    full_session(RaopEncryption::Clear).await;
}

#[tokio::test]
async fn encrypted_session_against_fake_receiver() {
    full_session(RaopEncryption::Rsa(test_public_key())).await;
}

#[tokio::test]
async fn refused_announce_is_explained() {
    let fake = start_fake(Some(403)).await;
    let mut session = RaopSession::start(RaopConfig {
        receiver: fake.rtsp_addr,
        encryption: RaopEncryption::Clear,
        initial_volume_percent: None,
    });
    match tokio::time::timeout(WAIT, session.events().recv())
        .await
        .unwrap()
    {
        Some(SessionEvent::Ended(Some(e))) => {
            let msg = e.to_string();
            assert!(msg.contains("ANNOUNCE"), "{msg}");
            assert!(msg.contains("403"), "{msg}");
            assert!(msg.contains("pairing"), "{msg}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let s = fake.seen.lock().unwrap();
    assert_eq!(s.methods, ["OPTIONS", "ANNOUNCE"]);
}

#[tokio::test]
async fn nobody_listening_fails_fast() {
    // Bind and drop, so the port is very likely closed.
    let addr = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let mut session = RaopSession::start(RaopConfig {
        receiver: addr,
        encryption: RaopEncryption::Clear,
        initial_volume_percent: None,
    });
    match tokio::time::timeout(WAIT, session.events().recv())
        .await
        .unwrap()
    {
        Some(SessionEvent::Ended(Some(AirPlayError::Connection(_)))) => {}
        other => panic!("expected a connection error, got {other:?}"),
    }
}
