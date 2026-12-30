//! Checks that a connection with no picture and no sound works: only data
//! channels, as "Quick Send" without a cast needs.
//!
//! Two `webrtcbin`s in one process, as in `data_channel_loopback.rs`: the
//! `DataOnlyPipeline` sender and `ReceiverPipeline::data_only`, the receiver
//! a files-only session gets. In-process queues
//! stand in for signaling.
//!
//! What this shows:
//!
//! - the sender makes exactly one offer, with a data section and no audio or
//!   video section, when the offer is asked for by hand after the pipeline
//!   plays (see the note at the sender below);
//! - both ends reach `Connected` with no media;
//! - the base channel opens, and a `files` channel opens later with no new
//!   offer and carries a message each way;
//! - the receiver builds no video sink.
//!
//! Needs the `nice` plugin, and `sctpenc`/`sctpdec` from `gst-plugins-bad`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{
    accept_data_channels, create_data_channel, DataChannelEvent, DataChannelEvents,
    DataOnlyPipeline, OpenedChannel, ReceiverPipeline, Role, SdpKind, WebRtcEvent, WebRtcPeer,
    BASE_CHANNEL_LABEL,
};
use tokio::sync::mpsc;
use tokio::time::timeout;

/// Generous for a loaded CI runner, short enough that a hang fails the run.
const DEADLINE: Duration = Duration::from_secs(20);

