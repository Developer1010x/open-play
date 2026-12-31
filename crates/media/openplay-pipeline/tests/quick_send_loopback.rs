//! Quick Send over a real data channel (card #96, transfer slice 2).
//!
//! Two `webrtcbin`s in one process, set up as in `data_channel_loopback.rs`:
//! a sound-only sender and the real `ReceiverPipeline`, with in-process
//! queues in place of signaling. The sender opens the `files` channel and a
//! real `Sender` and `Receiver` from `openplay-abilities` run over it.
//!
//! What the tests in `openplay-abilities` cannot show, and this does: the
//! frames of a transfer really cross SCTP whole and in order, the sender's
//! limit on unconfirmed bytes works against a real channel, and a channel
//! that closes mid-file is seen and cleaned up after.
//!
//! This is one process on one machine. It says nothing about two machines.
//!
//! Needs the `nice` plugin, and `sctpenc`/`sctpdec` from `gst-plugins-bad`.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    Channel, ChannelError, Flush, Limits, Outbox, QuickSend, Receiver, ReceiverEvent, SendPlan,
    Sender, SenderEvent, BLOCK_FRAME_TYPE, FILES_CHANNEL_LABEL,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use openplay_pipeline::{
    accept_data_channels, create_data_channel, DataChannel, DataChannelEvent, DataChannelEvents,
    OpenedChannel, ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, WebRtcEvent, WebRtcPeer,
    BASE_CHANNEL_LABEL,
};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::time::timeout;

/// Generous for a loaded CI runner, short enough that a hang fails the run.
const DEADLINE: Duration = Duration::from_secs(60);

const DEVICE: &str = "dev";

/// Two connected peers with an open `files` channel between them. The
/// pipelines and peers are held so the connection stays up.
struct Cast {
    sender_files: DataChannel,
    sender_events: DataChannelEvents,
    receiver_files: DataChannel,
    receiver_events: DataChannelEvents,
    sender: SoundSenderPipeline,
    receiver: ReceiverPipeline,
    /// Channels the sender opens later arrive here.
    incoming: mpsc::UnboundedReceiver<OpenedChannel>,
    _peers: (WebRtcPeer, WebRtcPeer),
    _held: Vec<OpenedChannel>,
}

