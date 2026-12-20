//! Lets a Quick Send transfer run on a real data channel.
//!
//! `openplay-abilities` produces and reads the frames of a transfer and knows
//! nothing about GStreamer; it only needs something that can send one message
//! and say "not now" or "closed". This is that, for [`DataChannel`].

use openplay_abilities::quick_send::{Channel, ChannelError};

use crate::data_channel::DataChannel;
use crate::PipelineError;

impl Channel for DataChannel {
    fn send(&self, message: &[u8]) -> Result<(), ChannelError> {
        match DataChannel::send(self, message) {
            Ok(()) => Ok(()),
            Err(PipelineError::DataChannelBusy) => Err(ChannelError::Busy),
            // Not open, refused by webrtcbin, or a message over the size
            // limit (a transfer frame never is): nothing more can be sent.
            Err(_) => Err(ChannelError::Closed),
        }
    }
}
