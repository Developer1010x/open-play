//! A test AirPlay device, for loopback tests in other crates (feature
//! `test-client`): pin pairing with the code the receiver shows,
//! pair-verify, FairPlay, SETUP and an encrypted mirror stream. It is the
//! device of `server_tests.rs` with I/O errors instead of panics. It is not an
//! iPhone: it proves the receiver agrees with itself, not with Apple.

use std::io::{Error, ErrorKind, Result};
use std::net::SocketAddr;

use ed25519_dalek::SigningKey;
use plist::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::fairplay::FairPlay;
use crate::mirror::{MirrorCipher, HEADER_LEN};
use crate::pairing::pin::client_step3;
use crate::pairing::srp::client;
use crate::pairing::{stream_key, verify};

const BPLIST: Option<&str> = Some("application/x-apple-binary-plist");

fn bad(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what.to_string())
}

fn bp(pairs: Vec<(&str, Value)>) -> Vec<u8> {
    let mut d = plist::Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.into(), v);
    }
    crate::bplist::to_bytes(&Value::Dictionary(d))
}

fn field(body: &[u8], k: &str) -> Result<Value> {
    crate::bplist::parse(body)
        .ok()
        .and_then(|v| v.into_dictionary())
        .and_then(|d| d.get(k).cloned())
        .ok_or_else(|| bad(k))
}

/// One device on one control connection.
pub struct TestDevice {
    ed: SigningKey,
    x: [u8; 32],
    user: String,
    control: TcpStream,
}

impl TestDevice {
    /// Connect to the control port. `seed` picks the device's keys, so the
    /// same seed is the same (remembered) device.
    pub async fn connect(addr: SocketAddr, seed: u8) -> Result<Self> {
        Ok(Self {
            ed: SigningKey::from_bytes(&[seed; 32]),
            x: [seed.wrapping_add(100); 32],
            user: format!("AA:BB:CC:DD:EE:{seed:02X}"),
            control: TcpStream::connect(addr).await?,
        })
    }

