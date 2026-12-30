//! The Apple receiver with the window's side of the gate: a test AirPlay
//! device (not an iPhone) pairs over loopback with Allow and the code shown
//! in [`AppleScreen`], and its H.264 frames, decoded by GStreamer, reach the
//! frame slot the window paints.

use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_airplay_rx::test_client::TestDevice;

use super::*;

fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An `avcC` record and `count` access units (4-byte length prefixes) of a
/// 320x240 test picture (8-bit 4:2:0: see the pipeline's `airplay_receive`
/// test), as an iPhone sends them.
fn encoded(count: u32) -> (Vec<u8>, Vec<Vec<u8>>) {
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers={count} ! video/x-raw,format=I420,width=320,height=240,framerate=30/1 \
         ! x264enc tune=zerolatency key-int-max=10 ! h264parse \
         ! video/x-h264,stream-format=avc,alignment=au ! appsink name=out sync=false"
    ))
    .expect("x264enc, videotestsrc and h264parse are installed")
    .downcast::<gst::Pipeline>()
    .unwrap();
    let sink = pipeline
        .by_name("out")
        .unwrap()
        .downcast::<gstreamer_app::AppSink>()
        .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut avcc = Vec::new();
    let mut units = Vec::new();
    while let Ok(sample) = sink.pull_sample() {
        if avcc.is_empty() {
            let caps = sample.caps().unwrap().structure(0).unwrap().to_owned();
            let cd = caps.get::<gst::Buffer>("codec_data").unwrap();
            avcc = cd.map_readable().unwrap().as_slice().to_vec();
        }
        let map = sample.buffer().unwrap().map_readable().unwrap();
        units.push(map.as_slice().to_vec());
    }
    pipeline.set_state(gst::State::Null).unwrap();
    (avcc, units)
}

fn start(dir: &Path, screen: &AppleScreen, openplay: Option<OpenPlaySide>) -> AppleReceiver {
    AppleReceiver::start(
        Options {
            name: "Board",
            data_dir: dir,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            advertise: false,
        },
        screen.clone(),
        openplay,
    )
    .unwrap()
}

#[test]
fn a_cast_passes_allow_and_the_code_and_its_frames_reach_the_window() {
    openplay_pipeline::init().unwrap();
    let (avcc, units) = encoded(30);
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let receiver = start(dir.path(), &screen, None);
    let addr = receiver.addr;
    let server_pk = load_identity(dir.path()).unwrap().public();

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let mut dev = TestDevice::connect(addr, 1).await.unwrap();
        // Unknown device: an empty reply, then it asks for a code.
        assert_eq!(dev.verify(&server_pk).await.unwrap(), None);
        assert!(screen.view().ask.is_none(), "a prompt before pin-start");
        assert_eq!(dev.pin_start().await.unwrap(), 200);
        let ask = wait_for("the prompt", || screen.view().ask);
        assert_eq!(ask.remembered_name, None);
        assert!(screen.view().code.is_none(), "a code before Allow");
        // A second device meanwhile is busy, and leaves the prompt alone.
        let mut other = TestDevice::connect(addr, 2).await.unwrap();
        assert_eq!(other.pin_start().await.unwrap(), 409);
        drop(other);
        screen.decide(ask.id, true);
        let (ticket, code) = wait_for("the code", || screen.view().code);
        assert_ne!(ticket, ask.id, "a code with the prompt's id");
        assert!(dev.pair(&code).await.unwrap(), "the right code paired");
        assert!(screen.view().code.is_none(), "the code stayed up");
        // Nothing on screen between the code and SETUP, but the device is
        // on its way in: an OpenPlay sender must still get Busy.
        assert!(screen.busy(), "not busy between the code and SETUP");
        let secret = dev.verify(&server_pk).await.unwrap().expect("verified");
        let mut mirror = dev.start_mirror(&secret, "Test Phone").await.unwrap();
        assert_eq!(screen.view().casting.as_deref(), Some("Test Phone"));
        mirror.codec(&avcc, 320.0, 240.0, 1).await.unwrap();
        for (i, u) in units.iter().enumerate() {
            mirror.frame(u, 2 + i as u64).await.unwrap();
        }
        let frame = wait_for("a decoded frame in the window's slot", || {
            screen.frame.lock().unwrap().frame.clone()
        });
        assert_eq!((frame.width, frame.height), (320, 240));
        assert_eq!(frame.rgba.len(), 320 * 240 * 4);

        // Remembered now: the next cast still asks Allow, but no code.
        drop(mirror);
        drop(dev);
        wait_for("the cast to end", || {
            screen.view().casting.is_none().then_some(())
        });
        let mut dev = TestDevice::connect(addr, 1).await.unwrap();
        let verify = tokio::spawn(async move {
            let r = dev.verify(&server_pk).await.unwrap();
            (dev, r)
        });
        let ask = wait_for("the prompt for a remembered device", || screen.view().ask);
        assert_eq!(ask.remembered_name.as_deref(), Some("Test Phone"));
        screen.decide(ask.id, false);
        let (_dev, r) = verify.await.unwrap();
        assert_eq!(r, None, "Deny let a remembered device in");
        assert!(
            screen.view().code.is_none(),
            "a remembered device got a code"
        );
    });
    drop(receiver);
    assert_eq!(screen.view(), AppleView::default());
}

