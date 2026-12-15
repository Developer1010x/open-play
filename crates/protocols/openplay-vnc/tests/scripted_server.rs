//! Tier 1/2: the viewer against a scripted RFB server in the same process.
//!
//! The server side is written by hand from RFC 6143 (not with the engine's
//! code), so these tests would catch the engine and this crate agreeing on a
//! wrong reading of the protocol only to the extent the author read the RFC
//! correctly. They are not a substitute for a real server (see the design note).

use std::time::Duration;

use openplay_vnc::{Auth, Error, Frame, Limits, Options, Viewer};
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream};

const RAW: i32 = 0;
const COPY_RECT: i32 = 1;
const DESKTOP_SIZE: i32 = -223;

/// Expected VNC Auth response for password "pw" and the challenge 00..0f,
/// computed with `openssl enc -des-ecb -K 0EEE000000000000 -nopad`
/// (the key is the password with each byte's bits reversed, RFC 6143 7.2.2).
const CHALLENGE: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const RESPONSE_PW: [u8; 16] = [
    0x85, 0x86, 0x00, 0xd9, 0xaf, 0x14, 0x3c, 0x9e, 0x65, 0x41, 0xd3, 0xdd, 0x92, 0xa8, 0x35, 0xd0,
];

#[derive(Clone, Copy)]
enum Sec {
    None,
    VncAuth,
}

struct Srv {
    s: DuplexStream,
    /// First byte of every client message after the handshake.
    seen: Vec<u8>,
    /// For each FramebufferUpdateRequest, its incremental flag.
    requests: Vec<u8>,
}

async fn t<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(10), f)
        .await
        .expect("test step timed out")
}

fn rgbx(r: u8, g: u8, b: u8) -> [u8; 4] {
    [r, g, b, 0]
}

impl Srv {
    async fn u8(&mut self) -> u8 {
        self.s.read_u8().await.unwrap()
    }

    async fn skip(&mut self, n: usize) -> Vec<u8> {
        let mut v = vec![0; n];
        self.s.read_exact(&mut v).await.unwrap();
        v
    }

