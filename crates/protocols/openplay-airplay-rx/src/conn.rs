//! One AirPlay control connection: the request handlers of UxPlay's
//! `lib/raop_handlers.h` and the rules of OpenPlay's patch 0003, with the
//! Allow gate (`crate::gate`) in place of UxPlay's PIN.
//!
//! No I/O here. The server (`crate::server`) feeds requests in and carries
//! out the [`Outcome`]: send a reply, ask the human, start the mirror stream.
//!
//! Before a connection is verified it is served only `GET /info`, `OPTIONS`,
//! `/pair-pin-start`, `/pair-setup-pin` and `/pair-verify`; anything else
//! gets 470 and the connection is closed (patch 0003). It becomes verified
//! by pair-setup-pin step 3 after Allow and the right code, or by
//! pair-verify of a remembered key after Allow.

use std::sync::Arc;

use plist::{Dictionary, Value};

use crate::bplist;
use crate::fairplay::{FairPlay, EKEY_LEN, HANDSHAKE_REQUEST_LEN, SETUP_REQUEST_LEN};
use crate::gate::{Ask, Gate};
use crate::pairing::pin::PinSetup;
use crate::pairing::verify::{self, PairVerify};
use crate::pairing::{stream_key, Identity};
use crate::rtsp::{Request, Response};
use crate::txt::{self, ServiceInfo};

/// Ports the server opens on demand for SETUP.
pub trait Ports {
    fn timing(&mut self) -> std::io::Result<u16>;
    fn mirror(&mut self) -> std::io::Result<u16>;
    /// (data, control)
    fn audio(&mut self) -> std::io::Result<(u16, u16)>;
}

/// The picture size and rate offered in `/info` (UxPlay's defaults).
#[derive(Debug, Clone, Copy)]
pub struct Display {
    pub width: u16,
    pub height: u16,
    pub refresh_rate: u8,
    pub max_fps: u8,
}

impl Default for Display {
    fn default() -> Self {
        // raop_init in lib/raop.c
        Self {
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            max_fps: 30,
        }
    }
}

/// What the server does next.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Reply(Response),
    /// Send the reply, then show Allow; call [`Conn::decided`] with the
    /// answer when it comes, and keep serving the connection meanwhile.
    ReplyThenAsk(Response, Ask),
    /// Show Allow; send what [`Conn::decided`] returns. The device is
    /// waiting for this reply.
    AskThenReply(Ask),
    /// Send the reply and accept the mirror stream on the port in it.
    Mirror {
        reply: Response,
        stream_key: [u8; 16],
        stream_connection_id: u64,
    },
    /// Send the reply and stop the mirror stream.
    StopMirror(Response),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// Allow for a remembered device that has just proved its key. (A new
    /// device's Allow and code are the gate's: `Gate::begin_attempt`.)
    Verify,
}

/// Why a pair-verify may go ahead. Nothing is claimed or moved until step 2
/// has proved the key: the key itself travels in clear in step 1.
enum Why {
    /// Paired with the code on this connection a moment ago.
    Same,
    /// Paired with the code on another connection that still holds the gate.
    Fresh([u8; 32]),
    /// Remembered from an earlier code pairing: Allow is asked after step 2.
    Remembered(String),
}

struct Verifying {
    pv: PairVerify,
    why: Why,
}

/// The state of one AirPlay control connection.
pub struct Conn {
    id: u64,
    peer: String,
    gate: Gate,
    identity: Arc<Identity>,
    info: Arc<ServiceInfo>,
    display: Display,
    verified: bool,
    pending: Option<Pending>,
    pin: PinSetup,
    /// Paired with the code on this connection; remembered at SETUP.
    paired_key: Option<[u8; 32]>,
    verifying: Option<Verifying>,
    ecdh: Option<[u8; 32]>,
    fairplay: FairPlay,
    stream_key: Option<[u8; 16]>,
    casting: bool,
}

/// The device's name as shown on screen: chosen by the sender, so a
/// security-relevant value. Printable characters only (no controls, no
/// bidirectional overrides), at most 40.
pub fn sanitize_name(name: &str) -> String {
    // The same list openplay-receiver uses for OpenPlay senders' names.
    let clean: String = name
        .chars()
        .filter(|c| !openplay_protocol::is_hidden_or_misleading(*c))
        .take(40)
        .collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() {
        "Apple device".into()
    } else {
        clean
    }
}

/// 409 and close: another device holds the gate.
fn busy() -> Response {
    let mut r = Response::new(409);
    r.close = true;
    r
}

