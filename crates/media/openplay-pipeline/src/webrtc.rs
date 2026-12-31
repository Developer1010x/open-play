//! WebRTC session layer: SDP negotiation and trickle ICE.
//!
//! [`SenderPipeline`](crate::SenderPipeline) and
//! [`ReceiverPipeline`](crate::ReceiverPipeline) build the element graphs, but
//! they do not talk to any peer. This module does the middle part. It runs the
//! offer/answer of `webrtcbin` and converts its GObject signals into
//! [`WebRtcEvent`]s on a channel which the signaling code can await.
//!
//! # Why a channel
//!
//! `webrtcbin` gives everything on GStreamer streaming threads: promise replies,
//! ICE candidates, state changes. Signaling runs in tokio and UI runs in egui.
//! So nothing should block, and nothing should assume that a runtime is entered.
//! An **unbounded** channel satisfies both: `UnboundedSender::send` is
//! synchronous, never blocks, and never panics for lack of a reactor. In
//! comparison, `Sender::blocking_send` panics if called from a runtime thread.
//! There are only a few messages per session, so unbounded costs nothing.
//!
//! # Roles
//!
//! Only one peer must offer. [`Role::Offerer`] creates an offer when `webrtcbin`
//! raises `on-negotiation-needed`. [`Role::Answerer`] ignores that signal and
//! makes an answer only after [`WebRtcPeer::set_remote_description`] has given
//! it an offer. If both offer, or neither does, the session keeps negotiating
//! forever and no video comes. This is the usual mistake.
//!
//! # Connectivity
//!
//! We do not configure any STUN or TURN server, so only host candidates are
//! gathered. This is on purpose: OpenPlay casts over the LAN, and contacting a
//! third-party STUN server would leak that a cast is going on. Only a cast through
//! a relay (Reach) calls [`WebRtcPeer::set_stun_server`], before negotiation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_sdp as gst_sdp;
use gstreamer_webrtc as gst_webrtc;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::PipelineError;

type Result<T> = std::result::Result<T, PipelineError>;

/// Which side of offer/answer this peer plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Makes the offer as soon as `webrtcbin` asks for negotiation.
    Offerer,
    /// Waits for the other side's offer and answers it.
    Answerer,
}

/// Tells if a session description is an offer or an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdpKind {
    Offer,
    Answer,
}

impl SdpKind {
    fn to_gst(self) -> gst_webrtc::WebRTCSDPType {
        match self {
            SdpKind::Offer => gst_webrtc::WebRTCSDPType::Offer,
            SdpKind::Answer => gst_webrtc::WebRTCSDPType::Answer,
        }
    }
}

/// All that the session layer reports to the layer above.
///
/// Three of these must be sent over signaling: [`Self::LocalDescription`],
/// [`Self::IceCandidate`] and [`Self::IceGatheringComplete`]. The others are for
/// showing status and for teardown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebRtcEvent {
    /// Local offer or answer is ready. Send its `sdp` to the peer.
    LocalDescription { kind: SdpKind, sdp: String },
    /// A local ICE candidate is gathered. Trickle it to the peer.
    IceCandidate {
        sdp_mline_index: u32,
        candidate: String,
    },
    /// ICE gathering is over, no more candidates will come.
    IceGatheringComplete,
    /// Peer connection is `connected`. Media should flow now.
    Connected,
    /// Peer connection failed or got closed, or a negotiation step gave an error.
    Failed(String),
    /// Peer connection was connected and is now disconnected.
    Disconnected,
}

/// Handles SDP negotiation and ICE for one `webrtcbin`.
///
/// It keeps a clone of the element, so it is cheap to create and does not depend
/// on the lifetime of the pipeline wrapper.
pub struct WebRtcPeer {
    webrtcbin: gst::Element,
    role: Role,
}