    /// Everything up to and including ServerInit, but not the client's
    /// messages that follow it.
    async fn open(&mut self, version: &[u8; 12], sec: Sec, w: u16, h: u16, name: &[u8]) {
        self.s.write_all(version).await.unwrap();
        let _client_version = self.skip(12).await;
        let v33 = version == b"RFB 003.003\n";
        match sec {
            Sec::None => {
                if v33 {
                    self.s.write_u32(1).await.unwrap();
                } else {
                    self.s.write_all(&[1, 1]).await.unwrap();
                    assert_eq!(self.u8().await, 1, "client must choose None");
                    if version == b"RFB 003.008\n" {
                        self.s.write_u32(0).await.unwrap();
                    }
                }
            }
            Sec::VncAuth => {
                if v33 {
                    self.s.write_u32(2).await.unwrap();
                } else {
                    self.s.write_all(&[1, 2]).await.unwrap();
                    assert_eq!(self.u8().await, 2, "client must choose VNC Auth");
                }
                // A client that refuses VNC Auth hangs up before reading these.
                if self.s.write_all(&CHALLENGE).await.is_err() {
                    return;
                }
                let mut got = vec![0; 16];
                if self.s.read_exact(&mut got).await.is_err() {
                    return;
                }
                if got == RESPONSE_PW {
                    self.s.write_u32(0).await.unwrap();
                } else {
                    self.s.write_u32(1).await.unwrap();
                    if version == b"RFB 003.008\n" {
                        let reason = b"bad password";
                        self.s.write_u32(reason.len() as u32).await.unwrap();
                        self.s.write_all(reason).await.unwrap();
                    }
                    return;
                }
            }
        }
        let _shared = self.u8().await;
        self.s.write_u16(w).await.unwrap();
        self.s.write_u16(h).await.unwrap();
        // Server's own format: 32 bpp, big-endian BGR. The client must override it.
        self.s
            .write_all(&[32, 24, 1, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
            .await
            .unwrap();
        self.s.write_u32(name.len() as u32).await.unwrap();
        self.s.write_all(name).await.unwrap();
    }

    /// Reads one client message and records it.
    async fn client_msg(&mut self) -> u8 {
        let ty = self.u8().await;
        self.seen.push(ty);
        match ty {
            0 => {
                let b = self.skip(19).await;
                // 3 padding, then the pixel format.
                let pf = &b[3..19];
                assert_eq!(pf[0], 32, "bits per pixel");
                assert_eq!(pf[2], 0, "little-endian");
                assert_eq!(pf[3], 1, "true colour");
                assert_eq!(&pf[4..10], &[0, 255, 0, 255, 0, 255], "channel max");
                assert_eq!(&pf[10..13], &[0, 8, 16], "RGBA shifts");
            }
            2 => {
                let b = self.skip(3).await;
                let n = u16::from_be_bytes([b[1], b[2]]) as usize;
                let list = self.skip(n * 4).await;
                let encs: Vec<i32> = list
                    .chunks(4)
                    .map(|c| i32::from_be_bytes(c.try_into().unwrap()))
                    .collect();
                for e in &encs {
                    assert!(
                        [RAW, COPY_RECT, DESKTOP_SIZE].contains(e),
                        "asked for an encoding this slice does not decode: {e}"
                    );
                }
                assert!(encs.contains(&RAW) && encs.contains(&COPY_RECT));
            }
            3 => {
                let b = self.skip(9).await;
                self.requests.push(b[0]);
            }
            other => panic!("a view-only client sent message type {other}"),
        }
        ty
    }

    /// Reads the three setup messages the engine sends after ServerInit, and
    /// the first (non-incremental) update request.
    async fn setup(&mut self) {
        let mut have_request = false;
        while !have_request {
            have_request = self.client_msg().await == 3;
        }
        assert_eq!(self.requests, vec![0], "first request is a full one");
    }

    async fn rect(&mut self, x: u16, y: u16, w: u16, h: u16, enc: i32) {
        for v in [x, y, w, h] {
            self.s.write_u16(v).await.unwrap();
        }
        self.s.write_i32(enc).await.unwrap();
    }

    async fn update_header(&mut self, rects: u16) {
        self.s.write_all(&[0, 0]).await.unwrap();
        self.s.write_u16(rects).await.unwrap();
    }

    async fn raw_rect(&mut self, x: u16, y: u16, w: u16, h: u16, px: &[[u8; 4]]) {
        self.rect(x, y, w, h, RAW).await;
        for p in px {
            self.s.write_all(p).await.unwrap();
        }
    }

    async fn copy_rect(&mut self, dx: u16, dy: u16, w: u16, h: u16, sx: u16, sy: u16) {
        self.rect(dx, dy, w, h, COPY_RECT).await;
        self.s.write_u16(sx).await.unwrap();
        self.s.write_u16(sy).await.unwrap();
    }

    /// A full-frame update of w*h pixels where pixel i has red = i.
    async fn numbered(&mut self, w: u16, h: u16) {
        let px: Vec<[u8; 4]> = (0..u32::from(w) * u32::from(h))
            .map(|i| rgbx(i as u8, 0, 0))
            .collect();
        self.update_header(1).await;
        self.raw_rect(0, 0, w, h, &px).await;
    }
}

async fn start_with(
    version: &[u8; 12],
    sec: Sec,
    w: u16,
    h: u16,
    name: &[u8],
    options: Options,
) -> (Result<Viewer, Error>, Srv) {
    let (c, s) = duplex(1 << 20);
    let mut srv = Srv {
        s,
        seen: vec![],
        requests: vec![],
    };
    let (viewer, ()) = t(async {
        tokio::join!(
            Viewer::connect(c, options),
            srv.open(version, sec, w, h, name)
        )
    })
    .await;
    (viewer, srv)
}

const V38: &[u8; 12] = b"RFB 003.008\n";

/// Connects over a good 3.8 / None handshake and consumes the setup messages.
async fn start(w: u16, h: u16) -> (Viewer, Srv) {
    let (viewer, mut srv) = start_with(V38, Sec::None, w, h, b"test", Options::default()).await;
    t(srv.setup()).await;
    (viewer.expect("connect"), srv)
}

async fn update(v: &mut Viewer) -> openplay_vnc::Update {
    t(v.next_update()).await.expect("update")
}

fn red(f: &Frame) -> Vec<u8> {
    f.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
}

#[tokio::test]
async fn handshake_none_in_all_three_versions() {
    for version in [b"RFB 003.003\n", b"RFB 003.007\n", b"RFB 003.008\n"] {
        let (viewer, mut srv) =
            start_with(version, Sec::None, 8, 6, b"box", Options::default()).await;
        t(srv.setup()).await;
        let viewer = viewer.expect("connect");
        assert_eq!(viewer.server_name(), "box");
        assert!(!viewer.password_used(), "None security sends no password");
        assert_eq!((viewer.frame().width, viewer.frame().height), (8, 6));
        assert_eq!(viewer.frame().sequence, 0);
    }
}

#[tokio::test]
async fn raw_update_fills_the_frame_and_bumps_the_sequence() {
    let (mut viewer, mut srv) = start(4, 2).await;
    srv.update_header(1).await;
    srv.raw_rect(1, 0, 2, 1, &[rgbx(10, 20, 30), rgbx(40, 50, 60)])
        .await;
    let u = update(&mut viewer).await;
    assert_eq!(u.sequence, 1);
    assert!(!u.resized);
    assert_eq!(
        (u.region.x, u.region.y, u.region.width, u.region.height),
        (1, 0, 2, 1)
    );
    let f = viewer.frame();
    assert_eq!(f.sequence, 1);
    assert_eq!(&f.rgba[4..12], &[10, 20, 30, 255, 40, 50, 60, 255]);
    assert_eq!(
        &f.rgba[0..4],
        &[0, 0, 0, 255],
        "untouched pixel stays black"
    );

    // A second update bumps again.
    srv.update_header(1).await;
    srv.raw_rect(0, 1, 1, 1, &[rgbx(1, 2, 3)]).await;
    assert_eq!(update(&mut viewer).await.sequence, 2);
}

#[tokio::test]
async fn only_update_requests_are_ever_sent() {
    let (mut viewer, mut srv) = start(4, 2).await;
    for _ in 0..3 {
        srv.update_header(1).await;
        srv.raw_rect(0, 0, 1, 1, &[rgbx(1, 1, 1)]).await;
        update(&mut viewer).await;
        // Each update is answered by an incremental request.
        assert_eq!(t(srv.client_msg()).await, 3);
    }
    assert_eq!(srv.requests, vec![0, 1, 1, 1]);
    // Message types seen: SetPixelFormat, SetEncodings, FramebufferUpdateRequest.
    // No key (4), pointer (5) or clipboard (6) message; `client_msg` panics on those.
    assert!(srv.seen.iter().all(|t| [0u8, 2, 3].contains(t)));
}

#[tokio::test]
async fn vnc_auth_works_only_with_opt_in_and_the_right_password() {
    let opts = Options {
        auth: Auth::VncPassword("pw".into()),
        ..Options::default()
    };
    let (viewer, mut srv) = start_with(V38, Sec::VncAuth, 4, 4, b"locked", opts).await;
    t(srv.setup()).await;
    let viewer = viewer.expect("right password");
    assert_eq!(viewer.server_name(), "locked");
    assert!(viewer.password_used());
}

#[tokio::test]
async fn wrong_vnc_password_is_refused() {
    for version in [V38, b"RFB 003.007\n", b"RFB 003.003\n"] {
        let opts = Options {
            auth: Auth::VncPassword("nope".into()),
            ..Options::default()
        };
        let (viewer, _srv) = start_with(version, Sec::VncAuth, 4, 4, b"locked", opts).await;
        match viewer {
            Err(Error::AuthFailed(_)) => {}
            other => panic!("expected AuthFailed, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn vnc_auth_is_refused_unless_the_caller_opts_in() {
    // The server's password would match, but the default options never use one.
    let (viewer, mut srv) =
        start_with(V38, Sec::VncAuth, 4, 4, b"locked", Options::default()).await;
    assert!(matches!(viewer, Err(Error::AuthNotAllowed)), "{viewer:?}");
    // The client sent nothing of the response: the server's read ends at EOF.
    let mut buf = [0u8; 16];
    assert!(srv.s.read_exact(&mut buf).await.is_err());
}

#[tokio::test]
async fn copy_rect_moves_pixels() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.numbered(4, 4).await;
    update(&mut viewer).await;
    // Non-overlapping: the two left columns of the top two rows to the bottom right.
    srv.update_header(1).await;
    srv.copy_rect(2, 2, 2, 2, 0, 0).await;
    update(&mut viewer).await;
    assert_eq!(
        red(viewer.frame()),
        vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 12, 13, 4, 5]
    );
}

#[tokio::test]
async fn copy_rect_with_overlap_is_correct_in_both_directions() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.numbered(4, 4).await;
    update(&mut viewer).await;
    srv.update_header(1).await;
    srv.copy_rect(1, 1, 3, 3, 0, 0).await;
    update(&mut viewer).await;
    assert_eq!(
        red(viewer.frame()),
        vec![0, 1, 2, 3, 4, 0, 1, 2, 8, 4, 5, 6, 12, 8, 9, 10]
    );
    // Now back up and left: pixel (1,1) of the new picture is old (0,0) = 0.
    srv.update_header(1).await;
    srv.copy_rect(0, 0, 3, 3, 1, 1).await;
    update(&mut viewer).await;
    assert_eq!(
        red(viewer.frame()),
        vec![0, 1, 2, 3, 4, 5, 6, 2, 8, 9, 10, 6, 12, 8, 9, 10]
    );
}

#[tokio::test]
async fn copy_rect_with_a_source_outside_the_screen_is_an_error() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.numbered(4, 4).await;
    update(&mut viewer).await;
    let before = viewer.frame().clone();
    srv.update_header(1).await;
    srv.copy_rect(0, 0, 3, 3, 3, 3).await;
    let err = t(viewer.next_update()).await.unwrap_err();
    assert!(matches!(err, Error::Protocol(_)), "{err:?}");
    assert_eq!(viewer.frame(), &before, "nothing was half-copied");
}

#[tokio::test]
async fn desktop_size_resizes_the_frame() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.numbered(4, 4).await;
    update(&mut viewer).await;
    srv.update_header(1).await;
    srv.rect(0, 0, 6, 3, DESKTOP_SIZE).await;
    let u = update(&mut viewer).await;
    assert!(u.resized);
    assert_eq!((u.region.width, u.region.height), (6, 3));
    let f = viewer.frame();
    assert_eq!((f.width, f.height), (6, 3));
    assert_eq!(f.rgba.len(), 6 * 3 * 4);
    assert_eq!(f.sequence, 2, "the sequence keeps counting across a resize");
    // The request after a resize uses the new size, and a following raw rect
    // is checked against it.
    srv.update_header(1).await;
    srv.raw_rect(5, 2, 1, 1, &[rgbx(9, 9, 9)]).await;
    update(&mut viewer).await;
    assert_eq!(
        &viewer.frame().rgba[(2 * 6 + 5) * 4..][..4],
        &[9, 9, 9, 255]
    );
}

