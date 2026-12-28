//! Grants and the ability consent prompt.
//!
//! A grant is (paired device id, ability, scope). [`Abilities`] holds the
//! grants of this device and the one prompt that may be on screen. It follows
//! the cast prompt in `crates/apps/openplay-receiver/src/net/gate.rs`:
//!
//! - one prompt at a time; a second request while it is open gets
//!   [`RequestError::Busy`] and never replaces it;
//! - the name on the prompt is checked with the receiver's rule,
//!   [`openplay_protocol::check_name`], and shown as given;
//! - nothing is granted until a person answers; there is no timeout that
//!   accepts.
//!
//! The pairing itself (Allow, then the 6-digit code) happens before any of
//! this, in the session. This module never sees the code or the secret.
//!
//! Nothing here logs. The display name and device id are not secret, but the
//! module has no reason to write them anywhere.

use std::collections::BTreeMap;

use openplay_crypto::pairing::PairedStore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::Ability;

/// How long a grant lasts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Until the session with that device ends. The default.
    #[default]
    Session,
    /// Until it is stopped or the device is forgotten. Only for abilities
    /// where [`Ability::allows_always`] is true, and only for a remembered
    /// device.
    Always,
}

/// Permission for one paired device to use one ability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub device_id: String,
    pub ability: Ability,
    pub scope: Scope,
}

/// Names one prompt, so an answer meant for one prompt can never be applied
/// to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromptId(u64);

/// The question on screen: `<display name> wants to <ability>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentPrompt {
    id: PromptId,
    device_id: String,
    display_name: String,
    ability: Ability,
    scope: Scope,
}

impl ConsentPrompt {
    pub fn id(&self) -> PromptId {
        self.id
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    /// The name as the device gave it. It passed `check_name`, so it has no
    /// control, bidi or zero-width characters and at most `MAX_NAME_CHARS`.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
    pub fn ability(&self) -> Ability {
        self.ability
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    /// The sentence for the prompt, e.g. "Laptop wants to show its screen
    /// here". For [`Ability::Input`] the name is marked as the sender's own
    /// word, as [`crate::LinkOffer`] does, because that ability lets the
    /// other device act as the user.
    pub fn text(&self) -> String {
        let mark = if self.ability == Ability::Input {
            " (name chosen by the sender)"
        } else {
            ""
        };
        format!(
            "{}{mark} wants to {}",
            self.display_name,
            self.ability.prompt_text()
        )
    }
}

/// Why a request got no prompt.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RequestError {
    /// Another prompt is on screen. It is never replaced.
    #[error("another request is waiting for an answer")]
    Busy,
    /// The display name or device id breaks `check_name`.
    #[error("invalid request: {0}")]
    Invalid(String),
    /// "Always" was asked for an ability that only allows this session.
    #[error("{0:?} can only be allowed for this session")]
    AlwaysNotOffered(Ability),
    /// "Always" was asked by a device that is not remembered.
    #[error("only a remembered device can be allowed always")]
    NotRemembered,
    /// The device already has this ability.
    #[error("already allowed")]
    AlreadyGranted,
}

/// What an answer to a prompt did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Allowed. Tell the device.
    Granted(Grant),
    /// Denied. Tell the device.
    Denied { device_id: String, ability: Ability },
    /// The answer was for a prompt that is no longer on screen. Nothing changed.
    Stale,
}

/// The grants of this device and the one open prompt.
///
/// The app owns one of these, next to its `PairedStore`, and calls:
/// [`request`](Self::request) when a device asks, shows
/// [`prompt`](Self::prompt), passes the person's answer to
/// [`decide`](Self::decide), checks [`is_granted`](Self::is_granted) before
/// acting on any ability data, and calls [`stop`](Self::stop) (Stop on either
/// side), [`end_session`](Self::end_session) and
/// [`forget_device`](Self::forget_device) as those happen.
#[derive(Debug, Clone)]
pub struct Abilities {
    paired: PairedStore,
    grants: BTreeMap<(String, Ability), Scope>,
    prompt: Option<ConsentPrompt>,
    next_prompt: u64,
}

impl Abilities {
    /// Starts with no grants and no open prompt.
    pub fn new(paired: PairedStore) -> Self {
        Self {
            paired,
            grants: BTreeMap::new(),
            prompt: None,
            next_prompt: 0,
        }
    }