impl WebRtcPeer {
    /// Attaches to a `webrtcbin` and starts reporting on `events`.
    ///
    /// Connects `on-negotiation-needed`, `on-ice-candidate` and the two state
    /// notifications. For [`Role::Offerer`] this is enough: the offer is made on
    /// its own once the pipeline is playing.
    pub fn new(
        webrtcbin: &gst::Element,
        role: Role,
        events: mpsc::UnboundedSender<WebRtcEvent>,
    ) -> Self {
        let peer = Self {
            webrtcbin: webrtcbin.clone(),
            role,
        };

        peer.keep_events(events.clone());
        peer.connect_negotiation_needed(events.clone());
        peer.connect_ice_candidate(events.clone());
        peer.connect_state_notifications(events);

        peer
    }

    /// Attaches as the offerer, but does not answer `on-negotiation-needed`:
    /// the caller asks for the one offer itself, with [`Self::create_offer`].
    ///
    /// For a connection with no media (`DataOnlyPipeline`). There `webrtcbin`
    /// asks for negotiation as soon as the first data channel exists, which
    /// can be before or after this call. Answering it as well as asking by
    /// hand could make two offers, and the receiver answers only the first.
    pub fn new_offering_by_hand(
        webrtcbin: &gst::Element,
        events: mpsc::UnboundedSender<WebRtcEvent>,
    ) -> Self {
        let peer = Self {
            webrtcbin: webrtcbin.clone(),
            role: Role::Offerer,
        };
        peer.keep_events(events.clone());
        peer.connect_ice_candidate(events.clone());
        peer.connect_state_notifications(events);
        peer
    }

    /// Sets the STUN server for ICE. Call this before negotiation starts.
    ///
    /// `uri` is `stun://host:port`, see `openplay_common::stun_uri`. Only logged by
    /// GStreamer if it is wrong.
    ///
    /// For Reach only. See the module docs for why LAN casting gathers only host
    /// candidates.
    pub fn set_stun_server(&self, uri: &str) {
        self.webrtcbin.set_property("stun-server", uri);
        info!(uri, "STUN server configured");
    }

    /// Applies the remote description.
    ///
    /// If `kind` is [`SdpKind::Offer`] and this peer is [`Role::Answerer`], the
    /// answer is created automatically and comes as
    /// [`WebRtcEvent::LocalDescription`].
    pub fn set_remote_description(&self, kind: SdpKind, sdp: &str) -> Result<()> {
        let parsed = gst_sdp::SDPMessage::parse_buffer(sdp.as_bytes())
            .map_err(|e| PipelineError::Sdp(format!("Failed to parse remote {kind:?}: {e}")))?;

        let desc = gst_webrtc::WebRTCSessionDescription::new(kind.to_gst(), parsed);

        self.webrtcbin
            .emit_by_name::<()>("set-remote-description", &[&desc, &None::<gst::Promise>]);

        debug!(?kind, "Remote description set");

        // Only the answerer has to reply, and only for an offer. If we answer our
        // own answer, negotiation starts again.
        if kind == SdpKind::Offer && self.role == Role::Answerer {
            self.create_answer();
        }

        Ok(())
    }

    /// Gives a remote ICE candidate to `webrtcbin`.
    ///
    /// Some peers send an empty candidate string to mark end of candidates.
    /// `webrtcbin` understands it that way, so we pass it as it is.
    pub fn add_ice_candidate(&self, sdp_mline_index: u32, candidate: &str) {
        self.webrtcbin
            .emit_by_name::<()>("add-ice-candidate", &[&sdp_mline_index, &candidate]);
        debug!(sdp_mline_index, candidate, "Remote ICE candidate added");
    }

    /// Asks `webrtcbin` for an offer. Usually `on-negotiation-needed` drives this.
    pub fn create_offer(&self) {
        Self::request_description(&self.webrtcbin, SdpKind::Offer, self.events_from_signal());
    }

    /// Asks `webrtcbin` to answer the offer which is already set.
    pub fn create_answer(&self) {
        Self::request_description(&self.webrtcbin, SdpKind::Answer, self.events_from_signal());
    }