#[tokio::test]
async fn a_resize_beyond_the_limits_is_refused() {
    let opts = Options {
        limits: Limits {
            max_dimension: 16,
            max_pixels: 100,
            ..Limits::default()
        },
        ..Options::default()
    };
    let (viewer, mut srv) = start_with(V38, Sec::None, 8, 8, b"x", opts).await;
    t(srv.setup()).await;
    let mut viewer = viewer.unwrap();
    srv.update_header(1).await;
    srv.rect(0, 0, 12, 12, DESKTOP_SIZE).await; // 144 pixels > 100
    assert!(matches!(t(viewer.next_update()).await, Err(Error::BadSize)));
    assert_eq!((viewer.frame().width, viewer.frame().height), (8, 8));
}

#[tokio::test]
async fn a_rectangle_outside_the_screen_is_an_error_and_writes_nothing() {
    let (mut viewer, mut srv) = start(4, 4).await;
    let before = viewer.frame().clone();
    srv.update_header(1).await;
    // x + width = 5 > 4. The data is complete, so only the bounds check can stop it.
    srv.raw_rect(3, 0, 2, 1, &[rgbx(1, 1, 1), rgbx(2, 2, 2)])
        .await;
    let err = t(viewer.next_update()).await.unwrap_err();
    assert!(matches!(err, Error::Protocol(_)), "{err:?}");
    assert_eq!(viewer.frame(), &before);
    // u16 wraparound attempt.
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.update_header(1).await;
    srv.raw_rect(u16::MAX, u16::MAX, 2, 2, &[rgbx(0, 0, 0); 4])
        .await;
    assert!(t(viewer.next_update()).await.is_err());
}