    /// Send one request and read the reply: (status, body). Status 0 if the
    /// receiver closed the connection.
    pub async fn request(
        &mut self,
        method: &str,
        uri: &str,
        ctype: Option<&str>,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>)> {
        let s = &mut self.control;
        let mut head = format!(
            "{method} {uri} RTSP/1.0\r\nCSeq: 1\r\nContent-Length: {}\r\n",
            body.len()
        );
        if let Some(c) = ctype {
            head.push_str(&format!("Content-Type: {c}\r\n"));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).await?;
        s.write_all(body).await?;
        let mut buf = Vec::new();
        let mut b = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            if s.read(&mut b).await? == 0 {
                return Ok((0, Vec::new()));
            }
            buf.push(b[0]);
        }
        let head = String::from_utf8(buf).map_err(|_| bad("head"))?;
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| bad("status"))?;
        let len: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .and_then(|l| l.trim().parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).await?;
        Ok((status, body))
    }

    /// `/pair-pin-start`: the receiver shows Allow. Returns the status.
    pub async fn pin_start(&mut self) -> Result<u16> {
        Ok(self.request("POST", "/pair-pin-start", None, b"").await?.0)
    }

    /// pair-setup-pin steps 1 to 3 with `code`. False if a step was refused.
    pub async fn pair(&mut self, code: &str) -> Result<bool> {
        let (st, body) = self
            .request(
                "POST",
                "/pair-setup-pin",
                BPLIST,
                &bp(vec![
                    ("method", Value::String("pin".into())),
                    ("user", Value::String(self.user.clone())),
                ]),
            )
            .await?;
        if st != 200 {
            return Ok(false);
        }
        let salt = field(&body, "salt")?
            .into_data()
            .ok_or_else(|| bad("salt"))?;
        let b_pub = field(&body, "pk")?.into_data().ok_or_else(|| bad("pk"))?;
        let cl = client::respond(&self.user, code.as_bytes(), &salt, &b_pub, &[6; 32]);
        let (st, body) = self
            .request(
                "POST",
                "/pair-setup-pin",
                BPLIST,
                &bp(vec![
                    ("pk", Value::Data(cl.a_pub.clone())),
                    ("proof", Value::Data(cl.proof.to_vec())),
                ]),
            )
            .await?;
        if st != 200 {
            return Ok(false);
        }
        if field(&body, "proof")?.as_data() != Some(&cl.expected_server_proof[..]) {
            return Err(bad("server proof"));
        }
        let (epk, tag) = client_step3(&cl.session_key, &self.ed.verifying_key().to_bytes());
        let (st, _) = self
            .request(
                "POST",
                "/pair-setup-pin",
                BPLIST,
                &bp(vec![
                    ("epk", Value::Data(epk.to_vec())),
                    ("authTag", Value::Data(tag.to_vec())),
                ]),
            )
            .await?;
        Ok(st == 200)
    }

    /// pair-verify against the receiver's public key. `None` if the receiver
    /// does not know this device (empty reply) or refused step 2; else the
    /// shared secret. Step 2 of a remembered device waits for Allow.
    pub async fn verify(&mut self, server_pk: &[u8; 32]) -> Result<Option<[u8; 32]>> {
        let hello = verify::client::hello(&self.x, &self.ed);
        let (st, body) = self.request("POST", "/pair-verify", None, &hello).await?;
        if st != 200 || body.is_empty() {
            return Ok(None);
        }
        let reply: [u8; 96] = body.try_into().map_err(|_| bad("verify reply"))?;
        let (step2, secret) = verify::client::finish(&self.x, &self.ed, server_pk, &reply)
            .ok_or_else(|| bad("server signature"))?;
        let (st, _) = self.request("POST", "/pair-verify", None, &step2).await?;
        Ok((st == 200).then_some(secret))
    }

    /// FairPlay, SETUP with keys and `name`, then SETUP of the mirror
    /// stream; connects to its data port.
    pub async fn start_mirror(&mut self, secret: &[u8; 32], name: &str) -> Result<MirrorSender> {
        let mut fp = FairPlay::new();
        let mut m1 = [0u8; 16];
        m1[4] = 3;
        m1[14] = 2;
        let mut m2 = [9u8; 164];
        m2[4] = 3;
        m2[12] = 2;
        let want = fp.setup(&m1).map_err(|_| bad("fp-setup"))?;
        if self.request("POST", "/fp-setup", None, &m1).await?.1 != want {
            return Err(bad("fp-setup reply"));
        }
        let want = fp.handshake(&m2).map_err(|_| bad("fp-setup 2"))?;
        if self.request("POST", "/fp-setup", None, &m2).await?.1 != want {
            return Err(bad("fp-setup 2 reply"));
        }
        let ekey = [0x5a; 72];
        let (st, _) = self
            .request(
                "SETUP",
                "rtsp://x/1",
                BPLIST,
                &bp(vec![
                    ("ekey", Value::Data(ekey.to_vec())),
                    ("eiv", Value::Data(vec![0; 16])),
                    ("name", Value::String(name.into())),
                ]),
            )
            .await?;
        if st != 200 {
            return Err(bad("SETUP"));
        }
        let id = 77u64;
        let mut stream = plist::Dictionary::new();
        stream.insert("type".into(), Value::Integer(110u64.into()));
        stream.insert("streamConnectionID".into(), Value::Integer(id.into()));
        let (st, body) = self
            .request(
                "SETUP",
                "rtsp://x/1",
                BPLIST,
                &bp(vec![(
                    "streams",
                    Value::Array(vec![Value::Dictionary(stream)]),
                )]),
            )
            .await?;
        if st != 200 {
            return Err(bad("SETUP streams"));
        }
        let port = field(&body, "streams")?
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_dictionary)
            .and_then(|d| d.get("dataPort"))
            .and_then(Value::as_unsigned_integer)
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| bad("dataPort"))?;
        let fp_key = fp.decrypt(&ekey).map_err(|_| bad("ekey"))?;
        let key = stream_key(&fp_key, Some(secret));
        let ip = self.control.peer_addr()?.ip();
        Ok(MirrorSender {
            stream: TcpStream::connect((ip, port)).await?,
            cipher: MirrorCipher::new(&key, id),
        })
    }
}

/// The device's mirror stream.
pub struct MirrorSender {
    stream: TcpStream,
    cipher: MirrorCipher,
}

impl MirrorSender {
    async fn packet(
        &mut self,
        kind: u8,
        opt: u8,
        ts: u64,
        size: (f32, f32),
        payload: &[u8],
    ) -> Result<()> {
        let mut h = [0u8; HEADER_LEN];
        let len = u32::try_from(payload.len()).map_err(|_| bad("payload"))?;
        h[..4].copy_from_slice(&len.to_le_bytes());
        h[4] = kind;
        h[6] = opt;
        h[8..16].copy_from_slice(&ts.to_le_bytes());
        h[56..60].copy_from_slice(&size.0.to_le_bytes());
        h[60..64].copy_from_slice(&size.1.to_le_bytes());
        self.stream.write_all(&h).await?;
        self.stream.write_all(payload).await
    }

    /// The codec packet: an `avcC` record (SPS and PPS), in the clear.
    pub async fn codec(&mut self, avcc: &[u8], width: f32, height: f32, ts: u64) -> Result<()> {
        self.packet(1, 0x16, ts, (width, height), avcc).await
    }

    /// One access unit with 4-byte big-endian length prefixes, encrypted.
    pub async fn frame(&mut self, avc: &[u8], ts: u64) -> Result<()> {
        let mut data = avc.to_vec();
        self.cipher.decrypt(&mut data);
        self.packet(0, 0, ts, (0.0, 0.0), &data).await
    }
}