fn admission(screen: &AppleScreen, openplay: Option<OpenPlaySide>, dir: &Path) -> AppleAdmission {
    AppleAdmission {
        screen: screen.clone(),
        openplay,
        remembered: remembered_store(dir),
        epoch: screen.epoch(),
    }
}

fn ask(ticket: u64) -> Ask {
    Ask {
        ticket,
        peer: "192.0.2.7".into(),
        remembered_name: None,
    }
}

#[test]
fn an_openplay_prompt_or_tile_refuses_an_apple_device() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let side = OpenPlaySide {
        status: Arc::new(Mutex::new(Status::ShowingCode {
            sender_name: "Alice".into(),
            code: "123456".into(),
            connection: openplay_signaling::ConnectionId::for_test(1),
            via_relay: false,
        })),
        tiles: SharedTiles::default(),
        pending: Default::default(),
    };
    let a = admission(&screen, Some(side.clone()), dir.path());
    let (tx, mut rx) = oneshot::channel();
    a.ask(ask(1), tx);
    assert!(screen.view().ask.is_none());
    assert!(rx.try_recv().is_err(), "refused means the reply is dropped");

    *side.status.lock().unwrap() = Status::Waiting;
    side.tiles.lock().unwrap().push(crate::net::Tile {
        id: openplay_signaling::ConnectionId::for_test(2),
        sender_name: "Bob".into(),
        connected: true,
        frame: SharedFrame::default(),
        counters: None,
        audio_only: false,
        audio: None,
        files_only: false,
    });
    let (tx, _rx) = oneshot::channel();
    a.ask(ask(2), tx);
    assert!(screen.view().ask.is_none(), "an Apple prompt over a cast");

    side.tiles.lock().unwrap().clear();
    // Consent review 1: a remembered sender Allowed and waiting for its
    // proof: the status says Waiting and there is no tile, but it is pending.
    side.pending.store(true, Ordering::SeqCst);
    let (tx, _rx) = oneshot::channel();
    a.ask(ask(3), tx);
    assert!(
        screen.view().ask.is_none(),
        "an Apple prompt over a pending sender"
    );
    side.pending.store(false, Ordering::SeqCst);

    let (tx, _rx) = oneshot::channel();
    a.ask(ask(3), tx);
    assert!(screen.view().ask.is_some());
    assert!(screen.busy());
}

