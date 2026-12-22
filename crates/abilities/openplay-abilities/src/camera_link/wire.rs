//! Camera Link on the wire: the messages on the `camera` data channel (#191).
//!
//! **Order.** The phone asks for [`Ability::Camera`](crate::Ability::Camera)
//! with the ordinary `ability` request on signaling; the computer's person
//! answers the prompt [`CameraLink::ask`](super::CameraLink::ask) opened.
//! Only after the grant does the phone open the `camera` channel and send
//! **start** with its stream parameters. The computer checks them
//! ([`StreamParams::new`]), opens the device ([`CameraLink::start`](super::CameraLink::start))
//! and answers **started**, or **stop** with the reason. Frames follow.
//! Either side sends **stop** at any time; a stop is always obeyed, whatever
//! its reason byte says.
//!
//! **Messages**, one per data channel message, big-endian, exact lengths:
//!
//! | kind | from | bytes | message |
//! |---|---|---|---|
//! | `0x01` | phone | 12 | start: version `1`, codec (`1` = H.264), width `u16`, height `u16`, fps `u8`, bit rate `u32` kbit/s |
//! | `0x02` | computer | 1 | started |
//! | `0x03` | either | 2 | stop: a [`StopCode`] |
//! | `0x04` | phone | 5 | frame: the access unit's length `u32` |
//! | `0x05` | phone | 2..=16384 | frame data: the next up to 16383 bytes |
//!
//! A frame is one H.264 access unit (Annex B), cut into data messages like a
//! Shared Clipboard item: the length first, then the bytes, no end marker.
//! The length is at most the watchdog's `max_frame_bytes` (4 MiB by default).
//!
//! **Why a data channel and not a WebRTC video track.** (1) A track needs a
//! media section in the offer, and the cast's peer connection is negotiated
//! once, before any Allow; `openplay-pipeline` has no renegotiation, so a
//! camera track would be in every cast's offer whether or not the camera was
//! ever asked for. A channel opens in-band, only after the grant, and the
//! receiver's accept rule refuses the label before it. (2) The computer's
//! rules ([`Watchdog`](super::Watchdog), [`FrameQueue`](super::FrameQueue),
//! [`VirtualCamera::write`](super::VirtualCamera::write)) judge encoded access
//! units; a track would hand decoded pictures to GStreamer past all of them.
//! The cost: a reliable, ordered channel retransmits a lost packet and holds
//! the frames behind it, so a lossy network adds delay instead of dropping a
//! frame. Casts are LAN-local, and both ends keep a small drop-oldest queue,
//! so the delay cannot grow without bound. Not measured on a real network.
//!
//! Anything else (an unknown kind, a wrong length, a version other than 1,
//! a frame before start, data with no frame, a frame inside a frame, more bytes than announced, a
//! length of 0 or over the limit, a message only the other side sends) is not
//! this protocol: the caller closes the channel and ends the session.
//!
//! Nothing here logs, and nothing prints frame bytes.

use thiserror::Error;

use super::params::{ParamError, StreamParams};
use super::queue::Frame;
use super::session::StopReason;

/// The label of the data channel Camera Link runs on: the wire name of the
/// Camera ability.
pub const CAMERA_CHANNEL_LABEL: &str = "camera";
/// The largest message: one data channel message.
pub const MAX_CAMERA_MESSAGE_BYTES: usize = 16 * 1024;
/// The most frame bytes in one data message.
const MAX_DATA_BYTES: usize = MAX_CAMERA_MESSAGE_BYTES - 1;

const START: u8 = 0x01;
const STARTED: u8 = 0x02;
const STOP: u8 = 0x03;
const FRAME: u8 = 0x04;
const DATA: u8 = 0x05;
const VERSION: u8 = 1;
const CODEC_H264: u8 = 1;

/// Why a side stopped, on the wire. A code this build does not know reads
/// as [`StopCode::Other`]; the stop is obeyed all the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCode {
    Other,
    /// Stop pressed on the device that sent it.
    Stopped,
    /// The session or the grant ended.
    Revoked,
    /// No frame for the stall limit.
    Stalled,
    /// Too many bad frames in a row.
    Misbehaving,
    /// The camera or the virtual device failed or was refused.
    DeviceFailed,
    /// The stream parameters were refused.
    BadParams,
    /// Start came before the person allowed, or after the grant was gone.
    NotAllowed,
}

impl StopCode {
    fn to_byte(self) -> u8 {
        match self {
            StopCode::Other => 0,
            StopCode::Stopped => 1,
            StopCode::Revoked => 2,
            StopCode::Stalled => 3,
            StopCode::Misbehaving => 4,
            StopCode::DeviceFailed => 5,
            StopCode::BadParams => 6,
            StopCode::NotAllowed => 7,
        }
    }