    /// Event sender which [`Self::new`] kept on the element.
    ///
    /// We keep it on the element and not in `self`, so that signal closures and
    /// the methods here can share one sender without wrapping the whole peer in
    /// `Arc`.
    fn events_from_signal(&self) -> Option<mpsc::UnboundedSender<WebRtcEvent>> {
        unsafe {
            self.webrtcbin
                .data::<mpsc::UnboundedSender<WebRtcEvent>>(EVENTS_KEY)
                .map(|ptr| ptr.as_ref().clone())
        }
    }

    /// Keeps the sender on the element, so create_offer/create_answer can get
    /// it later without passing it at every call site.
    fn keep_events(&self, events: mpsc::UnboundedSender<WebRtcEvent>) {
        unsafe {
            self.webrtcbin.set_data(EVENTS_KEY, events);
        }
    }

    fn connect_negotiation_needed(&self, events: mpsc::UnboundedSender<WebRtcEvent>) {
        if self.role != Role::Offerer {
            debug!("Answerer: ignoring on-negotiation-needed");
            return;
        }

        self.webrtcbin
            .connect("on-negotiation-needed", false, move |values| {
                let Ok(bin) = values[0].get::<gst::Element>() else {
                    error!("on-negotiation-needed gave a non-element");
                    return None;
                };
                info!("Negotiation needed — creating offer");
                Self::request_description(&bin, SdpKind::Offer, Some(events.clone()));
                None
            });
    }

    fn connect_ice_candidate(&self, events: mpsc::UnboundedSender<WebRtcEvent>) {
        self.webrtcbin
            .connect("on-ice-candidate", false, move |values| {
                // values[0] is the element, 1 is the mline index, 2 is the candidate.
                let sdp_mline_index = match values[1].get::<u32>() {
                    Ok(i) => i,
                    Err(e) => {
                        error!("ICE candidate had no mline index: {e}");
                        return None;
                    }
                };
                let candidate = match values[2].get::<String>() {
                    Ok(c) => c,
                    Err(e) => {
                        error!("ICE candidate had no candidate string: {e}");
                        return None;
                    }
                };

                // `webrtcbin` ends its candidates with an empty one. The other
                // end is told with `IceGatheringComplete`, and an empty candidate
                // is not a valid signaling message: it was refused with a warning
                // in every cast.
                if candidate.is_empty() {
                    debug!(sdp_mline_index, "End of local ICE candidates");
                    return None;
                }
                debug!(sdp_mline_index, %candidate, "Local ICE candidate");
                let _ = events.send(WebRtcEvent::IceCandidate {
                    sdp_mline_index,
                    candidate,
                });
                None
            });
    }

