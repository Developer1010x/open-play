//! WebRTC data channels on the peer connection a cast already has.
//!
//! Video and sound travel as media. Everything else an ability sends (a file, a
//! link, clipboard text) travels over a data channel, one channel per ability,
//! labelled with the ability's name. A data channel uses the same ICE path and
//! the same DTLS keys as the video, so it needs no extra port and no extra
//! firewall rule.
//!
//! # Opening
//!
//! SCTP, the transport under every data channel, is only set up if the first
//! offer has a data section. So the offerer opens one channel, labelled
//! [`BASE_CHANNEL_LABEL`], before the offer is made. It carries nothing. With
//! it in place either peer can open more channels later, in-band, without a new
//! offer.
//!
//! Both peers need the `sctpenc` and `sctpdec` elements (`gst-plugins-bad`).
//! [`data_channels_available`] says whether this machine has them. An offer
//! with a data section must only go to a peer that has them too.
//!
//! # Who may open one
//!
//! This module does not know what has been allowed. The caller passes a rule to
//! [`accept_data_channels`]: a channel from the peer whose label the rule
//! refuses is closed at once and never handed over. The peer chooses the label,
//! so it is treated as hostile text: it is checked, and only its length is
//! logged. Refusals are logged at `warn` a few times per connection, then at
//! `debug`.
//!
//! One label, one channel. While a channel with some label is open on a
//! connection, whoever opened it, a second one with the same label is refused:
//! [`create_data_channel`] returns an error, and one from the peer is closed,
//! whatever the rule says. So a peer cannot pile up channels under a label
//! that was allowed once.
//!
//! The device that **asked** for an ability opens its channel, after the
//! grant. If both opened one at the same moment, each would close the other's.
//!
//! # Limits
//!
//! - One message is at most [`MAX_DATA_MESSAGE_BYTES`], in both directions. A
//!   bigger message from the peer closes the channel. This check runs **after**
//!   `webrtcbin` has received the whole message, so it bounds what reaches the
//!   application, not what the SCTP stack holds for a moment; that is bounded
//!   by the stack's own maximum message size, which this module does not set.
//! - Messages the application has not read yet are held up to
//!   [`MAX_QUEUED_BYTES`] per channel, each counted as its length plus a small
//!   fixed amount, so empty messages count too. A peer that sends faster than
//!   the application reads has its channel closed. If nobody holds the event
//!   stream of a channel, its messages are dropped and it stays open (unless
//!   one is over the size limit).
//! - [`DataChannel::send`] refuses with [`PipelineError::DataChannelBusy`] while
//!   more than [`MAX_BUFFERED_BYTES`] wait to go out, and, on a channel the peer
//!   opened, until our acknowledgement of it has gone out (moments after it is
//!   handed over; see `Acknowledgement`). The caller waits and tries again;
//!   nothing is dropped.
//!
//! Message contents are never logged, at any level.
//!
//! # When the cast ends
//!
//! Stopping the pipeline closes its channels: each one reports
//! [`DataChannelEvent::Closed`]. The loopback test checks this for a stopped
//! sender. A link that dies without the pipeline being stopped is reported by
//! `WebRtcEvent::Disconnected` or `Failed`, and the session code stops the
//! pipeline then; code that reads a channel should not rely on `Closed` alone
//! arriving before that.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer_webrtc as gst_webrtc;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::PipelineError;

type Result<T> = std::result::Result<T, PipelineError>;

/// Largest single message on a data channel, in bytes. Small enough for every
/// SCTP stack to pass whole; anything bigger is sent as several messages.
pub const MAX_DATA_MESSAGE_BYTES: usize = 16 * 1024;

/// Most bytes of unread messages kept for one channel. Past this the peer is
/// sending faster than the application reads, and the channel is closed.
pub const MAX_QUEUED_BYTES: usize = 1024 * 1024;

/// What one unread message counts for besides its contents. Without it an
/// endless run of empty messages would count as nothing and never reach
/// [`MAX_QUEUED_BYTES`], while each still takes memory.
const QUEUED_MESSAGE_OVERHEAD_BYTES: usize = 64;

/// What one unread message of `len` bytes counts for against
/// [`MAX_QUEUED_BYTES`].
fn queue_cost(len: usize) -> usize {
    len.saturating_add(QUEUED_MESSAGE_OVERHEAD_BYTES)
}

/// Most bytes allowed to wait in the send buffer of one channel.
pub const MAX_BUFFERED_BYTES: u64 = 1024 * 1024;