async fn next_event(events: &mut DataChannelEvents, waiting_for: &str) -> DataChannelEvent {
    timeout(DEADLINE, events.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {waiting_for}"))
        .unwrap_or_else(|| panic!("event stream ended while waiting for {waiting_for}"))
}

/// Waits for `events` to report the channel closed; messages before it are
/// skipped.
async fn closed(events: &mut DataChannelEvents, waiting_for: &str) {
    while next_event(events, waiting_for).await != DataChannelEvent::Closed {}
}

async fn connect() -> Cast {
    gst::init().expect("GStreamer init");
    for element in ["nicesrc", "sctpenc", "sctpdec"] {
        assert!(
            gst::ElementFactory::find(element).is_some(),
            "the `{element}` GStreamer element is missing; install gstreamer1.0-nice and \
             gstreamer1.0-plugins-bad"
        );
    }

    // Receiver: answers, and lets the sender open the base and `files` channels.
    let receiver = ReceiverPipeline::new().expect("build the receiver pipeline");
    let (incoming_tx, mut incoming) = mpsc::unbounded_channel::<OpenedChannel>();
    accept_data_channels(
        receiver.webrtcbin(),
        |label| {
            // `extra…` is for `many_casts_with_many_channels_stop`.
            label == BASE_CHANNEL_LABEL
                || label == FILES_CHANNEL_LABEL
                || label.starts_with("extra")
        },
        incoming_tx,
    );
    let (rx_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);

    // Sender: offers, with the base channel made before the offer.
    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("volume", 0.0f64)
        .build()
        .expect("audiotestsrc");
    let sender = SoundSenderPipeline::new(tone).expect("build the sound sender");
    let (tx_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
    sender
        .webrtcbin()
        .set_state(gst::State::Ready)
        .expect("webrtcbin to READY");
    let (base, mut base_events) =
        create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).expect("base channel");

    receiver.start().expect("start the receiver pipeline");
    sender.start().expect("start the sound sender");

    let negotiate = async {
        loop {
            tokio::select! {
                Some(event) = tx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        assert_eq!(kind, SdpKind::Offer);
                        receiver_peer
                            .set_remote_description(SdpKind::Offer, &sdp)
                            .expect("receiver accepts the offer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                    _ => {}
                },
                Some(event) = rx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        assert_eq!(kind, SdpKind::Answer);
                        sender_peer
                            .set_remote_description(SdpKind::Answer, &sdp)
                            .expect("sender accepts the answer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                    _ => {}
                },
                Some(event) = base_events.recv() => {
                    assert_eq!(event, DataChannelEvent::Open, "base channel at the sender");
                    break;
                }
            }
        }
    };
    timeout(DEADLINE, negotiate)
        .await
        .expect("the base channel never opened");

    let receiver_base = timeout(DEADLINE, incoming.recv())
        .await
        .expect("the receiver never saw the base channel")
        .expect("incoming stream ended");

    // The `files` channel, opened by the sender as it will be after a grant.
    let (sender_files, mut sender_events) =
        create_data_channel(sender.webrtcbin(), FILES_CHANNEL_LABEL).expect("create `files`");
    assert_eq!(
        next_event(&mut sender_events, "`files` to open at the sender").await,
        DataChannelEvent::Open
    );
    let (receiver_files, mut receiver_events) = timeout(DEADLINE, incoming.recv())
        .await
        .expect("the receiver never saw the `files` channel")
        .expect("incoming stream ended");
    assert_eq!(receiver_files.label(), FILES_CHANNEL_LABEL);
    assert_eq!(
        next_event(&mut receiver_events, "`files` to open at the receiver").await,
        DataChannelEvent::Open
    );

    Cast {
        sender_files,
        sender_events,
        receiver_files,
        receiver_events,
        sender,
        receiver,
        incoming,
        _peers: (sender_peer, receiver_peer),
        _held: vec![(base, base_events), receiver_base],
    }
}

/// Abilities where `DEVICE` holds a Files grant.
fn granted() -> Abilities {
    let mut abilities = Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
    let id = abilities
        .request(DEVICE, "Laptop", Ability::Files, Scope::Session)
        .unwrap()
        .id();
    abilities.decide(id, true);
    abilities
}

/// Bytes that are not all the same, so a shifted or repeated chunk shows.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) ^ (i >> 8) as u8)
        .collect()
}

