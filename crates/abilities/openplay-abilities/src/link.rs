//! Pick Up: a link sent from another device, shown to a person, opened only
//! after they say yes.
//!
//! Two parts, neither carrying anything over a network:
//!
//! - [`validate_link`] turns untrusted text into a [`PickUpLink`], or refuses
//!   it. Whatever transport later carries the text calls this first.
//! - [`LinkPrompt`] holds the one incoming link waiting for a decision. A
//!   grant of [`Ability::Link`] lets a device *ask*; it never opens anything.
//!   Every link gets its own prompt, even under an "always" grant. There is no
//!   timeout: the exits are a person's decision, [`LinkPrompt::cancel`], or
//!   [`LinkPrompt::end_session`].
//!
//! **Privacy:** no type here prints a link in `Debug`, and nothing logs.
//!
//! **Look-alike hosts:** the host is shown in the form the `url` crate
//! normalises it to (lowercase, punycode `xn--` for non-ASCII names, dotted
//! form for integer IPs such as `http://2130706433/`, which becomes
//! `127.0.0.1`). That normalised form is also what is opened, so what the
//! person reads is what the browser gets. A name with an `xn--` label is
//! flagged ([`PickUpLink::is_idn`]). The Unicode form is not shown: that needs
//! the `idna` crate, which is not a direct dependency.

use thiserror::Error;
use url::{Host, Url};

use crate::platform::{ServiceError, UrlOpener};
use crate::{Abilities, Ability};

/// Longest link text accepted, in characters, checked before parsing.
pub const MAX_LINK_CHARS: usize = 2048;

/// Why a link was refused. Never holds the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LinkError {
    #[error("the link is too long")]
    TooLong,
    #[error("the link has a space, control, hidden or direction-changing character")]
    HiddenCharacter,
    #[error("the link is not a valid web address")]
    Malformed,
    #[error("only http and https links can be opened")]
    Scheme,
    #[error("the link has no host")]
    NoHost,
    #[error("a link with a user name or password is refused")]
    Userinfo,
}

impl LinkError {
    /// The same text as `Display`, as a `&'static str`.
    pub fn reason(self) -> &'static str {
        match self {
            LinkError::TooLong => "the link is too long",
            LinkError::HiddenCharacter => {
                "the link has a space, control, hidden or direction-changing character"
            }
            LinkError::Malformed => "the link is not a valid web address",
            LinkError::Scheme => "only http and https links can be opened",
            LinkError::NoHost => "the link has no host",
            LinkError::Userinfo => "a link with a user name or password is refused",
        }
    }
}

/// A checked link. `url` is the normalised form: open this, never the raw text.
#[derive(Clone, PartialEq, Eq)]
pub struct PickUpLink {
    url: Url,
    host: String,
    idn: bool,
    local: bool,
}

impl PickUpLink {
    /// The normalised link to open.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The full host as shown on the prompt (punycode for non-ASCII names),
    /// with the port when the link names one.
    pub fn display_host(&self) -> &str {
        &self.host
    }

    /// True when a label of the host is `xn--`: an international name that
    /// may imitate another one. Show the `xn--` form with a warning.
    pub fn is_idn(&self) -> bool {
        self.idn
    }

    /// True when the host is this computer or a private network address
    /// (loopback, private, link-local, `localhost`, `.local`): opening it
    /// reaches a device or service on the person's own network.
    pub fn is_local_address(&self) -> bool {
        self.local
    }
}

impl std::fmt::Debug for PickUpLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PickUpLink { .. }")
    }
}

/// Checks text received from another device.
pub fn validate_link(raw: &str) -> Result<PickUpLink, LinkError> {
    if raw.chars().take(MAX_LINK_CHARS + 1).count() > MAX_LINK_CHARS {
        return Err(LinkError::TooLong);
    }
    if raw
        .chars()
        .any(|c| c.is_whitespace() || openplay_protocol::is_hidden_or_misleading(c))
    {
        return Err(LinkError::HiddenCharacter);
    }
    let url = Url::parse(raw).map_err(|_| LinkError::Malformed)?;
    // Normalising can make the text longer (a non-ASCII path becomes %XX), and
    // the opener checks this longer form again. Check it here too, so a link
    // which gets a prompt is one that can open.
    if url.as_str().chars().count() > MAX_LINK_CHARS {
        return Err(LinkError::TooLong);
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(LinkError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(LinkError::Userinfo);
    }
    let (mut host, local) = match url.host() {
        None => return Err(LinkError::NoHost),
        Some(Host::Domain("")) => return Err(LinkError::NoHost),
        Some(Host::Domain(d)) => (d.to_string(), is_local_name(d)),
        Some(Host::Ipv4(ip)) => (
            ip.to_string(),
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified(),
        ),
        Some(Host::Ipv6(ip)) => (
            Host::<&str>::Ipv6(ip).to_string(),
            ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80,
        ),
    };
    let idn = host.split('.').any(|l| l.starts_with("xn--"));
    if let Some(port) = url.port() {
        host = format!("{host}:{port}");
    }
    Ok(PickUpLink {
        url,
        host,
        idn,
        local,
    })
}

/// Names which reach this computer or the local network.
fn is_local_name(domain: &str) -> bool {
    let d = domain.trim_end_matches('.');
    d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local")
}

/// Names one pending link. A decision for any other id changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkPromptId(u64);

/// What to put on screen for a pending link.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkOffer {
    pub id: LinkPromptId,
    /// "<name> wants to open <host>", with the name marked as the sender's
    /// own word.
    pub text: String,
    /// The full normalised link, to show under the text.
    pub url: String,
    /// The host has an `xn--` label: show a look-alike warning.
    pub look_alike_warning: bool,
    /// The host is on this computer or the local network: say so.
    pub local_network_warning: bool,
}