/// Label of the channel the offerer opens before the offer, so that the
/// connection is set up for data from the start. Not an ability:
/// `openplay-protocol` refuses it as an ability name.
pub const BASE_CHANNEL_LABEL: &str = "openplay";

/// How long after [`DataChannel::close`] the label comes free if the close
/// has not finished by then. A finished close frees it sooner.
pub const LABEL_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Longest label, in bytes. Same number as `MAX_ABILITY_KIND_BYTES` in
/// `openplay-protocol`; a test holds the two together.
pub const MAX_LABEL_BYTES: usize = 32;

/// How many times per connection a refused or cut-off channel is reported at
/// `warn`. After that it is reported at `debug`, so a peer cannot fill the log.
const TROUBLES_LOGGED_LOUDLY: u32 = 3;

/// Whether this machine can carry data channels at all: `webrtcbin` builds the
/// SCTP transport from these two elements. Without them it still answers an
/// offer that has a data section, reports `Connected`, and then carries no
/// media at all, so this must be asked before such an offer is made or taken.
pub fn data_channels_available() -> bool {
    // Looking up a factory needs GStreamer initialised; doing it again is free.
    gst::init().is_ok()
        && gst::ElementFactory::find("sctpenc").is_some()
        && gst::ElementFactory::find("sctpdec").is_some()
}

/// What happens on one data channel.
#[derive(Clone, PartialEq, Eq)]
pub enum DataChannelEvent {
    /// The channel is open; [`DataChannel::send`] works from now on.
    Open,
    /// One message from the peer, at most [`MAX_DATA_MESSAGE_BYTES`] long.
    Message(Vec<u8>),
    /// The channel is closed, by either peer. Nothing follows.
    Closed,
    /// The channel failed. `Closed` follows.
    Error(String),
}

// By hand, so that a payload can never reach a log through `{:?}`.
impl std::fmt::Debug for DataChannelEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open => f.write_str("Open"),
            Self::Message(data) => write!(f, "Message({} bytes)", data.len()),
            Self::Closed => f.write_str("Closed"),
            Self::Error(_) => f.write_str("Error"),
        }
    }
}

/// The stream of what happens on one data channel.
///
/// Reading a message here is what makes room for the next one: see
/// [`MAX_QUEUED_BYTES`]. `Open`, `Closed` and `Error` always get through.
#[derive(Debug)]
pub struct DataChannelEvents {
    stream: mpsc::UnboundedReceiver<DataChannelEvent>,
    queued_bytes: Arc<AtomicUsize>,
}

impl DataChannelEvents {
    /// The next event, or `None` once the channel is gone for good.
    pub async fn recv(&mut self) -> Option<DataChannelEvent> {
        let event = self.stream.recv().await;
        self.count_out(&event);
        event
    }

    /// The next event if one is waiting, without waiting for one.
    pub fn try_recv(&mut self) -> Option<DataChannelEvent> {
        let event = self.stream.try_recv().ok();
        self.count_out(&event);
        event
    }

    fn count_out(&self, event: &Option<DataChannelEvent>) {
        if let Some(DataChannelEvent::Message(data)) = event {
            self.queued_bytes
                .fetch_sub(queue_cost(data.len()), Ordering::SeqCst);
        }
    }
}

/// One open, or opening, data channel. Cheap to clone.
#[derive(Clone)]
pub struct DataChannel {
    inner: gst_webrtc::WebRTCDataChannel,
    label: String,
    /// The connection whose label this channel holds, and the number it
    /// holds it under. See [`Self::close`].
    connection: Arc<Connection>,
    number: u64,
    /// For a channel the peer opened: whether our acknowledgement has gone
    /// out. See [`Acknowledgement`].
    ack: Option<Arc<Acknowledgement>>,
}

impl std::fmt::Debug for DataChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataChannel")
            .field("label", &self.label)
            .finish()
    }
}

impl DataChannel {
    /// The label: [`BASE_CHANNEL_LABEL`] or the name of an ability.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether the channel is open right now.
    pub fn is_open(&self) -> bool {
        self.inner.ready_state() == gst_webrtc::WebRTCDataChannelState::Open
    }

    /// Bytes handed to [`Self::send`] that have not left this machine yet.
    pub fn buffered_bytes(&self) -> u64 {
        self.inner.buffered_amount()
    }