    fn from_byte(b: u8) -> Self {
        match b {
            1 => StopCode::Stopped,
            2 => StopCode::Revoked,
            3 => StopCode::Stalled,
            4 => StopCode::Misbehaving,
            5 => StopCode::DeviceFailed,
            6 => StopCode::BadParams,
            7 => StopCode::NotAllowed,
            _ => StopCode::Other,
        }
    }

    /// The code for a session that ended here.
    pub fn for_reason(why: StopReason) -> Self {
        match why {
            StopReason::Stopped => StopCode::Stopped,
            StopReason::Denied => StopCode::NotAllowed,
            StopReason::SessionEnded | StopReason::Revoked => StopCode::Revoked,
            StopReason::Stalled => StopCode::Stalled,
            StopReason::Misbehaving => StopCode::Misbehaving,
            StopReason::DeviceFailed => StopCode::DeviceFailed,
        }
    }
}

/// The parameters in a start message, as numbers. Untrusted until
/// [`StartRequest::params`] checks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartRequest {
    pub codec: u8,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    pub bitrate_kbps: u32,
}

impl StartRequest {
    /// The checked parameters, or the rule they break. Only codec `1`
    /// (H.264) exists.
    pub fn params(&self) -> Result<StreamParams, ParamError> {
        if self.codec != CODEC_H264 {
            return Err(ParamError::Codec);
        }
        StreamParams::new(
            "h264",
            u32::from(self.width),
            u32::from(self.height),
            u32::from(self.fps),
            self.bitrate_kbps,
        )
    }
}

/// A message from the phone, read.
#[derive(Debug, PartialEq, Eq)]
pub enum FromPhone {
    /// Part of a frame; nothing to do yet.
    Nothing,
    Start(StartRequest),
    /// A whole access unit: hand it to `CameraLink::on_frame`.
    Frame(Frame),
    Stop(StopCode),
}

/// A message from the computer, read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromComputer {
    Started,
    Stop(StopCode),
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.bytes() == other.bytes()
    }
}
impl Eq for Frame {}

/// Why a message is not this protocol. Close the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CameraWireError {
    #[error("the message is empty")]
    Empty,
    #[error("the message is larger than a data channel message")]
    TooLarge,
    #[error("the message kind is unknown")]
    UnknownKind,
    #[error("this side never receives that message")]
    WrongSide,
    #[error("the message has the wrong length")]
    BadLength,
    #[error("the version is not 1")]
    BadVersion,
    #[error("a frame length of 0 or over the limit")]
    BadFrameLength,
    #[error("frame data with no frame announced")]
    DataWithoutFrame,
    #[error("a new message inside a frame")]
    InsideFrame,
    #[error("more frame bytes than announced")]
    Overrun,
    #[error("a frame before the start message")]
    FrameBeforeStart,
}

/// The start message for checked parameters.
pub fn encode_start(params: &StreamParams) -> Vec<u8> {
    // StreamParams bounds every value below the field's width.
    let w = (params.width() as u16).to_be_bytes();
    let h = (params.height() as u16).to_be_bytes();
    let b = params.bitrate_kbps().to_be_bytes();
    vec![
        START,
        VERSION,
        CODEC_H264,
        w[0],
        w[1],
        h[0],
        h[1],
        params.fps() as u8,
        b[0],
        b[1],
        b[2],
        b[3],
    ]
}

/// The started message.
pub fn encode_started() -> Vec<u8> {
    vec![STARTED]
}

/// The stop message.
pub fn encode_stop(code: StopCode) -> Vec<u8> {
    vec![STOP, code.to_byte()]
}

/// The messages for one access unit, or none if it is empty or longer than
/// `max_frame_bytes` (the computer would close the channel for either).
pub fn encode_frame(frame: &Frame, max_frame_bytes: usize) -> Vec<Vec<u8>> {
    let bytes = frame.bytes();
    let Ok(len) = u32::try_from(bytes.len()) else {
        return Vec::new();
    };
    if bytes.is_empty() || bytes.len() > max_frame_bytes {
        return Vec::new();
    }
    let l = len.to_be_bytes();
    let mut out = vec![vec![FRAME, l[0], l[1], l[2], l[3]]];
    for piece in bytes.chunks(MAX_DATA_BYTES) {
        let mut m = Vec::with_capacity(piece.len() + 1);
        m.push(DATA);
        m.extend_from_slice(piece);
        out.push(m);
    }
    out
}