/// Every name in `dir`, relative to it, sorted. Folders end in `/`.
fn listing(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let shown = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                // Windows writes these with `\`; the tests compare with `/`.
                .replace('\\', "/");
            if path.is_dir() {
                out.push(format!("{shown}/"));
                walk(root, &path, out);
            } else {
                out.push(shown);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_crosses_a_real_data_channel_intact() {
    let mut cast = connect().await;

    // What is sent: a loose file, and a folder with a file larger than the
    // sender's window and a sub-folder.
    let source = tempfile::tempdir().unwrap();
    let big = pattern(3 * 1024 * 1024 + 123, 7);
    fs::write(source.path().join("notes.txt"), b"hello").unwrap();
    let photos = source.path().join("Photos");
    fs::create_dir_all(photos.join("2026")).unwrap();
    fs::write(photos.join("big.bin"), &big).unwrap();
    fs::write(photos.join("2026/small.bin"), pattern(20_000, 3)).unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("notes.txt"), photos]).unwrap();
    let total = plan.total_bytes();

    let downloads = tempfile::tempdir().unwrap();
    let abilities = granted();
    let mut rules = QuickSend::new(Limits::default());
    let mut sender = Sender::new(plan);
    let mut receiver = Receiver::new(downloads.path(), DEVICE, "Laptop");
    let (mut sender_box, mut receiver_box) = (Outbox::new(), Outbox::new());

    let started = Instant::now();
    let now = || Millis(started.elapsed().as_millis() as u64);
    let mut sender_saw = Vec::new();
    let mut receiver_saw = Vec::new();
    let mut busy = 0;
    let mut ticker = tokio::time::interval(Duration::from_millis(5));

    let transfer = async {
        loop {
            match sender_box.pump_sender(&mut sender, &cast.sender_files) {
                Ok(Flush::Sent) => {}
                Ok(Flush::Busy) => busy += 1,
                Ok(Flush::Closed) => panic!("`files` closed at the sender"),
                Err(error) => panic!("the source files changed: {error}"),
            }
            match receiver_box.flush_receiver(&mut receiver, &cast.receiver_files) {
                Flush::Sent => {}
                Flush::Busy => busy += 1,
                Flush::Closed => panic!("`files` closed at the receiver"),
            }
            if sender.is_over() && receiver.is_over() && receiver_box.is_empty() {
                break;
            }
            tokio::select! {
                Some(event) = cast.sender_events.recv() => match event {
                    DataChannelEvent::Message(frame) => match sender.on_frame(&frame) {
                        SenderEvent::Nothing => {}
                        event => sender_saw.push(event),
                    },
                    other => panic!("at the sender: {other:?}"),
                },
                Some(event) = cast.receiver_events.recv() => match event {
                    DataChannelEvent::Message(frame) => {
                        match receiver.on_frame(&mut rules, &abilities, &frame, now()) {
                            ReceiverEvent::Nothing => {}
                            ReceiverEvent::Offer(offer) => {
                                assert_eq!(offer.files.len(), 3);
                                assert_eq!(offer.total_bytes, total);
                                // The person presses Accept.
                                receiver.decide(&mut rules, &abilities, true, now());
                            }
                            event => receiver_saw.push(event),
                        }
                    }
                    other => panic!("at the receiver: {other:?}"),
                },
                _ = ticker.tick() => {}
            }
        }
    };
    timeout(DEADLINE, transfer)
        .await
        .expect("the transfer did not finish in time");

    assert_eq!(sender_saw, [SenderEvent::Accepted, SenderEvent::Done]);
    assert_eq!(receiver_saw.last(), Some(&ReceiverEvent::Done { files: 3 }));
    assert_eq!(sender.progress(), (total, total));
    assert!(!rules.is_busy());
    println!("channel answered busy {busy} times");

    assert_eq!(
        listing(downloads.path()),
        [
            "Photos/",
            "Photos/2026/",
            "Photos/2026/small.bin",
            "Photos/big.bin",
            "notes.txt",
        ]
    );
    let at = |name: &str| fs::read(downloads.path().join(name)).unwrap();
    assert_eq!(at("notes.txt"), b"hello");
    assert!(at("Photos/big.bin") == big, "the large file differs");
    assert_eq!(at("Photos/2026/small.bin"), pattern(20_000, 3));

    cast.sender.stop().ok();
    cast.receiver.stop().ok();
}

/// What one compressing transfer put on the channel.
struct Used {
    block_frames: usize,
    wire_bytes: usize,
}