    /// Sends one message.
    ///
    /// Fails if the message is bigger than [`MAX_DATA_MESSAGE_BYTES`], if the
    /// channel is not open, or if `webrtcbin` refuses it. Fails with
    /// [`PipelineError::DataChannelBusy`] while more than
    /// [`MAX_BUFFERED_BYTES`] already wait to go out, or, on a channel the
    /// peer opened, for the moment before our acknowledgement of it has gone
    /// out: wait, then send again.
    ///
    /// `Ok` means the message was accepted for sending on an ordered, reliable
    /// channel. It does not mean the peer has it: if the channel closes first,
    /// the message is lost, and [`DataChannelEvent::Closed`] is how the caller
    /// learns that. An ability that must know a message arrived has the peer
    /// confirm it.
    pub fn send(&self, data: &[u8]) -> Result<()> {
        if data.len() > MAX_DATA_MESSAGE_BYTES {
            return Err(PipelineError::DataChannel(format!(
                "message is {} bytes, the limit is {MAX_DATA_MESSAGE_BYTES}",
                data.len()
            )));
        }
        if !self.is_open() {
            return Err(PipelineError::DataChannel(
                "channel is not open".to_string(),
            ));
        }
        // Before our acknowledgement of a channel the peer opened has gone
        // out, a message of ours would be counted as it, and a close would be
        // let through too early. It goes out within moments.
        if over_buffer_limit(self.buffered_bytes(), data.len())
            || self.ack.as_ref().is_some_and(|ack| !ack.is_sent())
        {
            return Err(PipelineError::DataChannelBusy);
        }
        self.inner
            .send_data_full(Some(&glib::Bytes::from(data)))
            .map_err(|e| PipelineError::DataChannel(e.message().to_string()))
    }

    /// Closes the channel. The peer sees it close too.
    ///
    /// The label comes free when the close has finished, which takes a moment
    /// (about 200 ms on one machine). If it never finishes, the label comes
    /// free [`LABEL_GRACE`] after this call anyway: `webrtcbin` reports no
    /// close for a channel that never opened, or whose peer never answers the
    /// close, and without this the label would stay taken for the whole
    /// connection.
    ///
    /// A channel the peer opened is closed only once our acknowledgement of it
    /// has gone out; see `Acknowledgement`.
    pub fn close(&self) {
        match &self.ack {
            Some(ack) => ack.close(&self.inner),
            None => self.inner.close(),
        }
        let connection = Arc::clone(&self.connection);
        let label = self.label.clone();
        let number = self.number;
        std::thread::spawn(move || {
            std::thread::sleep(LABEL_GRACE);
            connection.release(&label, number);
        });
    }
}

/// Whether one more message of `len` bytes would put the send buffer over
/// [`MAX_BUFFERED_BYTES`].
fn over_buffer_limit(buffered: u64, len: usize) -> bool {
    buffered.saturating_add(len as u64) > MAX_BUFFERED_BYTES
}

/// How long after a channel the peer opened is handed over its
/// acknowledgement is taken as gone out even if `webrtcbin` never said so.
/// Normally it says so within milliseconds; this only keeps a channel from
/// waiting for ever on a GStreamer that does not.
const ACK_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// Holds back the close of a channel the peer opened until our
/// acknowledgement of it has gone out.
///
/// `webrtcbin` reports such a channel open (and hands it over in
/// `on-data-channel`) first, and only then, on its streaming thread, sends the
/// peer the acknowledgement. A close in between ends the channel's outgoing
/// stream, the acknowledgement fails, and the channel then never finishes
/// closing (seen with GStreamer 1.28; the same code is in 1.22 to 1.26):
/// `_transport_closed` clears the error before it checks it, so `on-close` is
/// skipped, and the failed acknowledgement stays counted in
/// `buffered-amount`, so the peer's close cannot finish it either. It stays in
/// `webrtcbin`'s list for the rest of the connection, and the next channel the
/// peer opens on its SCTP stream is fed into it and never reported. A Quick
/// Send stopped just as it started could not be opened again.
///
/// The acknowledgement is the first thing that leaves the channel (our
/// messages wait for it, see [`DataChannel::send`]), so the first
/// `on-buffered-amount-low` says it has gone: the threshold is left at its
/// default of 0, and `webrtcbin` raises the signal when the amount falls to
/// `<=` the threshold (`on_appsrc_data` in `webrtcdatachannel.c`, the same in
/// 1.24.2 and 1.28.2). It raises it from its task queue, after the task that
/// reported the channel open, so a handler connected in `on-data-channel`
/// cannot miss it. Should it never come, [`ACK_GRACE`] after the handover the
/// acknowledgement is taken as sent anyway, so the channel cannot be stuck
/// unable to open, send or close.
struct Acknowledgement {
    state: Mutex<AckState>,
    /// How many closes this gate has passed on to `webrtcbin`.
    #[cfg(test)]
    closes: AtomicUsize,
}