fn uint(v: u64) -> Value {
    Value::Integer(v.into())
}

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    let mut d = Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.to_string(), v);
    }
    Value::Dictionary(d)
}

impl Conn {
    pub fn new(
        id: u64,
        peer: String,
        gate: Gate,
        identity: Arc<Identity>,
        info: Arc<ServiceInfo>,
        display: Display,
    ) -> Self {
        Self {
            id,
            peer,
            gate,
            identity,
            info,
            display,
            verified: false,
            pending: None,
            pin: PinSetup::new(),
            paired_key: None,
            verifying: None,
            ecdh: None,
            fairplay: FairPlay::new(),
            stream_key: None,
            casting: false,
        }
    }

    /// This connection holds the gate.
    pub fn holds_gate(&self) -> bool {
        self.gate.owns(self.id)
    }

    pub fn is_verified(&self) -> bool {
        self.verified
    }

    /// The connection's number (also its ticket at the gate).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// End the attempt: forget the code, take the prompt down, refuse.
    fn fail(&mut self) -> Outcome {
        self.pending = None;
        self.verifying = None;
        self.gate.release(self.id);
        Outcome::Reply(Response::refused())
    }

    /// Takes one request and says what the server does next (an [`Outcome`]).
    pub fn handle(&mut self, req: &Request, ports: &mut dyn Ports) -> Outcome {
        let m = req.method.as_str();
        let u = req.uri.as_str();
        let pre_auth = matches!(
            (m, u),
            ("GET", "/info")
                | ("OPTIONS", _)
                | (
                    "POST",
                    "/pair-pin-start" | "/pair-setup-pin" | "/pair-verify"
                )
        );
        let awaiting = self.pending.is_some() || self.gate.attempt_undecided(self.id).is_some();
        if awaiting && !(m == "GET" && u == "/info") {
            // Nothing else while a decision is awaited on this connection.
            return self.fail();
        }
        if !self.verified && !pre_auth {
            return self.fail();
        }
        if self.verified && !pre_auth && !self.gate.owns(self.id) {
            return self.fail();
        }
        match (m, u) {
            ("GET", "/info") => Outcome::Reply(self.info(req)),
            ("OPTIONS", _) => Outcome::Reply(Response::ok().header(
                "Public",
                "SETUP, RECORD, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER",
            )),
            ("POST", "/pair-pin-start") => self.pin_start(),
            ("POST", "/pair-setup-pin") => self.pair_setup_pin(req),
            ("POST", "/pair-verify") => self.pair_verify(req),
            ("POST", "/fp-setup") => self.fp_setup(req),
            ("SETUP", _) => self.setup(req, ports),
            ("GET_PARAMETER", _) => Outcome::Reply(self.get_parameter(req)),
            ("SET_PARAMETER", _) => Outcome::Reply(if req.header("Content-Type").is_some() {
                Response::ok()
            } else {
                Response::new(451)
            }),
            ("RECORD", _) => Outcome::Reply(
                Response::ok()
                    .header("Audio-Latency", "0")
                    .header("Audio-Jack-Status", "connected; type=analog"),
            ),
            ("FLUSH", _) | ("POST", "/feedback" | "/audioMode") => Outcome::Reply(Response::ok()),
            ("TEARDOWN", _) => self.teardown(req),
            _ => Outcome::Reply(Response::new(501)),
        }
    }

    /// The human answered an [`Outcome::ReplyThenAsk`] or
    /// [`Outcome::AskThenReply`]. Returns the reply to send, for the latter.
    pub fn decided(&mut self, allowed: bool) -> Option<Response> {
        let Some(pending) = self.pending.take() else {
            // A new device's prompt: the gate shows the code or ends the attempt.
            if let Some(serial) = self.gate.attempt_undecided(self.id) {
                self.gate.attempt_decided(self.id, serial, allowed);
            }
            return None;
        };
        if !allowed || !self.gate.owns(self.id) {
            let Outcome::Reply(r) = self.fail() else {
                unreachable!()
            };
            return Some(r);
        }
        match pending {
            Pending::Verify => {
                self.verified = true;
                self.gate.admission().clear(self.id);
                Some(Response::ok().header("Content-Type", "application/octet-stream"))
            }
        }
    }

    /// The connection closed.
    pub fn closed(&mut self) {
        if self.casting {
            self.casting = false;
            self.gate.admission().cast_ended(self.id);
        }
        self.gate.conn_closed(self.id);
    }