/// Sends a folder of `files` over `cast` with a sender that offers
/// compression, compressing off this task as the app does, and checks the
/// SHA-256 of every file that arrives.
async fn send_compressing(cast: &mut Cast, files: &[(&str, Vec<u8>)]) -> Used {
    let source = tempfile::tempdir().unwrap();
    let folder = source.path().join("Folder");
    fs::create_dir(&folder).unwrap();
    for (name, data) in files {
        fs::write(folder.join(name), data).unwrap();
    }
    let plan = SendPlan::from_paths(&[folder]).unwrap();

    let downloads = tempfile::tempdir().unwrap();
    let abilities = granted();
    let mut rules = QuickSend::new(Limits::default());
    let mut sender = Sender::compressing(plan);
    let mut receiver = Receiver::new(downloads.path(), DEVICE, "Laptop");
    let (mut sender_box, mut receiver_box) = (Outbox::new(), Outbox::new());
    let started = Instant::now();
    let now = || Millis(started.elapsed().as_millis() as u64);
    let mut ticker = tokio::time::interval(Duration::from_millis(5));
    let mut used = Used {
        block_frames: 0,
        wire_bytes: 0,
    };

    let transfer = async {
        loop {
            let flush = sender_box
                .pump_sender(&mut sender, &cast.sender_files)
                .expect("the source files are unchanged");
            assert_ne!(flush, Flush::Closed);
            if let Some(job) = sender.take_block() {
                let block = tokio::task::spawn_blocking(move || job.compress())
                    .await
                    .expect("compressing");
                sender.block_ready(block);
                continue;
            }
            let flush = receiver_box.flush_receiver(&mut receiver, &cast.receiver_files);
            assert_ne!(flush, Flush::Closed);
            if sender.is_over() && receiver.is_over() && receiver_box.is_empty() {
                break;
            }
            tokio::select! {
                Some(event) = cast.sender_events.recv() => match event {
                    DataChannelEvent::Message(frame) => {
                        let event = sender.on_frame(&frame);
                        assert!(
                            matches!(
                                event,
                                SenderEvent::Nothing | SenderEvent::Accepted | SenderEvent::Done
                            ),
                            "{event:?}"
                        );
                    }
                    other => panic!("at the sender: {other:?}"),
                },
                Some(event) = cast.receiver_events.recv() => match event {
                    DataChannelEvent::Message(frame) => {
                        used.block_frames += usize::from(frame[0] == BLOCK_FRAME_TYPE);
                        used.wire_bytes += frame.len();
                        match receiver.on_frame(&mut rules, &abilities, &frame, now()) {
                            ReceiverEvent::Offer(_) => {
                                receiver.decide(&mut rules, &abilities, true, now());
                            }
                            event @ (ReceiverEvent::Failed(_) | ReceiverEvent::CloseChannel) => {
                                panic!("{event:?}");
                            }
                            _ => {}
                        }
                    }
                    other => panic!("at the receiver: {other:?}"),
                },
                _ = ticker.tick() => {}
            }
        }
    };
    timeout(DEADLINE, transfer)
        .await
        .expect("the transfer did not finish in time");

    for (name, data) in files {
        let saved = fs::read(downloads.path().join("Folder").join(name)).unwrap();
        assert_eq!(
            Sha256::digest(saved),
            Sha256::digest(data),
            "a file differs"
        );
    }
    used
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_that_compresses_crosses_as_blocks() {
    let mut cast = connect().await;
    let text: Vec<u8> = (0..)
        .flat_map(|i: u32| format!("line {i}: the quick brown fox\n").into_bytes())
        .take(3 * 1024 * 1024 + 123)
        .collect();
    let total = text.len() + 5;
    let used = send_compressing(
        &mut cast,
        &[("big.txt", text), ("small.txt", b"hello".to_vec())],
    )
    .await;
    assert!(used.block_frames > 0, "no 0x03 frame was used");
    assert!(used.wire_bytes < total / 2, "{} bytes", used.wire_bytes);
    cast.sender.stop().ok();
    cast.receiver.stop().ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_of_random_bytes_crosses_plain() {
    let mut cast = connect().await;
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = |len: usize| -> Vec<u8> {
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    };
    let files = [
        ("a.bin", random(2 * 1024 * 1024)),
        ("b.bin", random(70_000)),
    ];
    let used = send_compressing(&mut cast, &files).await;
    assert_eq!(used.block_frames, 0, "random bytes must go as 0x02");
    cast.sender.stop().ok();
    cast.receiver.stop().ok();
}

/// The cast ends in the middle of a file: the receiver learns it from the
/// channel closing, and the half file is removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_channel_that_closes_mid_file_leaves_no_half_file() {
    let mut cast = connect().await;

    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("big.bin"), pattern(2 * 1024 * 1024, 5)).unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("big.bin")]).unwrap();

    let downloads = tempfile::tempdir().unwrap();
    let abilities = granted();
    let mut rules = QuickSend::new(Limits::default());
    let mut sender = Sender::new(plan);
    let mut receiver = Receiver::new(downloads.path(), DEVICE, "Laptop");
    let (mut sender_box, mut receiver_box) = (Outbox::new(), Outbox::new());
    let started = Instant::now();
    let now = || Millis(started.elapsed().as_millis() as u64);
    let mut ticker = tokio::time::interval(Duration::from_millis(5));
    let mut closed_by_us = false;

    let until_closed = async {
        loop {
            if !closed_by_us {
                sender_box
                    .pump_sender(&mut sender, &cast.sender_files)
                    .expect("the source file is unchanged");
                receiver_box.flush_receiver(&mut receiver, &cast.receiver_files);
                // Some of the file is on disk: the sender's side goes away.
                if receiver.written() > 300_000 {
                    assert_eq!(listing(downloads.path()).len(), 1, "one half file");
                    cast.sender_files.close();
                    closed_by_us = true;
                }
            }
            tokio::select! {
                Some(event) = cast.sender_events.recv() => {
                    if let DataChannelEvent::Message(frame) = event {
                        sender.on_frame(&frame);
                    }
                }
                Some(event) = cast.receiver_events.recv() => match event {
                    DataChannelEvent::Message(frame) => {
                        if let ReceiverEvent::Offer(_) =
                            receiver.on_frame(&mut rules, &abilities, &frame, now())
                        {
                            receiver.decide(&mut rules, &abilities, true, now());
                        }
                    }
                    DataChannelEvent::Closed => break,
                    DataChannelEvent::Open | DataChannelEvent::Error(_) => {}
                },
                _ = ticker.tick() => {}
            }
        }
    };
    timeout(DEADLINE, until_closed)
        .await
        .expect("the receiver never saw the channel close");

    // What the receiving app does when the channel is gone.
    assert!(!receiver.is_over(), "the transfer was still running");
    receiver.end(&mut rules);
    assert!(receiver.is_over());
    assert!(!rules.is_busy());
    assert!(
        listing(downloads.path()).is_empty(),
        "{:?}",
        listing(downloads.path())
    );
    // And nothing more can be sent into the closed channel.
    assert_eq!(
        Channel::send(&cast.sender_files, b"x"),
        Err(ChannelError::Closed)
    );

    cast.sender.stop().ok();
    cast.receiver.stop().ok();
}

