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
use openplay_pipeline::{
    accept_data_channels, create_data_channel, DataChannel, DataChannelEvent, OpenedChannel,
    ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, WebRtcEvent, WebRtcPeer,
    BASE_CHANNEL_LABEL, MAX_DATA_MESSAGE_BYTES,
};
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage, SignalingMessage};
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
async fn next_event(
    events: &mut mpsc::UnboundedReceiver<DataChannelEvent>,
    waiting_for: &str,
) -> DataChannelEvent {
    timeout(DEADLINE, events.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {waiting_for}"))
        .unwrap_or_else(|| panic!("event stream ended while waiting for {waiting_for}"))
}

async fn wait_open(events: &mut mpsc::UnboundedReceiver<DataChannelEvent>, which: &str) {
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
    to_events: &mut mpsc::UnboundedReceiver<DataChannelEvent>,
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
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_events_tx);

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

    // ── Closing one side closes the other.
    files.close();
    loop {
        match next_event(&mut receiver_files_events, "`files` to close").await {
            DataChannelEvent::Closed => break,
            DataChannelEvent::Message(_) => panic!("a message after close"),
            _ => {}
        }
    }

    assert_eq!(offers, 1, "later channels must not need a new offer");

    let _ = sender.stop();
    let _ = receiver.stop();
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
