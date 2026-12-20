//! Checks that data channels really open on a cast's peer connection and carry
//! messages in both directions.
//!
//! Two `webrtcbin`s in one process, as in `webrtc_loopback.rs`: a sound-only
//! sender (a silent test tone, so no portal and no screen is needed) and the
//! real `ReceiverPipeline`. In-process queues stand in for signaling.
//!
//! What a unit test cannot show, and this does:
//!
//! - the base channel puts a data section in the first offer;
//! - a channel opened later, by either peer, opens in-band with no new offer;
//! - an ability message crosses a channel in both directions, unchanged;
//! - a channel the other side has not allowed is closed and never handed over;
//! - a message over the size limit is refused before it is sent.
//!
//! Needs the `nice` plugin, and `sctpenc`/`sctpdec` from `gst-plugins-bad`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_webrtc as gst_webrtc;
use openplay_pipeline::{
    accept_data_channels, create_data_channel, valid_label, DataChannel, DataChannelEvent,
    DataChannelEvents, OpenedChannel, PipelineError, ReceiverPipeline, Role, SdpKind,
    SoundSenderPipeline, WebRtcEvent, WebRtcPeer, BASE_CHANNEL_LABEL, MAX_DATA_MESSAGE_BYTES,
    MAX_LABEL_BYTES, MAX_QUEUED_BYTES,
};
use openplay_protocol::{
    check_ability_kind, AbilityAction, AbilityDenyReason, AbilityMessage, SignalingMessage,
    MAX_ABILITY_KIND_BYTES, RESERVED_ABILITY_KIND,
};
use tokio::sync::mpsc;
use tokio::time::timeout;

/// Generous for a loaded CI runner, short enough that a hang fails the run.
const DEADLINE: Duration = Duration::from_secs(20);

/// The labels one side currently allows the other to open.
type Allowed = Arc<Mutex<HashSet<&'static str>>>;