/// After "Stop files from this device" (the receiver closes `files`) or a
/// finished transfer (the sender does), the sender can open a `files` channel
/// again, round after round, and the receiver gets each one.
///
/// One end closes and the other follows on the reset, as the apps do. Both
/// ends calling `close` at once is not tested because the apps avoid it (the
/// sender's `Stage::Ending`): in GStreamer 1.28 a `close` on a channel the peer
/// is already closing can report it closed without the peer ever being told,
/// and the peer's end then stays closing for the rest of the connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_files_channel_can_be_opened_again_after_both_ends_closed_it() {
    let cast = connect().await;
    let Cast {
        sender_files,
        sender_events,
        receiver_files,
        receiver_events,
        sender,
        receiver,
        mut incoming,
        _peers,
        _held,
    } = cast;
    let mut ours = Some((sender_files, sender_events));
    let mut theirs = Some((receiver_files, receiver_events));
    for round in 0..6u64 {
        // Round 0 uses the channel `connect` opened.
        if round > 0 {
            // Both ends have closed the last one, so the label is free.
            let (channel, mut events) =
                create_data_channel(sender.webrtcbin(), FILES_CHANNEL_LABEL)
                    .unwrap_or_else(|e| panic!("round {round}: the label is not free: {e}"));
            assert_eq!(
                next_event(&mut events, "`files` to open again at the sender").await,
                DataChannelEvent::Open,
                "round {round}"
            );
            ours = Some((channel, events));
            theirs = Some(
                timeout(DEADLINE, incoming.recv())
                    .await
                    .unwrap_or_else(|_| panic!("round {round}: the receiver never saw `files`"))
                    .expect("incoming stream ended"),
            );
        }
        let (ours_channel, mut ours_events) = ours.take().unwrap();
        let (theirs_channel, mut theirs_events) = theirs.take().unwrap();
        ours_channel.send(&[0x02, 1, 2, 3]).ok();
        if round % 2 == 0 {
            theirs_channel.close();
        } else {
            ours_channel.close();
        }
        // The next channel waits for both ends, not only ours: our `webrtcbin`
        // gives it the same SCTP stream id, and a receiver still closing its
        // old channel on that id feeds the new one into the old one and never
        // reports it (GStreamer 1.28, `_on_sctpdec_pad_added`).
        closed(&mut ours_events, "`files` to close at the sender").await;
        closed(&mut theirs_events, "`files` to close at the receiver").await;
    }
    sender.stop().ok();
    receiver.stop().ok();
}

