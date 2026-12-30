//! Abilities, grants, the ability consent prompt, and the OS service traits.
//!
//! Foundation F1 and F4 of the plan book. A paired device asks for one
//! [`Ability`] at a time; a person answers one [`ConsentPrompt`] at a time;
//! an Allow becomes a [`Grant`] for this session unless "always" was asked and
//! the ability permits it (only [`Ability::Link`] and [`Ability::Files`]).
//! Stop on either device revokes. See `README.md` for how the apps call it.
//!
//! What this crate does not do: carry anything over the network (the data
//! channels and the protocol v3 envelope are separate jobs), show any UI, or
//! pair devices (that stays in `openplay_crypto::pairing`).

mod ability;
pub mod camera_link;
pub mod clipboard;
mod grants;
pub mod input;
mod link;
pub mod notice_sync;
pub mod platform;
pub mod quick_send;

pub use link::{
    validate_link, LinkAnswer, LinkArrival, LinkError, LinkOffer, LinkOutcome, LinkPipe,
    LinkPrompt, LinkPromptId, LinkSendError, OfferError, PickUpLink, LINK_CHANNEL_LABEL,
    MAX_BAD_LINKS_IN_A_ROW, MAX_DISMISSED_LINKS_IN_A_ROW, MAX_LIMITED_LINKS_IN_A_ROW,
    MAX_LINK_BYTES, MAX_LINK_CHARS,
};

pub use ability::Ability;
pub use grants::{Abilities, ConsentPrompt, Grant, Outcome, PromptId, RequestError, Scope};