fn kind_of(message: &[u8]) -> Result<u8, CameraWireError> {
    let Some(&kind) = message.first() else {
        return Err(CameraWireError::Empty);
    };
    if message.len() > MAX_CAMERA_MESSAGE_BYTES {
        return Err(CameraWireError::TooLarge);
    }
    Ok(kind)
}

fn exact(message: &[u8], len: usize) -> Result<(), CameraWireError> {
    if message.len() == len {
        Ok(())
    } else {
        Err(CameraWireError::BadLength)
    }
}

/// Reads one message from the phone's side of the channel. Stateless.
pub fn read_from_computer(message: &[u8]) -> Result<FromComputer, CameraWireError> {
    match kind_of(message)? {
        STARTED => exact(message, 1).map(|()| FromComputer::Started),
        STOP => exact(message, 2).map(|()| FromComputer::Stop(StopCode::from_byte(message[1]))),
        START | FRAME | DATA => Err(CameraWireError::WrongSide),
        _ => Err(CameraWireError::UnknownKind),
    }
}

struct Partial {
    expected: usize,
    bytes: Vec<u8>,
}

/// The computer's end of one `camera` channel: puts frames back together.
pub struct CameraReader {
    max_frame_bytes: usize,
    /// A start message was read: frames may follow.
    started: bool,
    partial: Option<Partial>,
}

impl std::fmt::Debug for CameraReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraReader")
            .field("arriving", &self.partial.is_some())
            .finish()
    }
}

impl CameraReader {
    /// `max_frame_bytes` is the watchdog's (`WatchdogConfig::max_frame_bytes`).
    pub fn new(max_frame_bytes: usize) -> Self {
        Self {
            max_frame_bytes,
            started: false,
            partial: None,
        }
    }

    /// Reads one message from the phone. An error means: close the channel.
    /// It also drops a half frame.
    pub fn read(&mut self, message: &[u8]) -> Result<FromPhone, CameraWireError> {
        let read = self.read_inner(message);
        if read.is_err() {
            self.partial = None;
        }
        read
    }

    fn read_inner(&mut self, message: &[u8]) -> Result<FromPhone, CameraWireError> {
        let kind = kind_of(message)?;
        if kind != DATA && self.partial.is_some() {
            return Err(CameraWireError::InsideFrame);
        }
        match kind {
            START => {
                exact(message, 12)?;
                if message[1] != VERSION {
                    return Err(CameraWireError::BadVersion);
                }
                self.started = true;
                Ok(FromPhone::Start(StartRequest {
                    codec: message[2],
                    width: u16::from_be_bytes([message[3], message[4]]),
                    height: u16::from_be_bytes([message[5], message[6]]),
                    fps: message[7],
                    bitrate_kbps: u32::from_be_bytes([
                        message[8],
                        message[9],
                        message[10],
                        message[11],
                    ]),
                }))
            }
            STOP => exact(message, 2).map(|()| FromPhone::Stop(StopCode::from_byte(message[1]))),
            FRAME => {
                if !self.started {
                    return Err(CameraWireError::FrameBeforeStart);
                }
                exact(message, 5)?;
                let len = u32::from_be_bytes([message[1], message[2], message[3], message[4]]);
                let len = usize::try_from(len).map_err(|_| CameraWireError::BadFrameLength)?;
                if len == 0 || len > self.max_frame_bytes {
                    return Err(CameraWireError::BadFrameLength);
                }
                self.partial = Some(Partial {
                    expected: len,
                    // Grown as bytes arrive: a length alone reserves nothing.
                    bytes: Vec::new(),
                });
                Ok(FromPhone::Nothing)
            }
            DATA => {
                let Some(partial) = &mut self.partial else {
                    return Err(CameraWireError::DataWithoutFrame);
                };
                let body = &message[1..];
                if body.is_empty() {
                    return Err(CameraWireError::BadLength);
                }
                if partial.bytes.len() + body.len() > partial.expected {
                    return Err(CameraWireError::Overrun);
                }
                partial.bytes.extend_from_slice(body);
                if partial.bytes.len() < partial.expected {
                    return Ok(FromPhone::Nothing);
                }
                let whole = self.partial.take().map(|p| p.bytes).unwrap_or_default();
                Ok(FromPhone::Frame(Frame::new(whole)))
            }
            STARTED => Err(CameraWireError::WrongSide),
            _ => Err(CameraWireError::UnknownKind),
        }
    }