/// A receiver that closes `files` the moment the channel reaches it ("Stop
/// files from this device" pressed as a transfer starts) still sees it
/// close, and gets the next `files` channel.
///
/// `webrtcbin` reports a channel the peer opened as open, and only then, on
/// another thread, sends the peer its acknowledgement. A close that lands in
/// between ended the channel's stream before the acknowledgement, and in
/// GStreamer 1.28 that channel then stays closing for the rest of the
/// connection: no `Closed`, and the next channel on its SCTP stream is fed
/// into it and never reported. Each round closes as early as the application
/// can, so the race is run many times.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_files_channel_closed_the_moment_it_arrives_still_closes_and_opens_again() {
    let Cast {
        sender_files,
        sender_events,
        receiver_files,
        receiver_events,
        sender,
        receiver,
        mut incoming,
        _peers,
        _held,
    } = connect().await;
    // Free the label: close the channel `connect` opened, from the sender.
    let mut sender_events = sender_events;
    let mut receiver_events = receiver_events;
    sender_files.close();
    closed(
        &mut sender_events,
        "the first `files` to close at the sender",
    )
    .await;
    closed(
        &mut receiver_events,
        "the first `files` to close at the receiver",
    )
    .await;
    drop(receiver_files);

    for round in 0..20u32 {
        let (_ours, mut ours_events) = create_data_channel(sender.webrtcbin(), FILES_CHANNEL_LABEL)
            .unwrap_or_else(|e| panic!("round {round}: the label is not free: {e}"));
        let (theirs, mut theirs_events) = timeout(DEADLINE, incoming.recv())
            .await
            .unwrap_or_else(|_| panic!("round {round}: the receiver never saw `files`"))
            .expect("incoming stream ended");
        theirs.close();
        closed(
            &mut theirs_events,
            &format!("round {round}: `files` to close at the receiver"),
        )
        .await;
        closed(
            &mut ours_events,
            &format!("round {round}: `files` to close at the sender"),
        )
        .await;
    }
    sender.stop().ok();
    receiver.stop().ok();
}

/// A channel the receiver refuses is closed inside `on-data-channel`, the
/// moment it arrives, and must still finish closing at the receiver, round
/// after round; otherwise it holds its SCTP stream for the rest of the
/// connection (see the test above). The test watches the receiver's end
/// through `webrtcbin` directly, since a refused channel is never handed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_channel_finishes_closing_at_the_receiver() {
    let cast = connect().await;
    let (closed_tx, mut closed_rx) = mpsc::unbounded_channel::<()>();
    cast.receiver
        .webrtcbin()
        .connect("on-data-channel", false, move |values| {
            let channel = values[1]
                .get::<gstreamer_webrtc::WebRTCDataChannel>()
                .expect("a channel");
            if channel.label().as_deref() == Some("input") {
                let tx = closed_tx.clone();
                channel.connect_on_close(move |_| {
                    let _ = tx.send(());
                });
            }
            None
        });
    for round in 0..20u32 {
        let (_refused, mut refused_events) = create_data_channel(cast.sender.webrtcbin(), "input")
            .unwrap_or_else(|e| panic!("round {round}: `input` is not free: {e}"));
        closed(
            &mut refused_events,
            &format!("round {round}: `input` to close at the sender"),
        )
        .await;
        timeout(DEADLINE, closed_rx.recv())
            .await
            .unwrap_or_else(|_| panic!("round {round}: `input` never closed at the receiver"))
            .expect("closed stream ended");
    }
    cast.sender.stop().ok();
    cast.receiver.stop().ok();
}

