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
//! # Who may open one
//!
//! This module does not know what has been allowed. The caller passes a rule to
//! [`accept_data_channels`]: a channel from the peer whose label the rule
//! refuses is closed at once and never handed over. The peer chooses the label,
//! so it is treated as hostile text: it is checked, and it is not logged.
//!
//! # Limits
//!
//! One message is at most [`MAX_DATA_MESSAGE_BYTES`], in both directions. A
//! bigger message from the peer closes the channel. Message contents are never
//! logged, at any level.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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

/// Label of the channel the offerer opens before the offer, so that the
/// connection is set up for data from the start.
pub const BASE_CHANNEL_LABEL: &str = "openplay";

/// Longest label accepted from the peer, in bytes.
pub const MAX_LABEL_BYTES: usize = 32;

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

/// One open, or opening, data channel. Cheap to clone.
#[derive(Clone)]
pub struct DataChannel {
    inner: gst_webrtc::WebRTCDataChannel,
    label: String,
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

    /// Sends one message.
    ///
    /// Fails if the message is bigger than [`MAX_DATA_MESSAGE_BYTES`] or the
    /// channel is not open. The channel is ordered and reliable: a message
    /// that is accepted here arrives, whole and in order, or the channel
    /// closes.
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
        self.inner.send_data(Some(&glib::Bytes::from(data)));
        Ok(())
    }

    /// Closes the channel. The peer sees it close too.
    pub fn close(&self) {
        self.inner.close();
    }
}

/// A data channel together with the stream of what happens on it.
pub type OpenedChannel = (DataChannel, mpsc::UnboundedReceiver<DataChannelEvent>);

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
    check_label(label).map_err(PipelineError::DataChannel)?;
    if webrtcbin.current_state() == gst::State::Null {
        return Err(PipelineError::DataChannel(
            "webrtcbin is in the NULL state; set it to READY before opening a data channel"
                .to_string(),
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
    debug!(label, "Opening data channel");
    Ok(wire(channel, label.to_string()))
}

/// Starts accepting data channels the peer opens.
///
/// `allow` gets the label of each incoming channel and says whether to keep
/// it. A refused channel is closed and dropped. An accepted one is sent on
/// `incoming`. Call this once per `webrtcbin`, before negotiation.
pub fn accept_data_channels<F>(
    webrtcbin: &gst::Element,
    allow: F,
    incoming: mpsc::UnboundedSender<OpenedChannel>,
) where
    F: Fn(&str) -> bool + Send + Sync + 'static,
{
    webrtcbin.connect("on-data-channel", false, move |values| {
        let Ok(channel) = values[1].get::<gst_webrtc::WebRTCDataChannel>() else {
            warn!("on-data-channel gave no channel");
            return None;
        };
        let label = channel.label().map(|l| l.to_string()).unwrap_or_default();
        if check_label(&label).is_err() || !allow(&label) {
            // The label is the peer's text. Say only how long it was.
            warn!(
                label_bytes = label.len(),
                "Closing a data channel that was not allowed"
            );
            channel.close();
            return None;
        }
        debug!(label, "Peer opened a data channel");
        let _ = incoming.send(wire(channel, label));
        None
    });
}

/// A label is `a-z`, `0-9` and `_`, starting with a letter, at most
/// [`MAX_LABEL_BYTES`] long: the same rule as an ability name in
/// `openplay-protocol`.
fn check_label(label: &str) -> std::result::Result<(), String> {
    let mut bytes = label.bytes();
    let starts_with_letter = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    if label.len() > MAX_LABEL_BYTES
        || !starts_with_letter
        || !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("data channel label is not a valid name".to_string());
    }
    Ok(())
}

/// Connects a channel's signals to a fresh event stream.
fn wire(channel: gst_webrtc::WebRTCDataChannel, label: String) -> OpenedChannel {
    let (events, stream) = mpsc::unbounded_channel();

    // A channel made by the peer can be open already when it is handed over,
    // and `on-open` may or may not still fire for it. Report `Open` once.
    let opened = Arc::new(AtomicBool::new(false));
    let tx = events.clone();
    let flag = Arc::clone(&opened);
    channel.connect_on_open(move |_| {
        if !flag.swap(true, Ordering::SeqCst) {
            let _ = tx.send(DataChannelEvent::Open);
        }
    });
    if channel.ready_state() == gst_webrtc::WebRTCDataChannelState::Open
        && !opened.swap(true, Ordering::SeqCst)
    {
        let _ = events.send(DataChannelEvent::Open);
    }

    let tx = events.clone();
    channel.connect_on_message_data(move |channel, data| {
        deliver(channel, data.map(|bytes| bytes.as_ref()), &tx);
    });
    let tx = events.clone();
    channel.connect_on_message_string(move |channel, text| {
        deliver(channel, text.map(str::as_bytes), &tx);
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
        },
        stream,
    )
}

/// Passes one message on, or closes the channel if it is over the limit.
fn deliver(
    channel: &gst_webrtc::WebRTCDataChannel,
    data: Option<&[u8]>,
    events: &mpsc::UnboundedSender<DataChannelEvent>,
) {
    let data = data.unwrap_or_default();
    if data.len() > MAX_DATA_MESSAGE_BYTES {
        warn!(
            bytes = data.len(),
            "Peer sent a data channel message over the limit; closing the channel"
        );
        let _ = events.send(DataChannelEvent::Error(
            "message over the size limit".to_string(),
        ));
        channel.close();
        return;
    }
    let _ = events.send(DataChannelEvent::Message(data.to_vec()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_ability_name_rule() {
        for good in ["openplay", "files", "second_screen", "a1"] {
            assert!(check_label(good).is_ok(), "{good}");
        }
        let too_long = "a".repeat(MAX_LABEL_BYTES + 1);
        for bad in [
            "", "Files", "my files", "1files", "files\n", "fïles", &too_long,
        ] {
            assert!(check_label(bad).is_err(), "{bad:?}");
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
}