#[tokio::test]
async fn an_oversize_framebuffer_is_refused_before_anything_is_allocated() {
    for (w, h) in [(60_000u16, 60_000u16), (8192, 8192), (0, 10), (10, 0)] {
        let (viewer, _srv) = start_with(V38, Sec::None, w, h, b"big", Options::default()).await;
        assert!(matches!(viewer, Err(Error::BadSize)), "{w}x{h}: {viewer:?}");
    }
    // Our own, lower limit.
    let opts = Options {
        limits: Limits {
            max_dimension: 100,
            ..Limits::default()
        },
        ..Options::default()
    };
    let (viewer, _srv) = start_with(V38, Sec::None, 640, 480, b"x", opts).await;
    assert!(matches!(viewer, Err(Error::BadSize)));
}

#[tokio::test]
async fn a_stream_cut_in_the_middle_of_an_update_is_an_error_not_a_panic() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.update_header(1).await;
    srv.rect(0, 0, 2, 2, RAW).await;
    srv.s.write_all(&[1, 2, 3, 4, 5]).await.unwrap(); // 5 of 16 bytes
    drop(srv);
    assert!(matches!(t(viewer.next_update()).await, Err(Error::Closed)));
    // And once it has ended, it stays ended.
    assert!(matches!(t(viewer.next_update()).await, Err(Error::Closed)));
}