/// Stopping a cast in the middle of a file comes back, at both ends.
///
/// Set to Null directly, the sender sometimes never did: `dtlsenc` was stopped
/// before `sctpenc`, refused its packets, and tried the same one again for ever
/// while memory filled up (on a Mac, GStreamer 1.28.9; see `stop_pipeline` in
/// `webrtc.rs`). It is a race, so several casts are stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn casts_stopped_while_a_file_is_going_out_all_stop() {
    for round in 0..12u64 {
        let Cast {
            sender_files,
            sender,
            receiver,
            _peers,
            _held,
            ..
        } = connect().await;
        // Data keeps coming until the channel refuses it because of the stop.
        let feeding = std::thread::spawn(move || {
            let chunk = pattern(16_000, 9);
            while !matches!(
                Channel::send(&sender_files, &chunk),
                Err(ChannelError::Closed)
            ) {}
        });
        // Not always at the same point of the transfer.
        tokio::time::sleep(Duration::from_millis(10 + round * 3)).await;

        let (stopped_tx, stopped_rx) = std::sync::mpsc::channel();
        // Not on a runtime thread: a stop that hangs would hang the test too.
        std::thread::spawn(move || {
            sender.stop().expect("stop the sender");
            receiver.stop().expect("stop the receiver");
            let _ = stopped_tx.send(());
        });
        let stopped = tokio::task::spawn_blocking(move || {
            stopped_rx.recv_timeout(Duration::from_secs(10)).is_ok()
        })
        .await
        .unwrap();
        if !stopped {
            // The stuck stop takes memory by the gigabyte: end it here.
            // Straight to stderr: the harness would keep it to itself.
            let _ = writeln!(
                std::io::stderr(),
                "round {round}: stopping with data on its way did not finish"
            );
            std::process::exit(1);
        }
        drop(feeding);
    }
}

/// `sctpenc` is stopped on `webrtcbin`'s own thread, the one that closes data
/// channels, and before `dtlsenc`.
///
/// Stopped on the caller's thread instead, it frees the SCTP association while
/// a channel being closed still uses it, and the program crashes (#228). That
/// is a race and shows only once in many stops, so this test checks the order
/// that rules it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_data_transport_is_stopped_first_and_on_the_thread_that_closes_channels() {
    use gst::glib::object::Cast as _;
    use std::sync::{Arc, Mutex};

    let cast = connect().await;
    for (end, pipeline) in [
        ("sender", cast.sender.pipeline()),
        ("receiver", cast.receiver.pipeline()),
    ] {
        let webrtcbin = pipeline
            .children()
            .into_iter()
            .find(|e| e.factory().is_some_and(|f| f.name() == "webrtcbin"))
            .expect("a webrtcbin");
        // A reply to a request comes on the thread that closes channels.
        let (id_tx, id_rx) = std::sync::mpsc::channel();
        let promise = gst::Promise::with_change_func(move |_| {
            let _ = id_tx.send(std::thread::current().id());
        });
        webrtcbin.emit_by_name::<()>("get-stats", &[&None::<gst::Pad>, &promise]);
        let own_thread = id_rx.recv_timeout(DEADLINE).expect("a reply");

        // The bus handler runs on the thread that changes the state.
        let stops = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&stops);
        pipeline
            .bus()
            .expect("a bus")
            .set_sync_handler(move |_, message| {
                if let gst::MessageView::StateChanged(change) = message.view() {
                    let factory = message
                        .src()
                        .and_then(|src| src.downcast_ref::<gst::Element>())
                        .and_then(|element| element.factory())
                        .map(|factory| factory.name().to_string());
                    if let Some(name @ ("sctpenc" | "dtlsenc")) = factory.as_deref() {
                        if change.current() == gst::State::Ready {
                            seen.lock()
                                .unwrap()
                                .push((name.to_string(), std::thread::current().id()));
                        }
                    }
                }
                gst::BusSyncReply::Pass
            });
        match end {
            "sender" => cast.sender.stop().expect("stop the sender"),
            _ => cast.receiver.stop().expect("stop the receiver"),
        }
        let stops = stops.lock().unwrap();
        assert_eq!(
            stops.first(),
            Some(&("sctpenc".to_string(), own_thread)),
            "at the {end}: {stops:?}"
        );
        assert!(
            stops.iter().any(|(name, _)| name == "dtlsenc"),
            "at the {end}: {stops:?}"
        );
    }
}