#[derive(Default)]
struct AckState {
    sent: bool,
    close_wanted: bool,
    /// Runs once, when the acknowledgement has gone out.
    on_sent: Option<Box<dyn FnOnce() + Send>>,
}

impl Acknowledgement {
    /// Starts watching `channel`, a channel the peer opened, for our
    /// acknowledgement. Call this in `on-data-channel`.
    fn watch(channel: &gst_webrtc::WebRTCDataChannel) -> Arc<Self> {
        Self::watch_for(channel, ACK_GRACE)
    }

    fn watch_for(channel: &gst_webrtc::WebRTCDataChannel, grace: std::time::Duration) -> Arc<Self> {
        let ack = Arc::new(Self {
            state: Mutex::new(AckState::default()),
            #[cfg(test)]
            closes: AtomicUsize::new(0),
        });
        let on_signal = Arc::clone(&ack);
        channel.connect_on_buffered_amount_low(move |channel| on_signal.sent(channel));
        // Not on a GStreamer thread, so that no streaming thread waits.
        let on_timer = Arc::clone(&ack);
        let channel = channel.downgrade();
        std::thread::spawn(move || {
            std::thread::sleep(grace);
            if let Some(channel) = channel.upgrade() {
                on_timer.sent(&channel);
            }
        });
        ack
    }

    /// The acknowledgement has gone out (or is taken as gone): report the
    /// channel open and pass on a close that was held back. Only the first
    /// call does anything.
    fn sent(&self, channel: &gst_webrtc::WebRTCDataChannel) {
        let (on_sent, close) = {
            let mut state = self.state.lock().unwrap();
            if state.sent {
                return;
            }
            state.sent = true;
            (state.on_sent.take(), state.close_wanted)
        };
        if let Some(on_sent) = on_sent {
            on_sent();
        }
        if close {
            self.pass_close(channel);
        }
    }

    /// Runs `f` once the acknowledgement has gone out, or now if it has.
    fn on_sent(&self, f: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        if state.sent {
            drop(state);
            f();
        } else {
            state.on_sent = Some(Box::new(f));
        }
    }

    fn is_sent(&self) -> bool {
        self.state.lock().unwrap().sent
    }

    /// Closes `channel` now if the acknowledgement has gone out, or else as
    /// soon as it has.
    fn close(&self, channel: &gst_webrtc::WebRTCDataChannel) {
        let sent = {
            let mut state = self.state.lock().unwrap();
            state.close_wanted = true;
            state.sent
        };
        if sent {
            self.pass_close(channel);
        }
    }

    fn pass_close(&self, channel: &gst_webrtc::WebRTCDataChannel) {
        #[cfg(test)]
        self.closes.fetch_add(1, Ordering::SeqCst);
        channel.close();
    }
}

/// A data channel together with the stream of what happens on it.
pub type OpenedChannel = (DataChannel, DataChannelEvents);

/// Opens a data channel to the peer.
///
/// For [`BASE_CHANNEL_LABEL`], call this on the offerer before the pipeline
/// starts playing. For an ability, call it once the peer has granted that
/// ability, on a connection that already has the base channel.
///
/// `webrtcbin` refuses to make a channel while it is in the `NULL` state, so
/// before the pipeline is started bring the element to `READY` first:
/// `webrtcbin.set_state(gst::State::Ready)`.
pub fn create_data_channel(webrtcbin: &gst::Element, label: &str) -> Result<OpenedChannel> {
    if !valid_label(label) {
        return Err(PipelineError::DataChannel(
            "data channel label is not a valid name".to_string(),
        ));
    }
    if webrtcbin.current_state() == gst::State::Null {
        return Err(PipelineError::DataChannel(
            "webrtcbin is in the NULL state; set it to READY before opening a data channel"
                .to_string(),
        ));
    }
    let state = connection_of(webrtcbin);
    if state.labels.lock().unwrap().contains_key(label) {
        return Err(PipelineError::DataChannel(
            "a data channel with this label is already open".to_string(),
        ));
    }
    let channel = webrtcbin
        .emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
            "create-data-channel",
            &[&label, &None::<gst::Structure>],
        )
        .ok_or_else(|| {
            PipelineError::DataChannel(
                "webrtcbin could not create a data channel (are the SCTP elements installed?)"
                    .to_string(),
            )
        })?;
    let Some(number) = hold(&state, &channel, label) else {
        channel.close();
        return Err(PipelineError::DataChannel(
            "a data channel with this label is already open".to_string(),
        ));
    };
    debug!(label, "Opening data channel");
    Ok(wire(channel, label.to_string(), state, number, None))
}

