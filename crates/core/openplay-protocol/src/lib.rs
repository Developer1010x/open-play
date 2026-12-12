//! Wire format of OpenPlay signaling and the connection state machines.
//!
//! [`SignalingMessage`] is the set of JSON messages sent over the WebSocket
//! between sender and receiver: session negotiation, pairing or authentication,
//! SDP and ICE, and then session control. [`SenderStateMachine`] and
//! [`ReceiverStateMachine`] reject illegal transitions, so that a session cannot
//! go into an undefined state.
//!
//! This crate has only data and logic, no I/O. The transport is in
//! `openplay-signaling`.
//!
//! The binaries use the messages but not the state machines. See
//! `docs/protocols.md`.

mod message;
mod state;

pub use message::*;
pub use state::*;
