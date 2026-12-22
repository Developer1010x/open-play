//! Carrying the frames of a transfer over a channel that may say "not now".
//!
//! [`Sender`] and [`Receiver`] only produce and take frames. Something has to
//! put those frames on the `files` data channel, and a data channel refuses a
//! message while too much is already waiting to go out. This module is that
//! something: [`Channel`] is the one thing a channel must be able to do, and
//! [`Outbox`] keeps a refused frame and sends it first the next time, so no
//! frame is ever dropped or sent out of order.
//!
//! This crate does not know GStreamer. `openplay-pipeline` implements
//! [`Channel`] for its `DataChannel`.

use std::collections::VecDeque;

use super::receive::Receiver;
use super::send::{SendError, Sender};

/// The label of the data channel a transfer runs on. It is the wire name of
/// the Files ability, which is what the receiver's accept rule asks for.
pub const FILES_CHANNEL_LABEL: &str = "files";

/// Why a channel did not take a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    /// Too much is waiting to go out. Send the same message again later.
    Busy,
    /// The channel is closed or broken. Nothing more can be sent.
    Closed,
}

/// A reliable, ordered channel for whole messages.
pub trait Channel {
    /// Hands one message to the channel. `Ok` means it was taken for sending,
    /// in order; it does not mean the peer has it.
    fn send(&self, message: &[u8]) -> Result<(), ChannelError>;
}

/// How far sending got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flush {
    /// Everything there was to send has been handed to the channel.
    Sent,
    /// The channel is busy. Frames are kept; call again shortly.
    Busy,
    /// The channel is gone. End the transfer.
    Closed,
}

/// Frames waiting for the channel, in order.
#[derive(Default)]
pub struct Outbox {
    waiting: VecDeque<Vec<u8>>,
}

// By hand: the frames hold file names and file bytes.
impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outbox")
            .field("frames", &self.waiting.len())
            .finish()
    }
}

impl Outbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// True if nothing is waiting.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Adds frames to the end of the line. Send them with [`Self::flush`].
    pub fn queue(&mut self, frames: impl IntoIterator<Item = Vec<u8>>) {
        self.waiting.extend(frames);
    }

    /// Sends what is waiting, oldest first, and stops at the first frame the
    /// channel does not take. That frame stays first in line.
    pub fn flush(&mut self, channel: &impl Channel) -> Flush {
        while let Some(frame) = self.waiting.front() {
            match channel.send(frame) {
                Ok(()) => {
                    self.waiting.pop_front();
                }
                Err(ChannelError::Busy) => return Flush::Busy,
                Err(ChannelError::Closed) => return Flush::Closed,
            }
        }
        Flush::Sent
    }

    /// Sends everything the sender has to send right now.
    ///
    /// Call it when the transfer starts, after every frame given to
    /// [`Sender::on_frame`], and again a little later whenever it answered
    /// [`Flush::Busy`]. It takes one frame at a time from the sender, so at
    /// most one frame waits here and the sender's own limit on unconfirmed
    /// bytes still holds.
    ///
    /// `Err` means a file changed after it was hashed. The sender has made a
    /// `cancel` frame; it has been sent, or it waits here: keep calling until
    /// [`Outbox::is_empty`].
    pub fn pump_sender(
        &mut self,
        sender: &mut Sender,
        channel: &impl Channel,
    ) -> Result<Flush, SendError> {
        let mut changed = None;
        let flush = loop {
            match self.flush(channel) {
                Flush::Sent => {}
                other => break other,
            }
            match sender.next_frame() {
                Ok(Some(frame)) => self.waiting.push_back(frame),
                Ok(None) => break Flush::Sent,
                // The cancel frame comes out of the next call.
                Err(error) => changed = Some(error),
            }
        };
        match changed {
            Some(error) => Err(error),
            None => Ok(flush),
        }
    }

    /// Sends everything the receiver wants sent back. Call it after every
    /// call on the [`Receiver`], and again a little later whenever it
    /// answered [`Flush::Busy`].
    pub fn flush_receiver(&mut self, receiver: &mut Receiver, channel: &impl Channel) -> Flush {
        self.waiting.extend(receiver.take_outgoing());
        self.flush(channel)
    }
}
