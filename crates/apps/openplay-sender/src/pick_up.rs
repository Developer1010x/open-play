//! Pick Up (#197): what the window and a running cast share about links. The
//! window asks, answers and sends; `casting/openplay/link.rs` does the work.
//!
//! A link is held here only while something still has to happen to it, and
//! every way out of "on" drops it. `Debug` prints none.

use std::time::{Duration, Instant};

use openplay_abilities::{LinkOffer, LinkPromptId, PickUpLink};

/// How long a sentence about Pick Up stays on the cast card.
const NOTE_TIME: Duration = Duration::from_secs(8);

/// Where Pick Up with this cast's receiver stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LinkShare {
    #[default]
    Off,
    /// Waiting for "Send web links to and from this device?" on the receiver.
    Asking,
    On,
    /// Off, with a sentence for the person.
    NotOn(String),
}

/// Pick Up of one cast, inside its `CastControl`.
#[derive(Default)]
pub struct PickUp {
    status: LinkShare,
    start: bool,
    stop: bool,
    /// What is typed in the box and not sent yet.
    draft: String,
    to_send: Option<PickUpLink>,
    /// The receiver's link that waits for Open or Dismiss.
    offer: Option<LinkOffer>,
    answer: Option<(LinkPromptId, bool)>,
    note: Option<(String, Instant)>,
}

// By hand: three fields hold a link.
impl std::fmt::Debug for PickUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickUp")
            .field("status", &self.status)
            .field("to_send", &self.to_send.is_some())
            .field("offer", &self.offer.is_some())
            .finish_non_exhaustive()
    }
}

impl PickUp {
    pub fn status(&self) -> &LinkShare {
        &self.status
    }

    /// On, and no Stop waits to be carried out.
    fn is_on(&self) -> bool {
        self.status == LinkShare::On && !self.stop
    }

    fn forget_links(&mut self) {
        self.draft = String::new();
        self.to_send = None;
        self.offer = None;
        self.answer = None;
    }

    /// When it is no longer on, for any reason, no link is kept.
    pub fn set_status(&mut self, status: LinkShare) {
        if status != LinkShare::On {
            self.forget_links();
        }
        self.status = status;
    }

    /// "Pick Up" was pressed.
    pub fn start(&mut self) {
        if !matches!(self.status, LinkShare::Asking | LinkShare::On) {
            self.start = true;
        }
    }

    /// Tells the cast that "Pick Up" was pressed, only once.
    pub fn take_start(&mut self) -> bool {
        std::mem::take(&mut self.start)
    }

    /// Stop or Cancel was pressed. No link crosses or opens after it.
    pub fn stop(&mut self) {
        self.stop = true;
        self.forget_links();
    }

    /// Tells the cast about a Stop, only once.
    pub fn take_stop(&mut self) -> bool {
        std::mem::take(&mut self.stop)
    }

    /// Hands the typed text to the window for one frame.
    pub fn take_draft(&mut self) -> String {
        std::mem::take(&mut self.draft)
    }

    /// Keeps the typed text for the next frame, unless it was turned off
    /// meanwhile.
    pub fn keep_draft(&mut self, draft: String) {
        if self.is_on() {
            self.draft = draft;
        }
    }

    /// "Send link" was pressed.
    pub fn send(&mut self, link: PickUpLink) {
        if self.is_on() {
            self.to_send = Some(link);
        }
    }

    pub fn take_to_send(&mut self) -> Option<PickUpLink> {
        self.to_send.take()
    }

    /// Puts a checked link from the receiver up for a person.
    pub fn set_offer(&mut self, offer: LinkOffer) {
        if self.is_on() {
            self.offer = Some(offer);
        }
    }

    pub fn offer(&self) -> Option<&LinkOffer> {
        self.offer.as_ref()
    }

    /// Open or Dismiss was pressed on the link `id`. It goes off the screen
    /// at once, so it is answered once.
    pub fn answer(&mut self, id: LinkPromptId, open: bool) {
        if self.offer.take_if(|o| o.id == id).is_some() {
            self.answer = Some((id, open));
        }
    }

    pub fn take_answer(&mut self) -> Option<(LinkPromptId, bool)> {
        self.answer.take()
    }

    /// Sets the sentence to show for a short while. Never a link.
    pub fn set_note(&mut self, note: String) {
        self.note = Some((note, Instant::now()));
    }

    /// The sentence to show, while it is fresh.
    pub fn note(&self) -> Option<&str> {
        self.note
            .as_ref()
            .filter(|(_, since)| since.elapsed() < NOTE_TIME)
            .map(|(text, _)| text.as_str())
    }

    /// The session is over: it is off, and nothing waits.
    pub fn session_ended(&mut self) {
        self.forget_links();
        self.start = false;
        self.stop = false;
        if matches!(self.status, LinkShare::Asking | LinkShare::On) {
            self.status = LinkShare::Off;
        }
    }
}

#[cfg(test)]
mod tests {
    use openplay_abilities::validate_link;

    use super::*;

    #[test]
    fn nothing_is_taken_unless_it_is_on_and_debug_shows_no_link() {
        let link = validate_link("https://secret.example/token").unwrap();
        let mut p = PickUp::default();
        p.send(link.clone());
        p.keep_draft("https://secret.example/".into());
        assert!(p.take_to_send().is_none() && p.take_draft().is_empty());

        p.set_status(LinkShare::On);
        p.send(link.clone());
        p.keep_draft("https://secret.example/".into());
        assert!(!format!("{p:?}").contains("secret"));
        p.stop();
        assert!(p.take_to_send().is_none() && p.take_draft().is_empty());
        // Between the press and the cast's next round nothing gets in.
        p.send(link.clone());
        assert!(p.take_to_send().is_none());

        p.take_stop();
        p.send(link);
        p.session_ended();
        assert!(p.take_to_send().is_none());
        assert_eq!(*p.status(), LinkShare::Off);
    }
}