async fn next_event(events: &mut DataChannelEvents, waiting_for: &str) -> DataChannelEvent {
    timeout(DEADLINE, events.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {waiting_for}"))
        .unwrap_or_else(|| panic!("event stream ended while waiting for {waiting_for}"))
}

async fn next_incoming(
    incoming: &mut mpsc::UnboundedReceiver<OpenedChannel>,
    label: &str,
) -> OpenedChannel {
    let (channel, mut events) = timeout(DEADLINE, incoming.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for the peer's `{label}` channel"))
        .expect("incoming stream ended");
    assert_eq!(channel.label(), label);
    assert_eq!(
        next_event(&mut events, "the incoming channel to open").await,
        DataChannelEvent::Open
    );
    (channel, events)
}

fn has_section(sdp: &str, kind: &str) -> bool {
    sdp.lines().any(|l| l.starts_with(&format!("m={kind}")))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_with_no_media_carries_data_channels() {
    gst::init().expect("GStreamer init");
    for element in ["nicesrc", "sctpenc", "sctpdec"] {
        assert!(
            gst::ElementFactory::find(element).is_some(),
            "the `{element}` GStreamer element is missing; install gstreamer1.0-nice and \
             gstreamer1.0-plugins-bad"
        );
    }

    // ── Receiver: answers. Allows the base channel, and `files` once granted.
    let receiver = ReceiverPipeline::data_only().expect("build the receiver pipeline");
    let receiver_allows: Arc<Mutex<HashSet<&'static str>>> =
        Arc::new(Mutex::new([BASE_CHANNEL_LABEL].into_iter().collect()));
    let (incoming_tx, mut receiver_incoming) = mpsc::unbounded_channel();
    {
        let allowed = Arc::clone(&receiver_allows);
        accept_data_channels(
            receiver.webrtcbin(),
            move |label| allowed.lock().unwrap().contains(label),
            incoming_tx,
        );
    }
    let (rx_events_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_events_tx);

    // ── Sender: offers. No media at all.
    //
    // The order is not the one of a cast. With no media pad to wait for,
    // `webrtcbin` asks for negotiation the moment the base channel exists,
    // before the pipeline plays, and an offer made that early often has no
    // data section (8 of 40 runs of this test when it listened from the
    // start). So nobody listens while the channel is made: the peer is
    // attached once the pipeline plays, and the one offer is asked for by hand.
    let sender = DataOnlyPipeline::new().expect("build the data-only sender");
    sender
        .webrtcbin()
        .set_state(gst::State::Ready)
        .expect("webrtcbin to READY");
    let (base, mut base_events) =
        create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).expect("base channel");

    receiver.start().expect("start the receiver pipeline");
    sender.start().expect("start the data-only sender");
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new_offering_by_hand(sender.webrtcbin(), tx_events_tx);
    sender_peer.create_offer();

    // ── Offer, answer and ICE, until the base channel is open and both ends
    //    say they are connected.
    let mut offers = 0;
    let (mut base_open, mut sender_connected, mut receiver_connected) = (false, false, false);
    let negotiate = async {
        while !(base_open && sender_connected && receiver_connected) {
            tokio::select! {
                Some(event) = tx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        assert_eq!(kind, SdpKind::Offer);
                        assert!(has_section(&sdp, "application"), "no data section:\n{sdp}");
                        assert!(!has_section(&sdp, "audio"), "an audio section:\n{sdp}");
                        assert!(!has_section(&sdp, "video"), "a video section:\n{sdp}");
                        offers += 1;
                        receiver_peer
                            .set_remote_description(SdpKind::Offer, &sdp)
                            .expect("receiver accepts the offer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    WebRtcEvent::Connected => sender_connected = true,
                    WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                    _ => {}
                },
                Some(event) = rx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        assert_eq!(kind, SdpKind::Answer);
                        assert!(has_section(&sdp, "application"), "no data section:\n{sdp}");
                        assert!(!has_section(&sdp, "audio"), "an audio section:\n{sdp}");
                        assert!(!has_section(&sdp, "video"), "a video section:\n{sdp}");
                        sender_peer
                            .set_remote_description(SdpKind::Answer, &sdp)
                            .expect("sender accepts the answer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    WebRtcEvent::Connected => receiver_connected = true,
                    WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                    _ => {}
                },
                Some(event) = base_events.recv(), if !base_open => {
                    assert_eq!(event, DataChannelEvent::Open, "base channel at the sender");
                    base_open = true;
                }
            }
        }
    };
    timeout(DEADLINE, negotiate).await.unwrap_or_else(|_| {
        panic!(
            "no connection: base open {base_open}, sender connected {sender_connected}, \
             receiver connected {receiver_connected}, offers {offers}"
        )
    });
    assert!(base.is_open());
    let (_receiver_base, _receiver_base_events) =
        next_incoming(&mut receiver_incoming, BASE_CHANNEL_LABEL).await;

    // ── `files`, opened after the receiver allows it, with no new offer.
    receiver_allows.lock().unwrap().insert("files");
    let (files, mut files_events) =
        create_data_channel(sender.webrtcbin(), "files").expect("create `files`");
    assert_eq!(
        next_event(&mut files_events, "`files` to open at the sender").await,
        DataChannelEvent::Open
    );
    let (receiver_files, mut receiver_files_events) =
        next_incoming(&mut receiver_incoming, "files").await;

    files.send(b"to the receiver").expect("send on `files`");
    assert_eq!(
        next_event(&mut receiver_files_events, "a message at the receiver").await,
        DataChannelEvent::Message(b"to the receiver".to_vec())
    );
    receiver_files
        .send(b"to the sender")
        .expect("answer on `files`");
    assert_eq!(
        next_event(&mut files_events, "a message at the sender").await,
        DataChannelEvent::Message(b"to the sender".to_vec())
    );

    // ── One offer for the whole connection, and nothing to show or play.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(event) = tx_events.try_recv() {
        assert!(
            !matches!(event, WebRtcEvent::LocalDescription { .. }),
            "a second offer was made"
        );
    }
    assert_eq!(offers, 1, "exactly one offer");
    assert!(
        receiver.video_appsink().is_none(),
        "a connection with no media must not get a video sink"
    );

    sender.stop().expect("stop the sender");
    receiver.stop().expect("stop the receiver");
}

/// Connects a sender that DOES send sound to `receiver`, lets it run for a
/// moment, and says how many elements the receiver's pipeline then holds:
/// one (`webrtcbin`) when nothing was built to play what came.
async fn elements_after_sound_was_offered(receiver: &ReceiverPipeline) -> usize {
    let (rx_events_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_events_tx);
    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .build()
        .expect("audiotestsrc");
    let sender = openplay_pipeline::SoundSenderPipeline::new(tone).expect("build the sender");
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_events_tx);
    receiver.start().expect("start the receiver pipeline");
    sender.start().expect("start the sender");

    let connect = async {
        loop {
            tokio::select! {
                Some(event) = tx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { sdp, .. } => {
                        assert!(has_section(&sdp, "audio"), "the offer has no sound:\n{sdp}");
                        receiver_peer
                            .set_remote_description(SdpKind::Offer, &sdp)
                            .expect("receiver takes the offer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    WebRtcEvent::Connected => break,
                    _ => {}
                },
                Some(event) = rx_events.recv() => match event {
                    WebRtcEvent::LocalDescription { sdp, .. } => {
                        sender_peer
                            .set_remote_description(SdpKind::Answer, &sdp)
                            .expect("sender takes the answer");
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                    }
                    _ => {}
                },
            }
        }
    };
    timeout(DEADLINE, connect).await.expect("no connection");
    // Time for the sound to arrive and, where it is allowed, a decoder to be built.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let elements = receiver.pipeline().children().len();
    let _ = sender.stop();
    let _ = receiver.stop();
    elements
}

/// The receiver of a files-only session must play nothing, even when the
/// sender sends sound after all. The same sender against an ordinary receiver
/// shows that the sound does arrive and that this test can tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_data_only_receiver_builds_nothing_to_play_what_it_is_sent() {
    gst::init().expect("GStreamer init");
    let ordinary = ReceiverPipeline::new().expect("build a receiver");
    assert!(
        elements_after_sound_was_offered(&ordinary).await > 1,
        "an ordinary receiver builds a chain for the sound"
    );
    let data_only = ReceiverPipeline::data_only().expect("build a data-only receiver");
    assert_eq!(
        elements_after_sound_was_offered(&data_only).await,
        1,
        "only `webrtcbin`: nothing decodes or plays"
    );
    assert!(data_only.video_appsink().is_none());
}