/// Key of the per-connection state kept on a `webrtcbin`. Private to this
/// module.
const CONNECTION_KEY: &str = "openplay-data-channel-state";

/// What this module keeps for one connection.
#[derive(Default)]
struct Connection {
    /// Labels of the data channels open right now, whoever opened them, each
    /// with the number of the channel that holds it.
    labels: Mutex<HashMap<String, u64>>,
    next_channel: AtomicU64,
    /// How many times the peer was refused or cut off. See [`Self::loudly`].
    troubles: AtomicU32,
}

impl Connection {
    /// Frees `label`, but only if channel `number` still holds it. A channel
    /// that is slow to finish closing must not free a label that a newer
    /// channel took in the meantime.
    fn release(&self, label: &str, number: u64) {
        let mut labels = self.labels.lock().unwrap();
        if labels.get(label) == Some(&number) {
            labels.remove(label);
        }
    }

    /// Whether to report this trouble at `warn`. Only the first few on a
    /// connection are: the peer decides how often trouble happens, and must
    /// not be able to fill the log with it.
    fn loudly(&self) -> bool {
        self.troubles.fetch_add(1, Ordering::Relaxed) < TROUBLES_LOGGED_LOUDLY
    }
}

/// Serialises the first use of a `webrtcbin`, so that two callers cannot each
/// make their own state for it.
static FIRST_USE: Mutex<()> = Mutex::new(());

/// Keeps the SCTP library running from the first data channel to the end of
/// the program.
///
/// GStreamer shuts it down when the last connection with data channels is gone
/// and starts it again for the next one. The shutdown fails if a socket is
/// still being freed, GStreamer does not look, and the new start resets the
/// library's state under its own running timer thread: a crash as one cast
/// ends and another begins (`gst_sctp_association_finalize` and
/// `usrsctp_init`, GStreamer 1.28.9). An `sctpdec` that is never stopped
/// counts as a user and carries nothing. The cost is that the library's idle
/// threads stay.
fn keep_sctp_running() {
    static KEEPER: OnceLock<Option<gst::Element>> = OnceLock::new();
    KEEPER.get_or_init(|| {
        // The highest id: `webrtcbin` counts up from 0 (from 1.28) or picks one
        // at random (before).
        let keeper = gst::ElementFactory::make("sctpdec")
            .property("sctp-association-id", 65535u32)
            .build()
            .ok()?;
        if let Err(e) = keeper.set_state(gst::State::Paused) {
            warn!("Could not keep the SCTP library running: {e}");
        }
        Some(keeper)
    });
}

/// The state of this `webrtcbin`, made on first use.
fn connection_of(webrtcbin: &gst::Element) -> Arc<Connection> {
    keep_sctp_running();
    let _one_at_a_time = FIRST_USE.lock().unwrap();
    // SAFETY: `CONNECTION_KEY` is used only here, and only ever with the type
    // `Arc<Connection>`, so the pointer read back has the type that was
    // stored. It is stored once, under `FIRST_USE`, and never replaced, so it
    // is not freed while the element lives. We clone the `Arc` out and keep no
    // reference into the element's data.
    unsafe {
        if let Some(state) = webrtcbin.data::<Arc<Connection>>(CONNECTION_KEY) {
            return state.as_ref().clone();
        }
        let state = Arc::<Connection>::default();
        webrtcbin.set_data(CONNECTION_KEY, state.clone());
        state
    }
}

/// Records `label` as open for as long as `channel` is, and returns the
/// number the channel holds it under. Returns `None`, and records nothing, if
/// a channel with that label is open already.
fn hold(
    state: &Arc<Connection>,
    channel: &gst_webrtc::WebRTCDataChannel,
    label: &str,
) -> Option<u64> {
    let id = state.next_channel.fetch_add(1, Ordering::Relaxed);
    {
        let mut labels = state.labels.lock().unwrap();
        if labels.contains_key(label) {
            return None;
        }
        labels.insert(label.to_string(), id);
    }
    let on_close = {
        let state = Arc::clone(state);
        let label = label.to_string();
        move || state.release(&label, id)
    };
    let release = on_close.clone();
    channel.connect_on_close(move |_| on_close());
    // The channel may have closed before the handler above was connected. Then
    // it will never run, and the label would stay taken for the whole session.
    if matches!(
        channel.ready_state(),
        gst_webrtc::WebRTCDataChannelState::Closing | gst_webrtc::WebRTCDataChannelState::Closed
    ) {
        release();
    }
    Some(id)
}