#[tokio::test]
async fn streams_cut_during_the_handshake_are_errors() {
    for keep in [0usize, 5, 12] {
        let (c, mut s) = duplex(4096);
        s.write_all(&b"RFB 003.008\n"[..keep.min(12)])
            .await
            .unwrap();
        drop(s);
        assert!(t(Viewer::connect(c, Options::default())).await.is_err());
    }
    // Cut after the security types, and in the middle of ServerInit.
    for cut in 0..4 {
        let (c, s) = duplex(4096);
        let mut srv = Srv {
            s,
            seen: vec![],
            requests: vec![],
        };
        let server = async {
            srv.s.write_all(V38).await.unwrap();
            srv.skip(12).await;
            if cut >= 1 {
                srv.s.write_all(&[1, 1]).await.unwrap();
                srv.skip(1).await;
                srv.s.write_u32(0).await.unwrap();
                srv.skip(1).await;
            }
            if cut >= 2 {
                srv.s.write_all(&[0, 4, 0]).await.unwrap(); // half a width/height
            }
            if cut >= 3 {
                srv.s.write_all(&[4, 0, 32, 24]).await.unwrap(); // half a pixel format
            }
            drop(srv);
        };
        let (viewer, ()) =
            t(async { tokio::join!(Viewer::connect(c, Options::default()), server) }).await;
        assert!(viewer.is_err(), "cut {cut}");
    }
}

#[tokio::test]
async fn a_hostile_name_length_is_refused_without_allocating_it() {
    for len in [4097u32, 1 << 20, u32::MAX] {
        let (c, s) = duplex(4096);
        let mut srv = Srv {
            s,
            seen: vec![],
            requests: vec![],
        };
        let server = async {
            // Same as `open`, but the name length is a lie and no name follows.
            srv.s.write_all(V38).await.unwrap();
            srv.skip(12).await;
            srv.s.write_all(&[1, 1]).await.unwrap();
            srv.skip(1).await;
            srv.s.write_u32(0).await.unwrap();
            srv.skip(1).await;
            srv.s.write_u16(4).await.unwrap();
            srv.s.write_u16(4).await.unwrap();
            srv.s
                .write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
                .await
                .unwrap();
            srv.s.write_u32(len).await.unwrap();
            srv
        };
        let (viewer, _srv) =
            t(async { tokio::join!(Viewer::connect(c, Options::default()), server) }).await;
        assert!(
            matches!(viewer, Err(Error::Protocol(_))),
            "len {len}: {viewer:?}"
        );
    }
}

