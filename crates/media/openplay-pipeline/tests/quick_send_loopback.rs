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
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    Channel, ChannelError, Flush, Limits, Outbox, QuickSend, Receiver, ReceiverEvent, SendPlan,
    Sender, SenderEvent, FILES_CHANNEL_LABEL,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use openplay_pipeline::{
    accept_data_channels, create_data_channel, DataChannel, DataChannelEvent, DataChannelEvents,
    OpenedChannel, ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, WebRtcEvent, WebRtcPeer,
    BASE_CHANNEL_LABEL,
};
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
        |label| label == BASE_CHANNEL_LABEL || label == FILES_CHANNEL_LABEL,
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

/// What happens to the `files` label when the receiver closes the channel
/// and the sender closes it a moment later, as "Stop files from this device"
/// did on 20 Dec: can the sender open a `files` channel again?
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
            // The label is free only once the close has finished.
            let mut tries = 0;
            let (channel, mut events) = loop {
                match create_data_channel(sender.webrtcbin(), FILES_CHANNEL_LABEL) {
                    Ok(opened) => break opened,
                    Err(e) if tries < 100 => {
                        tries += 1;
                        let _ = e;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(e) => panic!("round {round}: the label never came free: {e}"),
                }
            };
            if tries > 0 {
                println!("round {round}: label free after {} ms", tries * 50);
            }
            let opened = timeout(Duration::from_secs(5), events.recv()).await;
            assert_eq!(
                opened.ok().flatten(),
                Some(DataChannelEvent::Open),
                "round {round}: `files` did not open again at the sender"
            );
            ours = Some((channel, events));
            theirs = Some(
                timeout(Duration::from_secs(5), incoming.recv())
                    .await
                    .unwrap_or_else(|_| panic!("round {round}: the receiver never saw `files`"))
                    .expect("incoming stream ended"),
            );
        }
        let (ours_channel, ours_events) = ours.take().unwrap();
        let (theirs_channel, theirs_events) = theirs.take().unwrap();
        ours_channel.send(&[0x02, 1, 2, 3]).ok();
        let gap = Duration::from_micros(round % 20 * 250);
        if round % 2 == 0 {
            theirs_channel.close();
            drop((theirs_channel, theirs_events));
            tokio::time::sleep(gap).await;
            ours_channel.close();
            drop((ours_channel, ours_events));
        } else {
            ours_channel.close();
            drop((ours_channel, ours_events));
            tokio::time::sleep(gap).await;
            theirs_channel.close();
            drop((theirs_channel, theirs_events));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sender.stop().ok();
    receiver.stop().ok();
}