fn allow_list(labels: &[&'static str]) -> Allowed {
    Arc::new(Mutex::new(labels.iter().copied().collect()))
}

fn accept(webrtcbin: &gst::Element, allowed: &Allowed) -> mpsc::UnboundedReceiver<OpenedChannel> {
    let (tx, rx) = mpsc::unbounded_channel();
    let allowed = Arc::clone(allowed);
    accept_data_channels(
        webrtcbin,
        move |label| allowed.lock().unwrap().contains(label),
        tx,
    );
    rx
}

/// Waits for the next event on a channel, failing the test on a timeout.
async fn next_event(events: &mut DataChannelEvents, waiting_for: &str) -> DataChannelEvent {
    timeout(DEADLINE, events.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {waiting_for}"))
        .unwrap_or_else(|| panic!("event stream ended while waiting for {waiting_for}"))
}

async fn wait_open(events: &mut DataChannelEvents, which: &str) {
    assert_eq!(
        next_event(events, &format!("{which} to open")).await,
        DataChannelEvent::Open,
        "{which}"
    );
}

/// Waits for a channel the peer opened, and for it to be open here too.
async fn next_incoming(
    incoming: &mut mpsc::UnboundedReceiver<OpenedChannel>,
    label: &str,
) -> OpenedChannel {
    let (channel, mut events) = timeout(DEADLINE, incoming.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for the peer's `{label}` channel"))
        .expect("incoming stream ended");
    assert_eq!(channel.label(), label);
    wait_open(&mut events, label).await;
    (channel, events)
}

/// Sends one protocol message over a channel and checks the far end reads the
/// same message back.
async fn send_and_expect(
    from: &DataChannel,
    to_events: &mut DataChannelEvents,
    message: &SignalingMessage,
) {
    let bytes = serde_json::to_vec(message).unwrap();
    from.send(&bytes).expect("send on an open channel");
    match next_event(to_events, "a message").await {
        DataChannelEvent::Message(got) => {
            let read: SignalingMessage = serde_json::from_slice(&got).expect("valid message");
            read.validate().expect("within limits");
            assert_eq!(&read, message);
        }
        other => panic!("expected a message, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn data_channels_open_and_carry_ability_messages_both_ways() {
    gst::init().expect("GStreamer init");
    for element in ["nicesrc", "sctpenc", "sctpdec"] {
        assert!(
            gst::ElementFactory::find(element).is_some(),
            "the `{element}` GStreamer element is missing; install gstreamer1.0-nice and \
             gstreamer1.0-plugins-bad"
        );
    }

    // ── Receiver: answers. Allows the base channel, and `files` once granted.
    let receiver = ReceiverPipeline::new().expect("build the receiver pipeline");
    let receiver_allows = allow_list(&[BASE_CHANNEL_LABEL]);
    let mut receiver_incoming = accept(receiver.webrtcbin(), &receiver_allows);
    let (rx_events_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_events_tx);

    // ── Sender: offers. Opens the base channel before the offer is made.
    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("volume", 0.0f64)
        .build()
        .expect("audiotestsrc");
    let sender = SoundSenderPipeline::new(tone).expect("build the sound sender");
    let sender_allows = allow_list(&[]);
    let mut sender_incoming = accept(sender.webrtcbin(), &sender_allows);
    // The order the real sender uses (`open_base_data_channel` in
    // openplay-sender): the peer is attached first, so `on-negotiation-needed`
    // is already connected when the channel is made. The offer must still be
    // made only once, after the pipeline plays, with the media section in it.
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_events_tx);
    assert!(
        create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).is_err(),
        "a webrtcbin in the NULL state cannot make a channel; the error must say so"
    );
    sender
        .webrtcbin()
        .set_state(gst::State::Ready)
        .expect("webrtcbin to READY");
    let (base, mut base_events) =
        create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).expect("base channel");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        tx_events.try_recv().is_err(),
        "no offer may be made before the pipeline plays"
    );

    receiver.start().expect("start the receiver pipeline");
    sender.start().expect("start the sound sender");

    // ── Offer, answer and ICE, until the base channel is open at the sender.
    let mut offers = 0;
    let negotiate = async {
        loop {
            tokio::select! {
                Some(event) = tx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        assert_eq!(kind, SdpKind::Offer);
                        assert!(
                            sdp.lines().any(|l| l.starts_with("m=application")),
                            "the offer has no data section:\n{sdp}"
                        );
                        assert!(
                            sdp.lines().any(|l| l.starts_with("m=audio")),
                            "the offer has no media section:\n{sdp}"
                        );
                        offers += 1;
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
    assert!(base.is_open());
    let (_receiver_base, _receiver_base_events) =
        next_incoming(&mut receiver_incoming, BASE_CHANNEL_LABEL).await;

    // ── A channel the receiver has NOT allowed is closed, and never handed over.
    let (refused, mut refused_events) =
        create_data_channel(sender.webrtcbin(), "input").expect("create `input`");
    loop {
        match next_event(&mut refused_events, "the refused channel to close").await {
            DataChannelEvent::Closed => break,
            DataChannelEvent::Message(_) => panic!("a refused channel carried a message"),
            // It may open for an instant, or report an error, before the close.
            DataChannelEvent::Open | DataChannelEvent::Error(_) => {}
        }
    }
    assert!(!refused.is_open());
    assert!(
        refused.send(b"x").is_err(),
        "a closed channel must refuse to send"
    );

    // ── The receiver grants `files`. Now the sender may open that channel.
    receiver_allows.lock().unwrap().insert("files");
    let (files, mut files_events) =
        create_data_channel(sender.webrtcbin(), "files").expect("create `files`");
    wait_open(&mut files_events, "`files` at the sender").await;
    let (receiver_files, mut receiver_files_events) =
        next_incoming(&mut receiver_incoming, "files").await;

    // An ability message, sender to receiver and back.
    let request = SignalingMessage::Ability(AbilityMessage::new("files", AbilityAction::Request));
    send_and_expect(&files, &mut receiver_files_events, &request).await;
    let deny = SignalingMessage::Ability(AbilityMessage::new(
        "files",
        AbilityAction::Deny {
            reason: AbilityDenyReason::Busy,
        },
    ));
    send_and_expect(&receiver_files, &mut files_events, &deny).await;

    // ── The answerer can open a channel too, once the offerer allows it.
    sender_allows.lock().unwrap().insert("clipboard");
    let (clip, mut clip_events) =
        create_data_channel(receiver.webrtcbin(), "clipboard").expect("create `clipboard`");
    wait_open(&mut clip_events, "`clipboard` at the receiver").await;
    let (sender_clip, mut sender_clip_events) =
        next_incoming(&mut sender_incoming, "clipboard").await;
    let stop = SignalingMessage::Ability(AbilityMessage::new("clipboard", AbilityAction::Stop));
    send_and_expect(&clip, &mut sender_clip_events, &stop).await;
    send_and_expect(&sender_clip, &mut clip_events, &stop).await;

    // ── Size limit: exactly the limit passes whole, one byte more is refused.
    let biggest = vec![0x5a_u8; MAX_DATA_MESSAGE_BYTES];
    files.send(&biggest).expect("a message at the limit");
    match next_event(&mut receiver_files_events, "the largest message").await {
        DataChannelEvent::Message(got) => assert_eq!(got, biggest),
        other => panic!("expected the largest message, got {other:?}"),
    }
    assert!(files.send(&vec![0_u8; MAX_DATA_MESSAGE_BYTES + 1]).is_err());

    // ── One label, one channel. Our own second `files` is refused before
    //    anything is made.
    assert!(
        create_data_channel(sender.webrtcbin(), "files").is_err(),
        "a second channel with an open label must be refused"
    );
    // A peer that does not follow the rule goes around `create_data_channel`
    // and asks webrtcbin directly. The receiver closes that duplicate, although
    // `files` is allowed, and never hands it to the application.
    let duplicate = sender
        .webrtcbin()
        .emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
            "create-data-channel",
            &[&"files", &None::<gst::Structure>],
        )
        .expect("webrtcbin makes the raw duplicate");
    let (closed_tx, mut closed_rx) = mpsc::unbounded_channel();
    duplicate.connect_on_close(move |_| {
        let _ = closed_tx.send(());
    });
    timeout(DEADLINE, closed_rx.recv())
        .await
        .expect("the receiver must close a duplicate `files` channel");
    assert!(
        files.is_open(),
        "the first `files` channel must be untouched"
    );
    assert!(
        timeout(Duration::from_millis(300), receiver_incoming.recv())
            .await
            .is_err(),
        "the duplicate must never be handed to the application"
    );

    // ── A receiver that does not read is not filled without limit: once
    //    MAX_QUEUED_BYTES are waiting unread, the channel is closed.
    receiver_allows.lock().unwrap().insert("camera");
    let (flood, mut flood_events) =
        create_data_channel(sender.webrtcbin(), "camera").expect("create `camera`");
    wait_open(&mut flood_events, "`camera` at the sender").await;
    let (_slow, mut slow_events) = next_incoming(&mut receiver_incoming, "camera").await;
    let piece = vec![0x33_u8; MAX_DATA_MESSAGE_BYTES];
    let mut accepted = 0_usize;
    let closed_by_peer = async {
        loop {
            match flood.send(&piece) {
                Ok(()) => accepted += piece.len(),
                // The send buffer is full: let it drain, then go on.
                Err(PipelineError::DataChannelBusy) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                // The receiver closed the channel on us.
                Err(_) => break,
            }
            tokio::task::yield_now().await;
        }
    };
    timeout(DEADLINE, closed_by_peer)
        .await
        .expect("a receiver that never reads must close the channel");
    assert!(
        accepted > MAX_QUEUED_BYTES,
        "the channel closed after only {accepted} bytes"
    );
    // What the slow reader finds: at most the limit in messages, then the
    // reason, then the close.
    let mut unread = 0_usize;
    let mut told_why = false;
    loop {
        match next_event(&mut slow_events, "the flooded channel to close").await {
            DataChannelEvent::Message(data) => unread += data.len(),
            DataChannelEvent::Error(_) => told_why = true,
            DataChannelEvent::Closed => break,
            DataChannelEvent::Open => {}
        }
    }
    assert!(told_why, "the reader must be told why the channel closed");
    assert!(
        unread <= MAX_QUEUED_BYTES,
        "{unread} unread bytes were kept, over the limit"
    );
    assert!(
        files.is_open(),
        "flooding one channel must not close another"
    );

    // ── Closing one side closes the other.
    files.close();
    loop {
        match next_event(&mut receiver_files_events, "`files` to close").await {
            DataChannelEvent::Closed => break,
            DataChannelEvent::Message(_) => panic!("a message after close"),
            _ => {}
        }
    }

    // ── A closed label is free again: `files` can be opened a second time.
    let (files_again, mut files_again_events) = {
        let reopen = async {
            loop {
                // Closing takes a moment to reach both ends.
                match create_data_channel(sender.webrtcbin(), "files") {
                    Ok(opened) => break opened,
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        };
        timeout(DEADLINE, reopen)
            .await
            .expect("`files` must be free again after it closed")
    };
    wait_open(&mut files_again_events, "the reopened `files`").await;
    let (_receiver_files_again, mut receiver_files_again_events) =
        next_incoming(&mut receiver_incoming, "files").await;
    send_and_expect(&files_again, &mut receiver_files_again_events, &request).await;

    assert_eq!(offers, 1, "later channels must not need a new offer");

    let _ = sender.stop();
    let _ = receiver.stop();

    // ── Stopping the pipeline closes its channels. A task that waits on a
    //    channel's events is therefore woken when the cast ends, and does not
    //    wait for ever.
    loop {
        match next_event(&mut base_events, "the base channel to close after stop").await {
            DataChannelEvent::Closed => break,
            DataChannelEvent::Message(_) => panic!("a message after stop"),
            DataChannelEvent::Open | DataChannelEvent::Error(_) => {}
        }
    }
    assert!(!base.is_open());
}

#[test]
fn a_bad_label_is_refused_before_anything_is_created() {
    gst::init().expect("GStreamer init");
    let webrtcbin = gst::ElementFactory::make("webrtcbin")
        .build()
        .expect("webrtcbin");
    webrtcbin
        .set_state(gst::State::Ready)
        .expect("webrtcbin to READY");
    for bad in ["", "Files", "my files", "../x"] {
        assert!(create_data_channel(&webrtcbin, bad).is_err(), "{bad:?}");
    }
    let _ = webrtcbin.set_state(gst::State::Null);
}

/// The rule for a data channel label lives here; the rule for an ability name
/// lives in `openplay-protocol`. An ability's channel is labelled with its
/// name, so the two must agree on every name, apart from the base channel's
/// own label, which is a label and not an ability.
#[test]
fn a_label_and_an_ability_name_follow_the_same_rule() {
    assert_eq!(MAX_LABEL_BYTES, MAX_ABILITY_KIND_BYTES);
    assert_eq!(BASE_CHANNEL_LABEL, RESERVED_ABILITY_KIND);
    assert!(valid_label(BASE_CHANNEL_LABEL));
    assert!(check_ability_kind(BASE_CHANNEL_LABEL).is_err());

    let at_limit = "a".repeat(MAX_LABEL_BYTES);
    let over_limit = "a".repeat(MAX_LABEL_BYTES + 1);
    for name in [
        "files",
        "clipboard",
        "second_screen",
        "a",
        "a1",
        "something_new_2",
        at_limit.as_str(),
        over_limit.as_str(),
        "",
        "Files",
        "my files",
        "second-screen",
        "1files",
        "_files",
        "files\n",
        "fïles",
        "../x",
    ] {
        assert_eq!(
            valid_label(name),
            check_ability_kind(name).is_ok(),
            "the two rules disagree on {name:?}"
        );
    }
}

/// A channel that never opens reports no close when it is closed. Its label
/// must still come free, or that label is lost for the whole connection (seen
/// in a real run on 20 Dec 2026: every later `files` channel was refused as
/// "already open" until the cast was started again).
#[test]
fn the_label_of_a_channel_that_never_opened_comes_free_after_close() {
    gst::init().expect("GStreamer init");
    // A connection with no peer: nothing on it will ever open.
    let webrtcbin = gst::ElementFactory::make("webrtcbin")
        .build()
        .expect("webrtcbin");
    webrtcbin
        .set_state(gst::State::Ready)
        .expect("webrtcbin to READY");

    let (never_opens, _events) = create_data_channel(&webrtcbin, "files").expect("create `files`");
    assert!(!never_opens.is_open());
    assert!(
        create_data_channel(&webrtcbin, "files").is_err(),
        "the label is taken while the first channel holds it"
    );

    never_opens.close();
    std::thread::sleep(openplay_pipeline::LABEL_GRACE + Duration::from_millis(500));
    let (again, _events) = create_data_channel(&webrtcbin, "files")
        .expect("the label must be free once the grace time after close has passed");

    // The grace timer of the first channel must not free the label the
    // second one now holds.
    std::thread::sleep(openplay_pipeline::LABEL_GRACE);
    assert!(create_data_channel(&webrtcbin, "files").is_err());
    again.close();
    webrtcbin.set_state(gst::State::Null).ok();
}