    fn info(&self, req: &Request) -> Response {
        if req.is_bplist() {
            // The first /info asks for the TXT records by name.
            let mut out = Vec::new();
            if let Ok(v) = bplist::parse(&req.body) {
                let q = v
                    .as_dictionary()
                    .and_then(|d| d.get("qualifier"))
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_string);
                match q {
                    Some("txtAirPlay") => out.push((
                        "txtAirPlay",
                        Value::Data(txt::encode(&self.info.airplay_txt())),
                    )),
                    Some("txtRAOP") => {
                        out.push(("txtRAOP", Value::Data(txt::encode(&self.info.raop_txt()))))
                    }
                    _ => {}
                }
            }
            return Response::ok().bplist(&dict(out));
        }
        let d = self.display;
        let id = self.info.device_id_string();
        let latency = |t: u64| {
            dict(vec![
                ("type", uint(t)),
                ("inputLatencyMicros", uint(0)),
                ("audioType", Value::String("default".into())),
                ("outputLatencyMicros", Value::Boolean(false)),
            ])
        };
        let format = |t: u64| {
            dict(vec![
                ("audioOutputFormats", uint(0x3ff_fffc)),
                ("type", uint(t)),
                ("audioInputFormats", uint(0x3ff_fffc)),
            ])
        };
        let display = dict(vec![
            (
                "uuid",
                Value::String("e0ff8a27-6738-3d56-8a16-cc53aacee925".into()),
            ),
            ("widthPhysical", uint(0)),
            ("heightPhysical", uint(0)),
            ("width", uint(d.width.into())),
            ("height", uint(d.height.into())),
            ("widthPixels", uint(d.width.into())),
            ("heightPixels", uint(d.height.into())),
            ("rotation", Value::Boolean(false)),
            (
                "refreshRate",
                Value::Real(1.0 / f64::from(d.refresh_rate.max(1))),
            ),
            ("maxFPS", uint(d.max_fps.into())),
            ("overscanned", Value::Boolean(false)),
            ("features", uint(14)),
        ]);
        Response::ok().bplist(&dict(vec![
            ("deviceID", Value::String(id.clone())),
            ("macAddress", Value::String(id)),
            ("pk", Value::Data(self.identity.public().to_vec())),
            ("features", uint(txt::FEATURES)),
            ("name", Value::String(self.info.name.clone())),
            ("pi", Value::String(txt::PI.into())),
            ("vv", uint(2)),
            ("statusFlags", uint(68)),
            ("keepAliveLowPower", uint(1)),
            ("sourceVersion", Value::String(txt::SOURCE_VERSION.into())),
            ("keepAliveSendStatsAsBody", Value::Boolean(true)),
            ("model", Value::String(txt::MODEL.into())),
            ("initialVolume", Value::Real(0.0)),
            (
                "audioLatencies",
                Value::Array(vec![latency(100), latency(101)]),
            ),
            ("audioFormats", Value::Array(vec![format(100), format(101)])),
            ("displays", Value::Array(vec![display])),
        ]))
    }

    fn pin_start(&mut self) -> Outcome {
        // A new attempt: any earlier code is void.
        if self.gate.begin_attempt(self.id, &self.peer).is_none() {
            return Outcome::Reply(busy());
        }
        self.pin = PinSetup::new();
        Outcome::ReplyThenAsk(
            Response::ok(),
            Ask {
                ticket: self.id,
                peer: self.peer.clone(),
                remembered_name: None,
            },
        )
    }

    fn pair_setup_pin(&mut self, req: &Request) -> Outcome {
        let Some(code) = self.gate.attempt_code(self.id, &self.peer) else {
            // No Allow, or the guess is used up.
            return self.fail();
        };
        if !req.is_bplist() {
            return self.fail();
        }
        let Ok(v) = bplist::parse(&req.body) else {
            return self.fail();
        };
        let Some(d) = v.as_dictionary() else {
            return self.fail();
        };
        let data = |k: &str| d.get(k).and_then(Value::as_data);
        let string = |k: &str| d.get(k).and_then(Value::as_string);
        if let (Some(method), Some(user)) = (string("method"), string("user")) {
            if method != "pin" {
                return self.fail();
            }
            return match self.pin.step1(user, &code) {
                Ok(r) => Outcome::Reply(Response::ok().bplist(&dict(vec![
                    ("pk", Value::Data(r.server_public)),
                    ("salt", Value::Data(r.salt.to_vec())),
                ]))),
                Err(_) => self.fail(),
            };
        }
        if let (Some(pk), Some(proof)) = (data("pk"), data("proof")) {
            return match self.pin.step2(pk, proof) {
                Ok(p) => Outcome::Reply(
                    Response::ok().bplist(&dict(vec![("proof", Value::Data(p.to_vec()))])),
                ),
                // The one guess was wrong.
                Err(_) => self.fail(),
            };
        }
        if let (Some(epk), Some(tag)) = (data("epk"), data("authTag")) {
            return match self.pin.step3(&self.identity, epk, tag) {
                Ok(r) => {
                    self.verified = true;
                    self.paired_key = Some(r.device_key);
                    self.gate.note_fresh(r.device_key, self.id);
                    self.gate.finish_attempt(self.id);
                    Outcome::Reply(Response::ok().bplist(&dict(vec![
                        ("epk", Value::Data(r.epk.to_vec())),
                        ("authTag", Value::Data(r.auth_tag.to_vec())),
                    ])))
                }
                Err(_) => self.fail(),
            };
        }
        self.fail()
    }

    fn pair_verify(&mut self, req: &Request) -> Outcome {
        match verify::parse(&req.body) {
            Ok(Some(hello)) => {
                let key = hello.ed25519;
                let why = if self.verified && self.paired_key == Some(key) {
                    // Allow was given before the code. Used up here, so the
                    // same device cannot reuse it on a later connection.
                    self.gate.use_up_fresh(self.id);
                    Why::Same
                } else if self.gate.is_fresh(&key) {
                    Why::Fresh(key)
                } else if let Some(name) = self.gate.admission().remembered(&key) {
                    if !self.gate.free_for(self.id) {
                        return Outcome::Reply(busy());
                    }
                    Why::Remembered(sanitize_name(&name))
                } else {
                    // Unknown key: an empty 200, as UxPlay answers, after
                    // which the device asks for a code (pair-pin-start).
                    return Outcome::Reply(Response::ok());
                };
                match PairVerify::step1(&self.identity, hello) {
                    Ok((pv, reply)) => {
                        self.verifying = Some(Verifying { pv, why });
                        Outcome::Reply(Response::ok().octets(reply.to_vec()))
                    }
                    Err(_) => self.fail(),
                }
            }
            Ok(None) => {
                let Ok(sig) = verify::step2_signature(&req.body) else {
                    return self.fail();
                };
                let Some(Verifying { pv, why }) = self.verifying.take() else {
                    return self.fail();
                };
                let Ok(secret) = pv.step2(sig) else {
                    return self.fail();
                };
                // The key is proved: only now claim or move the gate.
                match why {
                    Why::Same => {}
                    Why::Fresh(key) => {
                        if !self.gate.take_fresh(&key, self.id) {
                            return self.fail();
                        }
                    }
                    Why::Remembered(name) => {
                        if !self.gate.claim(self.id) {
                            return Outcome::Reply(busy());
                        }
                        self.ecdh = Some(secret);
                        self.pending = Some(Pending::Verify);
                        return Outcome::AskThenReply(Ask {
                            ticket: self.id,
                            peer: self.peer.clone(),
                            remembered_name: Some(name),
                        });
                    }
                }
                self.ecdh = Some(secret);
                self.verified = true;
                Outcome::Reply(Response::ok().header("Content-Type", "application/octet-stream"))
            }
            Err(_) => self.fail(),
        }
    }

    fn fp_setup(&mut self, req: &Request) -> Outcome {
        match req.body.len() {
            SETUP_REQUEST_LEN => {
                let r: &[u8; SETUP_REQUEST_LEN] =
                    req.body.as_slice().try_into().expect("length checked");
                match self.fairplay.setup(r) {
                    Ok(out) => Outcome::Reply(Response::ok().octets(out.to_vec())),
                    Err(_) => self.fail(),
                }
            }
            HANDSHAKE_REQUEST_LEN => {
                let r: &[u8; HANDSHAKE_REQUEST_LEN] =
                    req.body.as_slice().try_into().expect("length checked");
                match self.fairplay.handshake(r) {
                    Ok(out) => Outcome::Reply(Response::ok().octets(out.to_vec())),
                    Err(_) => self.fail(),
                }
            }
            _ => self.fail(),
        }
    }

    fn setup(&mut self, req: &Request, ports: &mut dyn Ports) -> Outcome {
        let Ok(v) = bplist::parse(&req.body) else {
            return self.fail();
        };
        let Some(d) = v.as_dictionary() else {
            return self.fail();
        };
        let mut res: Vec<(&str, Value)> = Vec::new();
        if let (Some(ekey), Some(eiv)) = (
            d.get("ekey").and_then(Value::as_data),
            d.get("eiv").and_then(Value::as_data),
        ) {
            let (Ok(ekey), Ok(_eiv)) = (
                <&[u8; EKEY_LEN]>::try_from(ekey),
                <&[u8; 16]>::try_from(eiv),
            ) else {
                return self.fail();
            };
            let Ok(fp_key) = self.fairplay.decrypt(ekey) else {
                return self.fail();
            };
            self.stream_key = Some(stream_key(&fp_key, self.ecdh.as_ref()));
            let name = sanitize_name(d.get("name").and_then(Value::as_string).unwrap_or(""));
            if let Some(key) = self.paired_key.take() {
                self.gate.admission().remember(&key, &name);
            }
            if !self.casting {
                self.casting = true;
                self.gate.admission().cast_started(self.id, &name);
            }
            let Ok(timing) = ports.timing() else {
                return Outcome::Reply(Response::new(500));
            };
            res.push(("timingPort", uint(timing.into())));
            res.push(("eventPort", uint(0)));
        }
        let mut mirror = None;
        if let Some(streams) = d.get("streams").and_then(Value::as_array) {
            let mut out = Vec::new();
            for s in streams {
                let s = s.as_dictionary();
                let ty = s
                    .and_then(|s| s.get("type"))
                    .and_then(Value::as_unsigned_integer);
                match ty {
                    Some(110) => {
                        let Some(key) = self.stream_key else {
                            return self.fail();
                        };
                        let id = s
                            .and_then(|s| s.get("streamConnectionID"))
                            .and_then(|v| {
                                v.as_unsigned_integer()
                                    .or_else(|| v.as_signed_integer().map(|i| i as u64))
                            })
                            .unwrap_or(0);
                        let Ok(port) = ports.mirror() else {
                            return Outcome::Reply(Response::new(500));
                        };
                        mirror = Some((key, id));
                        out.push(dict(vec![
                            ("dataPort", uint(port.into())),
                            ("type", uint(110)),
                        ]));
                    }
                    Some(96) => {
                        // Audio is not played yet: the ports take the packets
                        // and drop them, so a mirroring session still starts.
                        let Ok((data, control)) = ports.audio() else {
                            return Outcome::Reply(Response::new(500));
                        };
                        out.push(dict(vec![
                            ("dataPort", uint(data.into())),
                            ("controlPort", uint(control.into())),
                            ("type", uint(96)),
                        ]));
                    }
                    _ => return self.fail(),
                }
            }
            res.push(("streams", Value::Array(out)));
        }
        let reply = Response::ok().bplist(&dict(res));
        match mirror {
            Some((stream_key, stream_connection_id)) => Outcome::Mirror {
                reply,
                stream_key,
                stream_connection_id,
            },
            None => Outcome::Reply(reply),
        }
    }

    fn get_parameter(&self, req: &Request) -> Response {
        match req.header("Content-Type") {
            None => Response::new(451),
            Some("text/parameters") if req.body.starts_with(b"volume\r\n") => {
                let mut r = Response::ok().header("Content-Type", "text/parameters");
                r.body = b"volume: 0.000000\r\n".to_vec();
                r
            }
            Some(_) => Response::ok(),
        }
    }

    fn teardown(&mut self, req: &Request) -> Outcome {
        let types: Vec<u64> = bplist::parse(&req.body)
            .ok()
            .and_then(|v| {
                v.as_dictionary()
                    .and_then(|d| d.get("streams"))
                    .and_then(Value::as_array)
                    .cloned()
            })
            .unwrap_or_default()
            .iter()
            .filter_map(|s| {
                s.as_dictionary()
                    .and_then(|d| d.get("type"))
                    .and_then(Value::as_unsigned_integer)
            })
            .collect();
        let reply = Response::ok().header("Connection", "close");
        if types.contains(&110) {
            Outcome::StopMirror(reply)
        } else if types.contains(&96) {
            Outcome::Reply(reply)
        } else {
            // The whole session.
            let mut r = reply;
            r.close = true;
            Outcome::Reply(r)
        }
    }
}

impl Drop for Conn {
    /// A connection task that is aborted (evicted by the connection limit)
    /// never reaches its own `closed()`; this does, so the gate is never left
    /// held by a dead connection.
    fn drop(&mut self) {
        self.closed();
    }
}