    /// A device asks for an ability. On success the prompt is open and must
    /// be shown; nothing is granted yet.
    pub fn request(
        &mut self,
        device_id: &str,
        display_name: &str,
        ability: Ability,
        scope: Scope,
    ) -> Result<&ConsentPrompt, RequestError> {
        let invalid = |e: openplay_protocol::ValidationError| RequestError::Invalid(e.to_string());
        openplay_protocol::check_name("display_name", display_name).map_err(invalid)?;
        openplay_protocol::check_name("device_id", device_id).map_err(invalid)?;
        if scope == Scope::Always {
            if !ability.allows_always() {
                return Err(RequestError::AlwaysNotOffered(ability));
            }
            if !self.is_remembered(device_id) {
                return Err(RequestError::NotRemembered);
            }
        }
        if self.is_granted(device_id, ability) {
            return Err(RequestError::AlreadyGranted);
        }
        if self.prompt.is_some() {
            return Err(RequestError::Busy);
        }
        self.next_prompt += 1;
        Ok(self.prompt.insert(ConsentPrompt {
            id: PromptId(self.next_prompt),
            device_id: device_id.to_string(),
            display_name: display_name.to_string(),
            ability,
            scope,
        }))
    }

    /// The prompt on screen, if any.
    pub fn prompt(&self) -> Option<&ConsentPrompt> {
        self.prompt.as_ref()
    }

    /// The person's answer to prompt `id`. Allow grants exactly what the
    /// prompt showed. An "always" request whose device was forgotten while
    /// the prompt was open is granted for this session only — never more than
    /// was shown.
    pub fn decide(&mut self, id: PromptId, allow: bool) -> Outcome {
        if self.prompt.as_ref().map(|p| p.id) != Some(id) {
            return Outcome::Stale;
        }
        let Some(prompt) = self.prompt.take() else {
            return Outcome::Stale;
        };
        if !allow {
            return Outcome::Denied {
                device_id: prompt.device_id,
                ability: prompt.ability,
            };
        }
        let scope = match prompt.scope {
            Scope::Always if self.is_remembered(&prompt.device_id) => Scope::Always,
            _ => Scope::Session,
        };
        self.grants
            .insert((prompt.device_id.clone(), prompt.ability), scope);
        Outcome::Granted(Grant {
            device_id: prompt.device_id,
            ability: prompt.ability,
            scope,
        })
    }

    /// The device that asked went away: its prompt is removed, so it cannot
    /// leave everyone else stuck on `Busy`. Returns whether one was removed.
    pub fn withdraw(&mut self, device_id: &str) -> bool {
        if self
            .prompt
            .as_ref()
            .is_some_and(|p| p.device_id == device_id)
        {
            self.prompt = None;
            return true;
        }
        false
    }

    /// Whether `device_id` may use `ability` now. Check this before acting on
    /// anything that arrives for an ability.
    pub fn is_granted(&self, device_id: &str, ability: Ability) -> bool {
        self.grants.contains_key(&(device_id.to_string(), ability))
    }

    /// Stop, pressed on either device: the grant is gone, whatever its scope.
    /// Returns whether there was one.
    pub fn stop(&mut self, device_id: &str, ability: Ability) -> bool {
        self.grants
            .remove(&(device_id.to_string(), ability))
            .is_some()
    }

    /// The session with `device_id` ended: its session grants and any prompt
    /// it has open are removed. "Always" grants stay.
    pub fn end_session(&mut self, device_id: &str) {
        self.grants
            .retain(|(device, _), scope| device != device_id || *scope == Scope::Always);
        self.withdraw(device_id);
    }

    /// The device was forgotten (removed from `PairedStore`): every grant it
    /// had, including "always", is removed, and its prompt too.
    pub fn forget_device(&mut self, device_id: &str) {
        self.grants.retain(|(device, _), _| device != device_id);
        self.withdraw(device_id);
    }

    /// Every grant, for a settings page.
    pub fn grants(&self) -> impl Iterator<Item = Grant> + '_ {
        self.grants
            .iter()
            .map(|((device_id, ability), scope)| Grant {
                device_id: device_id.clone(),
                ability: *ability,
                scope: *scope,
            })
    }

    fn is_remembered(&self, device_id: &str) -> bool {
        self.paired.secret(device_id).is_some()
    }
}