impl std::fmt::Debug for LinkOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkOffer { .. }")
    }
}

/// Why an incoming link got no prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OfferError {
    /// Another link is waiting for an answer. It is never replaced.
    #[error("another link is waiting for an answer")]
    Busy,
    /// The device has no [`Ability::Link`] grant.
    #[error("this device may not send links")]
    NotGranted,
    /// The sender's name or device id fails the receiver's name rule.
    #[error("the sender's name or id is not acceptable")]
    InvalidName,
    #[error(transparent)]
    InvalidLink(#[from] LinkError),
}

/// What a decision did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOutcome {
    /// The opener was called once with the link.
    Opened,
    /// Allowed, but the system did not open it.
    OpenFailed(ServiceError),
    /// Denied, or the grant was stopped meanwhile. Nothing was opened.
    Dismissed,
    /// No such pending link (answered, cancelled or never existed).
    Stale,
}

struct Pending {
    id: LinkPromptId,
    device_id: String,
    link: PickUpLink,
}

/// The one incoming link waiting for a person.
#[derive(Default)]
pub struct LinkPrompt {
    pending: Option<Pending>,
    next_id: u64,
}

impl std::fmt::Debug for LinkPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkPrompt { .. }")
    }
}

impl LinkPrompt {
    pub fn new() -> Self {
        Self::default()
    }

    /// True while a link waits for an answer.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// A device sends a link. Needs the device's `Link` grant, and still
    /// asks the person: a grant never opens anything by itself.
    pub fn offer(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        display_name: &str,
        raw: &str,
    ) -> Result<LinkOffer, OfferError> {
        if !abilities.is_granted(device_id, Ability::Link) {
            return Err(OfferError::NotGranted);
        }
        if self.pending.is_some() {
            return Err(OfferError::Busy);
        }
        openplay_protocol::check_name("display_name", display_name)
            .and_then(|()| openplay_protocol::check_name("device_id", device_id))
            .map_err(|_| OfferError::InvalidName)?;
        let link = validate_link(raw)?;
        self.next_id += 1;
        let id = LinkPromptId(self.next_id);
        let offer = LinkOffer {
            id,
            text: format!(
                "{display_name} (name chosen by the sender) wants to open {}",
                link.display_host()
            ),
            url: link.url().to_string(),
            look_alike_warning: link.is_idn(),
            local_network_warning: link.is_local_address(),
        };
        self.pending = Some(Pending {
            id,
            device_id: device_id.to_string(),
            link,
        });
        Ok(offer)
    }

    /// The person answered. Allow opens the link once and forgets it. The
    /// grant is checked again, so a Stop pressed meanwhile wins.
    pub async fn decide<O: UrlOpener>(
        &mut self,
        abilities: &Abilities,
        opener: &O,
        id: LinkPromptId,
        allow: bool,
    ) -> LinkOutcome {
        let Some(pending) = self.pending.take_if(|p| p.id == id) else {
            return LinkOutcome::Stale;
        };
        if !allow || !abilities.is_granted(&pending.device_id, Ability::Link) {
            return LinkOutcome::Dismissed;
        }
        match opener.open_url(pending.link.url()).await {
            Ok(()) => LinkOutcome::Opened,
            Err(e) => LinkOutcome::OpenFailed(e),
        }
    }

    /// The sender withdrew the link. True if it was the pending one.
    pub fn cancel(&mut self, id: LinkPromptId) -> bool {
        self.pending.take_if(|p| p.id == id).is_some()
    }

    /// The session with `device_id` ended: its pending link goes. Another
    /// device's link stays.
    pub fn end_session(&mut self, device_id: &str) {
        self.pending.take_if(|p| p.device_id == device_id);
    }
}