#[tokio::test]
async fn the_largest_name_the_engine_allows_is_cleaned_and_cut() {
    let mut name = b"ok\x1b[31m\xe2\x80\xaeevil".to_vec(); // ESC, then a bidi override
    name.resize(openplay_vnc::MAX_NAME_ENGINE_BYTES, b'a');
    let (viewer, mut srv) = start_with(V38, Sec::None, 4, 4, &name, Options::default()).await;
    t(srv.setup()).await;
    let viewer = viewer.expect("a name of exactly the engine's limit is accepted");
    let shown = viewer.server_name();
    assert_eq!(shown.chars().count(), openplay_vnc::MAX_NAME_CHARS);
    assert!(shown.starts_with("ok[31mevil"));
    assert!(!shown.chars().any(|c| c.is_control() || c == '\u{202E}'));
}

#[tokio::test]
async fn a_flood_of_rectangles_is_stopped() {
    let opts = Options {
        limits: Limits {
            max_rects_per_window: 5,
            rect_window: Duration::from_secs(3600),
            ..Limits::default()
        },
        ..Options::default()
    };
    let (viewer, mut srv) = start_with(V38, Sec::None, 4, 4, b"x", opts).await;
    t(srv.setup()).await;
    let mut viewer = viewer.unwrap();
    srv.update_header(20).await;
    for _ in 0..20 {
        srv.raw_rect(0, 0, 1, 1, &[rgbx(1, 1, 1)]).await;
    }
    let mut result = Ok(());
    for _ in 0..30 {
        match t(viewer.next_update()).await {
            Ok(_) => {}
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    assert!(
        matches!(result, Err(Error::TooManyRectangles)),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_clean_close_is_closed() {
    let (mut viewer, srv) = start(4, 4).await;
    drop(srv);
    assert!(matches!(t(viewer.next_update()).await, Err(Error::Closed)));
}

#[tokio::test]
async fn bell_and_clipboard_text_are_dropped_and_do_not_end_the_wait() {
    let (mut viewer, mut srv) = start(4, 4).await;
    srv.s.write_u8(2).await.unwrap(); // Bell
    srv.s.write_all(&[3, 0, 0, 0]).await.unwrap(); // ServerCutText header
    srv.s.write_u32(4).await.unwrap();
    srv.s.write_all(b"SECR").await.unwrap();
    srv.update_header(1).await;
    srv.raw_rect(0, 0, 1, 1, &[rgbx(7, 7, 7)]).await;
    let u = update(&mut viewer).await;
    assert_eq!(u.sequence, 1);
    assert_eq!(&viewer.frame().rgba[..4], &[7, 7, 7, 255]);
}

#[tokio::test]
async fn debug_output_has_no_pixels_names_or_passwords() {
    let opts = Options {
        auth: Auth::VncPassword("hunter2".into()),
        ..Options::default()
    };
    assert!(!format!("{opts:?} {:?}", opts.auth).contains("hunter2"));

    let (mut viewer, mut srv) = start(4, 1).await;
    // Marker values which would show up as decimal in a derived Debug of the bytes.
    srv.update_header(1).await;
    srv.raw_rect(
        0,
        0,
        4,
        1,
        &[
            rgbx(231, 232, 233),
            rgbx(234, 235, 236),
            rgbx(237, 238, 239),
            rgbx(240, 241, 242),
        ],
    )
    .await;
    let u = update(&mut viewer).await;
    let text = format!(
        "{viewer:?} {viewer:#?} {:?} {u:?} {:?} {:?}",
        viewer.frame(),
        Error::BadRectangle,
        Error::Closed
    );
    for marker in 231..=242 {
        assert!(
            !text.contains(&marker.to_string()),
            "pixel value {marker} leaked"
        );
    }
    assert!(text.contains("sequence"));
}