    /// The channel or the session is gone: drop a half frame and wait for a
    /// new start.
    pub fn reset(&mut self) {
        self.started = false;
        self.partial = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_link::WatchdogConfig;

    const MAX: usize = 4 * 1024 * 1024;

    fn params() -> StreamParams {
        StreamParams::new("h264", 1280, 720, 30, 4000).unwrap()
    }

    /// A reader that has read a start message, so frames may follow.
    fn started() -> CameraReader {
        let mut r = CameraReader::new(MAX);
        assert!(matches!(
            r.read(&encode_start(&params())),
            Ok(FromPhone::Start(_))
        ));
        r
    }

    fn deliver(reader: &mut CameraReader, messages: &[Vec<u8>]) -> FromPhone {
        let mut last = FromPhone::Nothing;
        for (n, m) in messages.iter().enumerate() {
            last = reader.read(m).unwrap();
            if n + 1 < messages.len() {
                assert_eq!(last, FromPhone::Nothing, "message {n}");
            }
        }
        last
    }

    #[test]
    fn the_wire_shape_is_fixed() {
        assert_eq!(
            encode_start(&params()),
            [1, 1, 1, 0x05, 0x00, 0x02, 0xd0, 30, 0, 0, 0x0f, 0xa0]
        );
        assert_eq!(encode_started(), [2]);
        assert_eq!(encode_stop(StopCode::Stopped), [3, 1]);
        let m = encode_frame(&Frame::new(vec![0, 0, 0, 1, 0x65]), MAX);
        assert_eq!(m, vec![vec![4, 0, 0, 0, 5], vec![5, 0, 0, 0, 1, 0x65]]);
    }

    #[test]
    fn start_carries_the_parameters_and_they_are_checked_again() {
        let mut r = CameraReader::new(MAX);
        let FromPhone::Start(req) = r.read(&encode_start(&params())).unwrap() else {
            panic!("not a start");
        };
        assert_eq!(req.params(), Ok(params()));
        let odd = StartRequest { width: 1281, ..req };
        assert_eq!(odd.params(), Err(ParamError::Odd));
        let vp8 = StartRequest { codec: 2, ..req };
        assert_eq!(vp8.params(), Err(ParamError::Codec));
        let zero = StartRequest { fps: 0, ..req };
        assert_eq!(zero.params(), Err(ParamError::Fps));
        let huge = StartRequest {
            bitrate_kbps: u32::MAX,
            ..req
        };
        assert_eq!(huge.params(), Err(ParamError::Bitrate));
    }

    #[test]
    fn frames_of_every_size_arrive_whole() {
        for len in [
            1,
            MAX_DATA_BYTES,
            MAX_DATA_BYTES + 1,
            3 * MAX_DATA_BYTES + 7,
            MAX,
        ] {
            let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let messages = encode_frame(&Frame::new(bytes.clone()), MAX);
            assert!(messages.iter().all(|m| m.len() <= MAX_CAMERA_MESSAGE_BYTES));
            let mut r = started();
            assert_eq!(
                deliver(&mut r, &messages),
                FromPhone::Frame(Frame::new(bytes))
            );
        }
        assert!(encode_frame(&Frame::new(Vec::new()), MAX).is_empty());
        assert!(encode_frame(&Frame::new(vec![0; MAX + 1]), MAX).is_empty());
        assert_eq!(WatchdogConfig::default().max_frame_bytes, MAX);
    }

    #[test]
    fn hostile_messages_close_the_channel() {
        let start = encode_start(&params());
        let mut bad_version = start.clone();
        bad_version[1] = 2;
        let over = (MAX as u32 + 1).to_be_bytes();
        let cases: Vec<(Vec<u8>, CameraWireError)> = vec![
            (vec![], CameraWireError::Empty),
            (vec![0x09], CameraWireError::UnknownKind),
            (vec![0x00, 0], CameraWireError::UnknownKind),
            (vec![STARTED], CameraWireError::WrongSide),
            (start[..11].to_vec(), CameraWireError::BadLength),
            (
                [start.clone(), vec![0]].concat(),
                CameraWireError::BadLength,
            ),
            (bad_version, CameraWireError::BadVersion),
            (vec![STOP], CameraWireError::BadLength),
            (vec![STOP, 1, 1], CameraWireError::BadLength),
            (vec![FRAME, 0, 0, 0, 0], CameraWireError::BadFrameLength),
            (
                vec![FRAME, over[0], over[1], over[2], over[3]],
                CameraWireError::BadFrameLength,
            ),
            (
                vec![FRAME, 0xff, 0xff, 0xff, 0xff],
                CameraWireError::BadFrameLength,
            ),
            (vec![FRAME, 0, 0, 1], CameraWireError::BadLength),
            (vec![DATA, 1], CameraWireError::DataWithoutFrame),
            (
                vec![DATA; MAX_CAMERA_MESSAGE_BYTES + 1],
                CameraWireError::TooLarge,
            ),
        ];
        for (m, e) in cases {
            assert_eq!(started().read(&m), Err(e), "{:?}", &m[..m.len().min(8)]);
        }
        // Inside a frame: too many bytes, an empty data message, anything else.
        for (m, e) in [
            (vec![DATA, 1, 2, 3], CameraWireError::Overrun),
            (vec![DATA], CameraWireError::BadLength),
            (vec![FRAME, 0, 0, 0, 2], CameraWireError::InsideFrame),
            (encode_stop(StopCode::Stopped), CameraWireError::InsideFrame),
            (start.clone(), CameraWireError::InsideFrame),
        ] {
            let mut r = started();
            assert_eq!(r.read(&[FRAME, 0, 0, 0, 2]), Ok(FromPhone::Nothing));
            assert_eq!(r.read(&m), Err(e));
            // The half frame is gone.
            assert_eq!(r.read(&[DATA, 1]), Err(CameraWireError::DataWithoutFrame));
        }
        // The phone reads only what the computer sends.
        for m in [start, vec![FRAME, 0, 0, 0, 1], vec![DATA, 1]] {
            assert_eq!(read_from_computer(&m), Err(CameraWireError::WrongSide));
        }
        assert_eq!(read_from_computer(&[]), Err(CameraWireError::Empty));
        assert_eq!(
            read_from_computer(&[STARTED, 0]),
            Err(CameraWireError::BadLength)
        );
    }

    #[test]
    fn a_stop_is_obeyed_whatever_its_code() {
        for b in 0..=255u8 {
            assert!(matches!(
                read_from_computer(&[STOP, b]),
                Ok(FromComputer::Stop(_))
            ));
            assert!(matches!(started().read(&[STOP, b]), Ok(FromPhone::Stop(_))));
        }
        assert_eq!(StopCode::from_byte(200), StopCode::Other);
        for code in [
            StopCode::Other,
            StopCode::Stopped,
            StopCode::Revoked,
            StopCode::Stalled,
            StopCode::Misbehaving,
            StopCode::DeviceFailed,
            StopCode::BadParams,
            StopCode::NotAllowed,
        ] {
            assert_eq!(
                read_from_computer(&encode_stop(code)),
                Ok(FromComputer::Stop(code))
            );
        }
    }

    #[test]
    fn a_reset_drops_a_half_frame() {
        let mut r = started();
        let messages = encode_frame(&Frame::new(vec![7; MAX_DATA_BYTES + 3]), MAX);
        assert_eq!(r.read(&messages[0]), Ok(FromPhone::Nothing));
        assert_eq!(r.read(&messages[1]), Ok(FromPhone::Nothing));
        r.reset();
        assert_eq!(r.read(&messages[2]), Err(CameraWireError::DataWithoutFrame));
        assert!(!format!("{r:?}").contains('7'));
    }

    #[test]
    fn frames_before_start_close_the_channel() {
        let mut r = CameraReader::new(MAX);
        assert_eq!(
            r.read(&[FRAME, 0, 0, 0, 1]),
            Err(CameraWireError::FrameBeforeStart)
        );
        assert_eq!(r.read(&[DATA, 1]), Err(CameraWireError::DataWithoutFrame));
        assert!(matches!(
            r.read(&encode_start(&params())),
            Ok(FromPhone::Start(_))
        ));
        assert_eq!(r.read(&[FRAME, 0, 0, 0, 1]), Ok(FromPhone::Nothing));
        assert_eq!(
            r.read(&[DATA, 9]),
            Ok(FromPhone::Frame(Frame::new(vec![9])))
        );
        r.reset();
        assert_eq!(
            r.read(&[FRAME, 0, 0, 0, 1]),
            Err(CameraWireError::FrameBeforeStart)
        );
    }

    /// The format is frozen: an incompatible change is a new ability name
    /// (`docs/architecture.md`, "Ability data channels"), never a new kind,
    /// because an old reader closes the channel on a kind it does not know.
    #[test]
    fn the_kinds_are_exactly_the_frozen_set() {
        for b in 0..=255u8 {
            let unknown = started().read(&[b]) == Err(CameraWireError::UnknownKind);
            assert_eq!(
                unknown,
                ![START, STARTED, STOP, FRAME, DATA].contains(&b),
                "kind {b:#04x}: kinds are frozen; a new format needs a new ability name"
            );
            let unknown = read_from_computer(&[b]) == Err(CameraWireError::UnknownKind);
            assert_eq!(
                unknown,
                ![START, STARTED, STOP, FRAME, DATA].contains(&b),
                "kind {b:#04x}"
            );
        }
    }
}