/// How long each stress run below takes: `OPENPLAY_STOP_SECS`, or a minute.
fn stress_time() -> Duration {
    let secs = std::env::var("OPENPLAY_STOP_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(60);
    Duration::from_secs(secs)
}

/// Stops hundreds of casts, five at a time, each with twelve channels open: the
/// way to see the crash of #228, which about one stop in a few thousand hits
/// without `stop_pipeline` in `webrtc.rs`. Not part of a normal run:
/// `cargo test -p openplay-pipeline --test quick_send_loopback -- --ignored many_casts`.
/// `OPENPLAY_STOP_SECS` sets another length.
#[ignore = "a stress run of a minute, not a check for every change"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn many_casts_with_many_channels_stop() {
    let end = Instant::now() + stress_time();
    let lanes: Vec<_> = (0..5)
        .map(|_| {
            tokio::spawn(async move {
                let mut stopped = 0u32;
                while Instant::now() < end {
                    let mut cast = connect().await;
                    let mut held = Vec::new();
                    for i in 0..10 {
                        let label = format!("extra{i}");
                        let (channel, mut events) =
                            create_data_channel(cast.sender.webrtcbin(), &label)
                                .expect("an extra channel");
                        assert_eq!(
                            next_event(&mut events, &label).await,
                            DataChannelEvent::Open
                        );
                        held.push((channel, events));
                        held.push(cast.incoming.recv().await.expect("the same channel"));
                    }
                    cast.sender.stop().expect("stop the sender");
                    cast.receiver.stop().expect("stop the receiver");
                    stopped += 1;
                }
                stopped
            })
        })
        .collect();
    let mut stopped = 0;
    for lane in lanes {
        stopped += lane.await.expect("a lane");
    }
    println!("{stopped} casts stopped");
}

/// Stops six casts at the same moment and starts six more, over and over, so
/// that every round leaves the SCTP library with no user while sockets are
/// still being freed. Without `keep_sctp_running` in `data_channel.rs` its
/// timer thread crashes, in about one run of 25 seconds in three. Run it like
/// the test above, with `casts_stopped_together`.
#[ignore = "a stress run of a minute, not a check for every change"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn casts_stopped_together_can_be_started_again() {
    let end = Instant::now() + stress_time();
    let mut rounds = 0;
    while Instant::now() < end {
        let starting: Vec<_> = (0..6).map(|_| tokio::spawn(connect())).collect();
        let mut casts = Vec::new();
        for cast in starting {
            casts.push(cast.await.expect("a cast"));
        }
        let stopping: Vec<_> = casts
            .into_iter()
            .map(|cast| {
                std::thread::spawn(move || {
                    cast.sender.stop().expect("stop the sender");
                    cast.receiver.stop().expect("stop the receiver");
                })
            })
            .collect();
        for stop in stopping {
            stop.join().expect("a stop");
        }
        rounds += 1;
    }
    println!("{rounds} rounds");
}