/// Starts accepting data channels the peer opens.
///
/// `allow` gets the label of each incoming channel and says whether to keep
/// it. A refused channel is closed and dropped. An accepted one is sent on
/// `incoming`. A channel with the label of one that is still open on this
/// connection, opened by either device, is closed. Call this once per
/// `webrtcbin`, before negotiation.
pub fn accept_data_channels<F>(
    webrtcbin: &gst::Element,
    allow: F,
    incoming: mpsc::UnboundedSender<OpenedChannel>,
) where
    F: Fn(&str) -> bool + Send + Sync + 'static,
{
    // Shared with `create_data_channel`: a label we opened ourselves is taken
    // for the peer too.
    let state = connection_of(webrtcbin);

    webrtcbin.connect("on-data-channel", false, move |values| {
        let Ok(channel) = values[1].get::<gst_webrtc::WebRTCDataChannel>() else {
            warn!("on-data-channel gave no channel");
            return None;
        };
        let label = channel.label().map(|l| l.to_string()).unwrap_or_default();
        let ack = Acknowledgement::watch(&channel);

        let held = (valid_label(&label) && allow(&label))
            .then(|| hold(&state, &channel, &label))
            .flatten();
        let Some(number) = held else {
            // The label is the peer's text. Say only how long it was.
            if state.loudly() {
                warn!(
                    label_bytes = label.len(),
                    "Closing a data channel that was not allowed"
                );
            } else {
                debug!(
                    label_bytes = label.len(),
                    "Closing a data channel that was not allowed"
                );
            }
            ack.close(&channel);
            return None;
        };

        debug!(label_bytes = label.len(), "Peer opened a data channel");
        let _ = incoming.send(wire(channel, label, Arc::clone(&state), number, Some(ack)));
        None
    });
}

