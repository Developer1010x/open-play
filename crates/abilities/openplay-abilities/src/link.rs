//! Pick Up: a link sent from another device, shown to a person, opened only
//! after they say yes.
//!
//! Three parts, none of which opens a connection:
//!
//! - [`validate_link`] turns untrusted text into a [`PickUpLink`], or refuses
//!   it. Whatever transport later carries the text calls this first.
//! - [`LinkPrompt`] holds the one incoming link waiting for a decision. A
//!   grant of [`Ability::Link`] lets a device *ask*; it never opens anything.
//!   Every link gets its own prompt, even under an "always" grant. There is no
//!   timeout: the exits are a person's decision, [`LinkPrompt::cancel`], or
//!   [`LinkPrompt::end_session`].
//! - [`LinkPipe`] is one end of the `link` data channel: one message is one
//!   link as UTF-8 text, with nothing around it and no reply. It limits how
//!   often links cross, and says when a channel must be closed.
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

use std::net::Ipv4Addr;

use thiserror::Error;
use url::{Host, Url};

use crate::clipboard::RateLimit;
use crate::input::Millis;
use crate::platform::{ServiceError, UrlOpener};
use crate::{Abilities, Ability};

/// Label of Pick Up's data channel, and its name in an ability message.
pub const LINK_CHANNEL_LABEL: &str = "link";

/// Longest link text accepted, in characters, checked before parsing.
pub const MAX_LINK_CHARS: usize = 2048;

/// Longest message accepted on the `link` channel: [`MAX_LINK_CHARS`]
/// characters are never more than this in UTF-8. A longer one is not read.
pub const MAX_LINK_BYTES: usize = MAX_LINK_CHARS * 4;

/// Longest host name, without a final dot: the limit of DNS.
const MAX_HOST_CHARS: usize = 253;

/// Refused links in a row before the channel is closed for good: a device
/// that checks its links before sending, as OpenPlay's do, sends none.
pub const MAX_BAD_LINKS_IN_A_ROW: u32 = 3;

/// Links in a row that a person dismissed before the ability is stopped, so
/// that a device cannot keep a question on the screen.
pub const MAX_DISMISSED_LINKS_IN_A_ROW: u32 = 3;

/// Links in a row over the rate limit before the channel is closed. The
/// device may ask again.
pub const MAX_LIMITED_LINKS_IN_A_ROW: u32 = 20;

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
    ///
    /// The shared vectors (`fixtures/links/pickup.json`) pin this answer, and
    /// the Android app gives the same one. A prompt warns for more:
    /// [`Self::may_reach_local_network`].
    pub fn is_local_address(&self) -> bool {
        self.local
    }

    /// [`Self::is_local_address`], and other ways to get there: an IPv4
    /// address written as IPv6, the shared range of carriers and VPNs
    /// (100.64.0.0/10), and a name of one word, which is looked up on the
    /// local network.
    pub fn may_reach_local_network(&self) -> bool {
        self.local
            || match self.url.host() {
                Some(Host::Domain(d)) => !d.trim_end_matches('.').contains('.'),
                Some(Host::Ipv4(ip)) => is_shared_ipv4(ip),
                Some(Host::Ipv6(ip)) => ip
                    .to_ipv4_mapped()
                    .is_some_and(|ip| is_local_ipv4(ip) || is_shared_ipv4(ip)),
                None => false,
            }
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
        Some(Host::Domain(d)) if d.trim_end_matches('.').len() > MAX_HOST_CHARS => {
            return Err(LinkError::TooLong)
        }
        Some(Host::Domain(d)) => (d.to_string(), is_local_name(d)),
        Some(Host::Ipv4(ip)) => (ip.to_string(), is_local_ipv4(ip)),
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

fn is_local_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

/// 100.64.0.0/10.
fn is_shared_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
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
    /// `<name> wants to open <host>`, with the name marked as the sender's
    /// own word.
    pub text: String,
    /// The full host, as in `text`, to show large.
    pub host: String,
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

/// The person's answer, for the caller to carry out. Unlike [`LinkOutcome`]
/// nothing was opened yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkAnswer {
    /// Open this link, once. The prompt has forgotten it.
    Open(PickUpLink),
    /// As [`LinkOutcome::Dismissed`].
    Dismissed,
    /// As [`LinkOutcome::Stale`].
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
            host: link.display_host().to_string(),
            url: link.url().to_string(),
            look_alike_warning: link.is_idn(),
            local_network_warning: link.may_reach_local_network(),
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
        match self.answer(abilities, id, allow) {
            LinkAnswer::Stale => LinkOutcome::Stale,
            LinkAnswer::Dismissed => LinkOutcome::Dismissed,
            LinkAnswer::Open(link) => match opener.open_url(link.url()).await {
                Ok(()) => LinkOutcome::Opened,
                Err(e) => LinkOutcome::OpenFailed(e),
            },
        }
    }

    /// [`Self::decide`] for a caller that must not hold this prompt while the
    /// system opens the link (a portal may ask first, for as long as it
    /// likes): the link comes out here and the caller opens it.
    pub fn answer(&mut self, abilities: &Abilities, id: LinkPromptId, allow: bool) -> LinkAnswer {
        let Some(pending) = self.pending.take_if(|p| p.id == id) else {
            return LinkAnswer::Stale;
        };
        if !allow || !abilities.is_granted(&pending.device_id, Ability::Link) {
            return LinkAnswer::Dismissed;
        }
        LinkAnswer::Open(pending.link)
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

/// What a message on the `link` channel led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkArrival {
    /// Show this to the person.
    Prompt(LinkOffer),
    /// Another link waits for an answer. This one is dropped, and that is not
    /// the sender's fault.
    Busy,
    /// Not a link that may be shown, with the reason. Never the link.
    Refused(&'static str),
    /// Dropped: too many in a short time, or links were just stopped.
    Dropped,
    /// Close the channel. After [`MAX_BAD_LINKS_IN_A_ROW`] the device is not
    /// to be asked about again in this session.
    CloseChannel { ask_again: bool },
}

/// Why a link was not sent. Never holds the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LinkSendError {
    #[error("Links are not shared with that device.")]
    NotGranted,
    #[error("Too many links in a short time. Wait a few seconds.")]
    RateLimited,
}