#[test]
fn clear_takes_down_only_its_own_ticket_and_drop_is_deny() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let a = admission(&screen, None, dir.path());
    let (tx, mut rx) = oneshot::channel();
    a.ask(ask(1), tx);
    // Another ticket's prompt is refused while this one is up.
    let (tx2, mut rx2) = oneshot::channel();
    a.ask(ask(2), tx2);
    assert!(rx2.try_recv().is_err());
    a.clear(2);
    let shown = screen.view().ask.expect("ticket 1's prompt is up").id;
    // An answer for another prompt goes nowhere.
    screen.decide(shown + 1, true);
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    a.clear(1);
    assert!(screen.view().ask.is_none());
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));

    a.show_code(4, "0042");
    a.clear(5);
    assert_eq!(screen.view().code.map(|(_, c)| c).as_deref(), Some("0042"));
    a.clear(4);
    assert!(!screen.busy());
}

#[test]
fn a_stopped_receivers_tasks_cannot_raise_anything() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let a = admission(&screen, None, dir.path());
    let (tx, _rx) = oneshot::channel();
    a.ask(ask(1), tx);
    let before = screen.view().ask.unwrap().id;
    screen.reset();
    let (tx, _rx) = oneshot::channel();
    a.ask(ask(1), tx);
    a.show_code(1, "1234");
    a.cast_started(1, "Phone");
    assert_eq!(screen.view(), AppleView::default());
    // The next receiver's tickets start at 1 again; the prompt's id does
    // not, so a tap meant for the old prompt cannot answer the new one.
    let b = admission(&screen, None, dir.path());
    let (tx, _rx) = oneshot::channel();
    b.ask(ask(1), tx);
    assert_ne!(screen.view().ask.unwrap().id, before);
    // Consent review 4: the old receiver's connection 1 closing late must
    // not take down the new receiver's prompt for its own ticket 1.
    a.clear(1);
    assert!(
        screen.view().ask.is_some(),
        "an old clear took the new prompt"
    );
    a.remember(&[1; 32], "Old");
    assert_eq!(b.remembered(&[1; 32]), None, "an old receiver remembered");
}

/// Consent review 3: a device that is casting cannot raise a prompt, and
/// a cast ends only for the ticket that started it.
#[test]
fn a_casting_device_raises_no_prompt_and_only_its_ticket_ends_the_cast() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let a = admission(&screen, None, dir.path());
    a.cast_started(7, "Phone");
    let (tx, mut rx) = oneshot::channel();
    a.ask(ask(7), tx);
    assert!(screen.view().ask.is_none(), "a prompt over a cast");
    assert!(rx.try_recv().is_err());
    a.cast_ended(8);
    assert_eq!(screen.view().casting.as_deref(), Some("Phone"));
    a.cast_ended(7);
    assert!(!screen.busy());
}

/// Consent review 2: the gate held (Allow given, pairing on its way to
/// SETUP) makes the screen busy with nothing shown.
#[test]
fn a_held_gate_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let gate = Gate::new(Arc::new(admission(&screen, None, dir.path())));
    screen.lock().gate = Some(gate.clone());
    assert!(!screen.busy());
    assert!(gate.claim(1));
    assert!(screen.busy());
    gate.release(1);
    assert!(!screen.busy());
}

#[test]
fn remembered_devices_and_the_key_are_owner_only_and_can_be_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let screen = AppleScreen::default();
    let a = admission(&screen, None, dir.path());
    let key = [7u8; 32];
    assert_eq!(a.remembered(&key), None);
    a.remember(&key, "Phone");
    assert_eq!(a.remembered(&key).as_deref(), Some("Phone"));
    let first = load_identity(dir.path()).unwrap().public();
    assert_eq!(
        load_identity(dir.path()).unwrap().public(),
        first,
        "a new key each start"
    );
    #[cfg(unix)]
    for file in [REMEMBERED_FILE, IDENTITY_FILE] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(file))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
    let store = remembered_store(dir.path());
    assert_eq!(store.count(), 1);
    store.forget_all().unwrap();
    assert_eq!(a.remembered(&key), None);
    // Forgetting devices keeps the receiver's own key.
    assert_eq!(load_identity(dir.path()).unwrap().public(), first);
}