    fn connect_state_notifications(&self, events: mpsc::UnboundedSender<WebRtcEvent>) {
        let gathering_events = events.clone();
        self.webrtcbin
            .connect_notify(Some("ice-gathering-state"), move |bin, _| {
                let state =
                    bin.property::<gst_webrtc::WebRTCICEGatheringState>("ice-gathering-state");
                debug!(?state, "ICE gathering state");
                if state == gst_webrtc::WebRTCICEGatheringState::Complete {
                    let _ = gathering_events.send(WebRtcEvent::IceGatheringComplete);
                }
            });

        self.webrtcbin
            .connect_notify(Some("connection-state"), move |bin, _| {
                let state =
                    bin.property::<gst_webrtc::WebRTCPeerConnectionState>("connection-state");
                info!(?state, "WebRTC connection state");
                let event = match state {
                    gst_webrtc::WebRTCPeerConnectionState::Connected => {
                        Some(WebRtcEvent::Connected)
                    }
                    gst_webrtc::WebRTCPeerConnectionState::Disconnected => {
                        Some(WebRtcEvent::Disconnected)
                    }
                    gst_webrtc::WebRTCPeerConnectionState::Failed => {
                        Some(WebRtcEvent::Failed("Peer connection failed".to_string()))
                    }
                    gst_webrtc::WebRTCPeerConnectionState::Closed => {
                        Some(WebRtcEvent::Failed("Peer connection closed".to_string()))
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    let _ = events.send(event);
                }
            });
    }

    /// Common code for create-offer and create-answer.
    ///
    /// Both signals reply through a [`gst::Promise`] on a GStreamer thread. We
    /// set the reply as local description before reporting it, because the peer
    /// must not get an SDP which we have not committed ourselves.
    fn request_description(
        webrtcbin: &gst::Element,
        kind: SdpKind,
        events: Option<mpsc::UnboundedSender<WebRtcEvent>>,
    ) {
        let Some(events) = events else {
            error!(
                ?kind,
                "No event channel attached — cannot report the description"
            );
            return;
        };

        let bin = webrtcbin.clone();
        let field = match kind {
            SdpKind::Offer => "offer",
            SdpKind::Answer => "answer",
        };

        let promise = gst::Promise::with_change_func(move |reply| {
            let reply = match reply {
                Ok(Some(reply)) => reply,
                Ok(None) => {
                    let _ = events.send(WebRtcEvent::Failed(format!(
                        "create-{field} returned an empty reply"
                    )));
                    return;
                }
                Err(e) => {
                    let _ =
                        events.send(WebRtcEvent::Failed(format!("create-{field} failed: {e:?}")));
                    return;
                }
            };

            let desc = match reply.get::<gst_webrtc::WebRTCSessionDescription>(field) {
                Ok(d) => d,
                Err(e) => {
                    let _ = events.send(WebRtcEvent::Failed(format!(
                        "create-{field} reply had no {field}: {e}"
                    )));
                    return;
                }
            };

            // First commit locally, then publish.
            bin.emit_by_name::<()>("set-local-description", &[&desc, &None::<gst::Promise>]);

            let sdp = match desc.sdp().as_text() {
                Ok(text) => text,
                Err(e) => {
                    let _ = events.send(WebRtcEvent::Failed(format!(
                        "Could not serialize the local {field}: {e}"
                    )));
                    return;
                }
            };

            info!(?kind, bytes = sdp.len(), "Local description ready");
            let _ = events.send(WebRtcEvent::LocalDescription { kind, sdp });
        });

        webrtcbin.emit_by_name::<()>(
            &format!("create-{field}"),
            &[&None::<gst::Structure>, &promise],
        );
    }
}

/// How long [`stop_pipeline`] waits for `webrtcbin`'s own thread to stop the
/// data transport. Normally it takes milliseconds; this only keeps a stuck
/// GStreamer from holding up the end of a cast for ever.
const DATA_STOP_GRACE: Duration = Duration::from_secs(5);

/// Sets `pipeline`, which holds `webrtcbin`, to Null.
///
/// Every pipeline with a `webrtcbin` stops through this, because setting it to
/// Null directly is not safe while data channels are open (GStreamer 1.28.9,
/// and `main` in December 2026). `sctpenc`, the element that sends for all the
/// channels, is then stopped on the caller's thread while two other threads
/// still use it:
///
/// - `webrtcbin`'s own thread, which runs until the last step of the state
///   change, closes the channels. Closing one uses the SCTP association that
///   `sctpenc` is just freeing (`gst_sctp_enc_release_pad` against
///   `sctpenc_cleanup`): a crash (#228).
/// - The thread that hands packets to `dtlsenc`. That element is stopped
///   first, refuses the packet, and its `sink_chain` tries the same packet
///   again for ever: the stop never returns and memory fills up (seen on a Mac
///   with 1.28.9 and OpenSSL 4, not on Linux with 1.28.2).
///
/// So `sctpenc` is stopped first, on `webrtcbin`'s own thread. A channel being
/// closed then runs before it or after it, never at the same time, and
/// `dtlsenc` still takes what is under way. Before that nothing more is let
/// into `sctpdec`: it feeds the same SCTP socket on the receiving thread, and
/// `sctpenc` closing the socket meanwhile frees it twice.
pub(crate) fn stop_pipeline(
    pipeline: &gst::Pipeline,
    webrtcbin: &gst::Element,
) -> std::result::Result<gst::StateChangeSuccess, gst::StateChangeError> {
    stop_sending_data(webrtcbin);
    pipeline.set_state(gst::State::Null)
}

/// Stops the data transport of `webrtcbin` on `webrtcbin`'s own thread, and waits
/// for that. Does nothing if data channels were never started or are stopped
/// already.
fn stop_sending_data(webrtcbin: &gst::Element) {
    let Some(bin) = webrtcbin.downcast_ref::<gst::Bin>() else {
        return;
    };
    let children = bin.children();
    let find = |name: &str| {
        children
            .iter()
            .find(|e| e.factory().is_some_and(|f| f.name() == name))
            .cloned()
    };
    let (Some(sctpdec), Some(sctpenc)) = (find("sctpdec"), find("sctpenc")) else {
        return;
    };
    // `webrtcbin` keeps it locked until it starts it, and we lock it again.
    if sctpenc.is_locked_state() {
        return;
    }
    let (stopped_tx, stopped_rx) = std::sync::mpsc::channel();
    // The reply to any request comes on the thread we need, between two of its
    // tasks. The statistics themselves are not looked at.
    let promise = gst::Promise::with_change_func(move |_| {
        // Waits for a packet being taken in; later ones are refused.
        if let Some(input) = sctpdec.static_pad("sink") {
            if let Err(e) = input.set_active(false) {
                warn!("Could not stop the data transport's input: {e}");
            }
        }
        // Locked, so that the state change of `webrtcbin` does not start it
        // again on the way down.
        sctpenc.set_locked_state(true);
        if let Err(e) = sctpenc.set_state(gst::State::Null) {
            warn!("Could not stop the data transport: {e}");
        }
        let _ = stopped_tx.send(());
    });
    webrtcbin.emit_by_name::<()>("get-stats", &[&None::<gst::Pad>, &promise]);
    if stopped_rx.recv_timeout(DATA_STOP_GRACE).is_err() {
        warn!("The data transport did not stop in time; stopping the pipeline anyway");
    }
}

/// Key under which the event sender is kept on the `webrtcbin` element.
const EVENTS_KEY: &str = "openplay-webrtc-events";

/// Logs anything unexpected coming on the pipeline bus.
///
/// Mostly, a silent WebRTC session means a GStreamer error which nobody was
/// watching. This only logs. To also end the session on an error, use
/// [`bus_handler_with_events`].
pub fn log_bus_message(_bus: &gst::Bus, message: &gst::Message) -> gst::BusSyncReply {
    bus_message_failure(message, false);
    gst::BusSyncReply::Pass
}

/// Like [`log_bus_message`], and also sends [`WebRtcEvent::Failed`] on a
/// pipeline error or end-of-stream.
///
/// Without this, a closed shared window, an encoder dying after the start or a
/// decode error only reaches the log: the status stays "Casting" and the other
/// end freezes, because WebRTC itself still looks connected.
pub fn bus_handler_with_events(
    events: mpsc::UnboundedSender<WebRtcEvent>,
) -> impl Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static {
    bus_handler_with_events_until(events, Arc::default())
}

/// [`bus_handler_with_events`] for a session whose end is told before its
/// connection is taken apart. Once `over` is set, a pipeline error is logged
/// as information and not as an error: the other end closing its side of an
/// ended session shows up here as one (`SCTP association went into error
/// state`), and it is no fault.
pub fn bus_handler_with_events_until(
    events: mpsc::UnboundedSender<WebRtcEvent>,
    over: Arc<AtomicBool>,
) -> impl Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static {
    move |_bus, message| {
        if let Some(reason) = bus_message_failure(message, over.load(Ordering::Relaxed)) {
            let _ = events.send(WebRtcEvent::Failed(reason));
        }
        gst::BusSyncReply::Pass
    }
}

/// Logs the message, and gives the reason if it means the pipeline is finished.
/// `over`: the session's end was already told, so an error is expected.
fn bus_message_failure(message: &gst::Message, over: bool) -> Option<String> {
    use gst::MessageView;
    match message.view() {
        MessageView::Error(err) => {
            let source = err
                .src()
                .map(|s| s.path_string().to_string())
                .unwrap_or_else(|| "unknown".into());
            if over {
                info!(
                    %source,
                    error = %err.error(),
                    "GStreamer error after the session was over"
                );
            } else {
                error!(
                    %source,
                    error = %err.error(),
                    debug = ?err.debug(),
                    "GStreamer error"
                );
            }
            Some(format!("Media pipeline error: {}", err.error()))
        }
        MessageView::Eos(_) => {
            warn!("Media pipeline reached end of stream");
            Some("Media stream ended".to_string())
        }
        MessageView::Warning(w) => {
            warn!(warning = %w.error(), "GStreamer warning");
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdp_kind_maps_to_gst_types() {
        assert_eq!(SdpKind::Offer.to_gst(), gst_webrtc::WebRTCSDPType::Offer);
        assert_eq!(SdpKind::Answer.to_gst(), gst_webrtc::WebRTCSDPType::Answer);
    }

    #[test]
    fn a_pipeline_error_or_eos_becomes_a_failed_event() {
        gst::init().unwrap();
        let bus = gst::Bus::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        bus.set_sync_handler(bus_handler_with_events(tx));

        bus.post(gst::message::Warning::new(gst::CoreError::Failed, "meh"))
            .unwrap();
        assert!(rx.try_recv().is_err(), "a warning must not end the cast");

        bus.post(gst::message::Error::new(gst::CoreError::Failed, "boom"))
            .unwrap();
        assert!(matches!(rx.try_recv(), Ok(WebRtcEvent::Failed(m)) if m.contains("boom")));

        bus.post(gst::message::Eos::new()).unwrap();
        assert!(matches!(rx.try_recv(), Ok(WebRtcEvent::Failed(_))));
    }

    /// Counts the events logged as errors on this thread.
    struct ErrorCount(Arc<std::sync::atomic::AtomicUsize>);

    impl tracing::Subscriber for ErrorCount {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::ERROR {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// The other end closing its side of an ended session reaches the bus as
    /// an error. Once the end was told it is not logged as one; before, it is.
    #[test]
    fn a_pipeline_error_after_the_end_was_told_is_not_logged_as_an_error() {
        gst::init().unwrap();
        let bus = gst::Bus::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let over = Arc::new(AtomicBool::new(false));
        bus.set_sync_handler(bus_handler_with_events_until(tx, Arc::clone(&over)));
        let errors = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let post = || {
            // The handler runs on the thread that posts.
            tracing::subscriber::with_default(ErrorCount(Arc::clone(&errors)), || {
                bus.post(gst::message::Error::new(
                    gst::CoreError::Failed,
                    "SCTP association went into error state",
                ))
                .unwrap();
            });
        };

        post();
        assert_eq!(
            errors.load(Ordering::Relaxed),
            1,
            "a fault in a live session"
        );
        assert!(matches!(rx.try_recv(), Ok(WebRtcEvent::Failed(_))));

        over.store(true, Ordering::Relaxed);
        post();
        assert_eq!(
            errors.load(Ordering::Relaxed),
            1,
            "not an error once it is over"
        );
        // The reason is still passed on, for a loop that is still reading.
        assert!(matches!(rx.try_recv(), Ok(WebRtcEvent::Failed(_))));
    }

    #[test]
    fn roles_are_distinct() {
        assert_ne!(Role::Offerer, Role::Answerer);
    }
}