/// Whether `label` may name a data channel: `a-z`, `0-9` and `_`, starting
/// with a letter, at most [`MAX_LABEL_BYTES`] long.
///
/// This is the rule for an ability name in `openplay-protocol`
/// (`check_ability_kind`), plus [`BASE_CHANNEL_LABEL`], which is a label and
/// not an ability. `tests/data_channel_loopback.rs` runs the same names
/// through both, so the two cannot drift apart.
pub fn valid_label(label: &str) -> bool {
    let mut bytes = label.bytes();
    let starts_with_letter = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    label.len() <= MAX_LABEL_BYTES
        && starts_with_letter
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Connects a channel's signals to a fresh event stream.
fn wire(
    channel: gst_webrtc::WebRTCDataChannel,
    label: String,
    connection: Arc<Connection>,
    number: u64,
    ack: Option<Arc<Acknowledgement>>,
) -> OpenedChannel {
    let label_owner = Arc::clone(&connection);
    let (events, stream) = mpsc::unbounded_channel();
    let queued_bytes = Arc::new(AtomicUsize::new(0));

    // Report `Open` once. A channel the peer made is reported open when our
    // acknowledgement of it has gone out, since until then it refuses to send
    // (see `Acknowledgement`). Our own channel is reported on `on-open`, or at
    // once if it is open already.
    let opened = Arc::new(AtomicBool::new(false));
    let tx = events.clone();
    let report_open = move || {
        if !opened.swap(true, Ordering::SeqCst) {
            let _ = tx.send(DataChannelEvent::Open);
        }
    };
    match &ack {
        Some(ack) => ack.on_sent(report_open),
        None => {
            let on_signal = report_open.clone();
            channel.connect_on_open(move |_| on_signal());
            if channel.ready_state() == gst_webrtc::WebRTCDataChannelState::Open {
                report_open();
            }
        }
    }

    // Set once the channel is closed for breaking a limit. Closing takes a
    // moment, and messages already on their way still arrive; they are dropped.
    let cut_off = Arc::new(AtomicBool::new(false));
    let incoming = Incoming {
        events: events.clone(),
        queued_bytes: Arc::clone(&queued_bytes),
        cut_off,
        connection,
    };
    let handler = incoming.clone();
    channel.connect_on_message_data(move |channel, data| {
        handler.deliver(channel, data.map(|bytes| bytes.as_ref()));
    });
    channel.connect_on_message_string(move |channel, text| {
        incoming.deliver(channel, text.map(str::as_bytes));
    });

    let tx = events.clone();
    channel.connect_on_error(move |_, error| {
        let _ = tx.send(DataChannelEvent::Error(error.message().to_string()));
    });
    channel.connect_on_close(move |_| {
        let _ = events.send(DataChannelEvent::Closed);
    });

    (
        DataChannel {
            inner: channel,
            label,
            connection: label_owner,
            number,
            ack,
        },
        DataChannelEvents {
            stream,
            queued_bytes,
        },
    )
}

/// Where the messages of one channel go, and how much room is left for them.
#[derive(Clone)]
struct Incoming {
    events: mpsc::UnboundedSender<DataChannelEvent>,
    queued_bytes: Arc<AtomicUsize>,
    cut_off: Arc<AtomicBool>,
    connection: Arc<Connection>,
}

impl Incoming {
    /// Passes one message on. Closes the channel if the message is over the
    /// size limit, or if the application has fallen too far behind in reading.
    /// After that nothing more is passed on from this channel.
    fn deliver(&self, channel: &gst_webrtc::WebRTCDataChannel, data: Option<&[u8]>) {
        if self.cut_off.load(Ordering::SeqCst) {
            return;
        }
        // Nobody holds the event stream (the base channel, or a channel kept
        // only to send on): there is nothing to count or deliver, so the
        // message is dropped and the channel stays open. The size limit still
        // applies, so a peer cannot use such a channel as a sink for big
        // messages.
        let nobody_reads = self.events.is_closed();
        let data = data.unwrap_or_default();
        let cost = queue_cost(data.len());
        let problem = if data.len() > MAX_DATA_MESSAGE_BYTES {
            "message over the size limit"
        } else if nobody_reads {
            return;
        } else if !reserve(&self.queued_bytes, cost) {
            "messages arrived faster than they were read"
        } else {
            if self
                .events
                .send(DataChannelEvent::Message(data.to_vec()))
                .is_err()
            {
                // The stream was dropped just now. Give the room back.
                self.queued_bytes.fetch_sub(cost, Ordering::SeqCst);
            }
            return;
        };
        if !self.cut_off.swap(true, Ordering::SeqCst) {
            if self.connection.loudly() {
                warn!(bytes = data.len(), "Closing a data channel: {problem}");
            } else {
                debug!(bytes = data.len(), "Closing a data channel: {problem}");
            }
            let _ = self
                .events
                .send(DataChannelEvent::Error(problem.to_string()));
            channel.close();
        }
    }
}

/// Counts `len` more unread bytes, unless that would pass
/// [`MAX_QUEUED_BYTES`]. Says whether it did.
fn reserve(queued_bytes: &AtomicUsize, len: usize) -> bool {
    // A plain compare-and-swap loop: `fetch_update` is deprecated on new
    // toolchains and its replacement does not exist on the oldest one we build
    // with.
    let mut queued = queued_bytes.load(Ordering::SeqCst);
    loop {
        let Some(total) = queued.checked_add(len).filter(|t| *t <= MAX_QUEUED_BYTES) else {
            return false;
        };
        match queued_bytes.compare_exchange_weak(queued, total, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => return true,
            Err(now) => queued = now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If `webrtcbin` never says the acknowledgement went out, the channel is
    /// still reported open, may send, and a held close still goes through,
    /// once the grace time has passed. A channel on a connection with no peer
    /// never sends anything, so the signal is never raised for it.
    #[test]
    fn a_missed_acknowledgement_is_taken_as_sent_after_the_grace_time() {
        gst::init().expect("GStreamer init");
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .build()
            .expect("webrtcbin");
        webrtcbin
            .set_state(gst::State::Ready)
            .expect("webrtcbin to READY");
        let channel = webrtcbin
            .emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
                "create-data-channel",
                &[&"files", &None::<gst::Structure>],
            )
            .expect("a channel");
        let grace = std::time::Duration::from_millis(300);
        let ack = Acknowledgement::watch_for(&channel, grace);
        let (files, mut events) = wire(
            channel,
            "files".to_string(),
            connection_of(&webrtcbin),
            0,
            Some(Arc::clone(&ack)),
        );

        files.close();
        assert!(!ack.is_sent(), "sends are held until the acknowledgement");
        assert_eq!(
            events.try_recv(),
            None,
            "not open before the acknowledgement"
        );
        assert_eq!(ack.closes.load(Ordering::SeqCst), 0, "the close is held");

        std::thread::sleep(grace + std::time::Duration::from_millis(700));
        assert!(ack.is_sent(), "sends are let through after the grace time");
        assert_eq!(events.try_recv(), Some(DataChannelEvent::Open));
        assert_eq!(
            ack.closes.load(Ordering::SeqCst),
            1,
            "the held close went through"
        );
        let _ = webrtcbin.set_state(gst::State::Null);
    }

    #[test]
    fn labels_follow_the_ability_name_rule() {
        for good in ["openplay", "files", "second_screen", "a1"] {
            assert!(valid_label(good), "{good}");
        }
        let too_long = "a".repeat(MAX_LABEL_BYTES + 1);
        for bad in [
            "", "Files", "my files", "1files", "files\n", "fïles", &too_long,
        ] {
            assert!(!valid_label(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_payload_never_shows_in_debug_output() {
        let event = DataChannelEvent::Message(b"secret clipboard text".to_vec());
        let shown = format!("{event:?}");
        assert_eq!(shown, "Message(21 bytes)");
        let shown = format!("{:?}", DataChannelEvent::Error("secret".to_string()));
        assert!(!shown.contains("secret"));
    }

    #[test]
    fn unread_messages_are_counted_up_to_the_limit_and_no_further() {
        let queued = AtomicUsize::new(0);
        assert!(reserve(&queued, MAX_QUEUED_BYTES - 1));
        assert!(reserve(&queued, 1), "exactly at the limit is allowed");
        assert!(!reserve(&queued, 1), "one byte over is refused");
        assert_eq!(
            queued.load(Ordering::SeqCst),
            MAX_QUEUED_BYTES,
            "a refused message must not be counted"
        );
        assert!(!reserve(&AtomicUsize::new(usize::MAX), 1), "no overflow");
    }

    #[tokio::test]
    async fn reading_a_message_makes_room_for_the_next() {
        let (tx, stream) = mpsc::unbounded_channel();
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let mut events = DataChannelEvents {
            stream,
            queued_bytes: Arc::clone(&queued_bytes),
        };

        let len = MAX_QUEUED_BYTES - QUEUED_MESSAGE_OVERHEAD_BYTES;
        assert!(reserve(&queued_bytes, queue_cost(len)));
        tx.send(DataChannelEvent::Message(vec![0; len])).unwrap();
        tx.send(DataChannelEvent::Closed).unwrap();
        assert!(!reserve(&queued_bytes, 1), "full until something is read");

        assert!(matches!(
            events.recv().await,
            Some(DataChannelEvent::Message(_))
        ));
        assert_eq!(queued_bytes.load(Ordering::SeqCst), 0);
        assert!(reserve(&queued_bytes, 1));
        // Events that are not messages do not change the count.
        assert_eq!(events.try_recv(), Some(DataChannelEvent::Closed));
        assert_eq!(queued_bytes.load(Ordering::SeqCst), 1);
    }

    /// An empty message must cost something, or a peer could queue them
    /// without end.
    #[test]
    fn empty_messages_also_use_up_the_unread_limit() {
        assert!(queue_cost(0) > 0);
        let queued = AtomicUsize::new(0);
        let mut accepted = 0_usize;
        while reserve(&queued, queue_cost(0)) {
            accepted += 1;
            assert!(
                accepted <= MAX_QUEUED_BYTES,
                "empty messages never fill the queue"
            );
        }
        assert_eq!(accepted, MAX_QUEUED_BYTES / QUEUED_MESSAGE_OVERHEAD_BYTES);
    }

    #[test]
    fn only_the_first_few_troubles_on_a_connection_are_logged_loudly() {
        let connection = Connection::default();
        let loud = (0..100).filter(|_| connection.loudly()).count();
        assert_eq!(loud as u32, TROUBLES_LOGGED_LOUDLY);
    }

    #[test]
    fn the_send_buffer_limit_counts_the_message_about_to_be_sent() {
        assert!(!over_buffer_limit(0, MAX_DATA_MESSAGE_BYTES));
        assert!(!over_buffer_limit(MAX_BUFFERED_BYTES - 10, 10));
        assert!(over_buffer_limit(MAX_BUFFERED_BYTES - 10, 11));
        assert!(over_buffer_limit(u64::MAX, 1), "no overflow");
    }
}