/// One end of one `link` data channel: 5 links in 10 seconds in each
/// direction, on the caller's clock (the limit of Shared Clipboard).
#[derive(Debug, Default)]
pub struct LinkPipe {
    out_rate: RateLimit,
    in_rate: RateLimit,
    bad_in_a_row: u32,
    limited_in_a_row: u32,
}

impl LinkPipe {
    pub fn new() -> Self {
        Self::default()
    }

    /// The one message that carries `link`. The other end checks it again.
    pub fn send(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        link: &PickUpLink,
        now: Millis,
    ) -> Result<Vec<u8>, LinkSendError> {
        if !abilities.is_granted(device_id, Ability::Link) {
            return Err(LinkSendError::NotGranted);
        }
        if !self.out_rate.allow(now) {
            return Err(LinkSendError::RateLimited);
        }
        Ok(link.url().as_str().as_bytes().to_vec())
    }

    /// One message from the device. Every link goes through
    /// [`LinkPrompt::offer`], so none is shown before it is checked.
    pub fn on_message(
        &mut self,
        prompt: &mut LinkPrompt,
        abilities: &Abilities,
        device_id: &str,
        display_name: &str,
        message: &[u8],
        now: Millis,
    ) -> LinkArrival {
        if !self.in_rate.allow(now) {
            self.limited_in_a_row += 1;
            if self.limited_in_a_row >= MAX_LIMITED_LINKS_IN_A_ROW {
                return LinkArrival::CloseChannel { ask_again: true };
            }
            return LinkArrival::Dropped;
        }
        self.limited_in_a_row = 0;
        let offered = if message.len() > MAX_LINK_BYTES {
            Err(LinkError::TooLong.into())
        } else {
            std::str::from_utf8(message)
                .map_err(|_| LinkError::Malformed.into())
                .and_then(|raw| prompt.offer(abilities, device_id, display_name, raw))
        };
        let reason = match offered {
            Ok(offer) => {
                self.bad_in_a_row = 0;
                return LinkArrival::Prompt(offer);
            }
            Err(OfferError::Busy) => return LinkArrival::Busy,
            Err(OfferError::NotGranted) => return LinkArrival::Dropped,
            Err(OfferError::InvalidName) => "the device's name is not acceptable",
            Err(OfferError::InvalidLink(e)) => e.reason(),
        };
        self.bad_in_a_row += 1;
        if self.bad_in_a_row >= MAX_BAD_LINKS_IN_A_ROW {
            return LinkArrival::CloseChannel { ask_again: false };
        }
        LinkArrival::Refused(reason)
    }
}
