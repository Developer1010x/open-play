//! Which question is on screen.
//!
//! The cast prompt, the code, "send you files?", "accept these files?" and
//! "share clipboards?", the touch control, camera, notices and links questions, and a
//! link that waits for Open all sit in the middle of the screen with buttons in the same place. So there is
//! one slot for all of them: a question which is visible is never replaced by
//! another one, and the buttons of a new question wait a moment, so that a tap
//! meant for the last one does not answer it.

use std::time::Instant;

use openplay_abilities::{LinkPromptId, PromptId};
use openplay_signaling::ConnectionId;
use openplay_ui::ARM_AFTER;

use crate::net::{ClipboardView, FilesView, PhoneView, Status, TransferStage};

/// Names one question. Two different questions never compare equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    Cast(ConnectionId),
    Code(ConnectionId),
    FilesAsk(ConnectionId, PromptId),
    Offer(ConnectionId, u64),
    ClipboardAsk(ConnectionId, PromptId),
    /// Touch control, Camera Link, Notice Sync or Pick Up.
    PhoneAsk(ConnectionId, PromptId),
    /// A link that waits for Open or Dismiss (Pick Up).
    LinkOpen(ConnectionId, LinkPromptId),
    /// An Apple device's Allow prompt and code, by their ids on this screen.
    AppleCast(u64),
    AppleCode(u64),
}

/// The Apple receiver's question, if one is up. It and an OpenPlay prompt
/// are never up together (`crate::airplay_rx`).
pub(super) fn apple(view: &crate::airplay_rx::AppleView) -> Option<Question> {
    match (&view.ask, &view.code) {
        (Some(ask), _) => Some(Question::AppleCast(ask.id)),
        (None, Some((id, _))) => Some(Question::AppleCode(*id)),
        (None, None) => None,
    }
}

/// The questions waiting for a person, the one to show first at the front.
/// Files and clipboards come only from a device that is casting, so only over
/// video.
pub(super) fn pending(
    status: &Status,
    files: &FilesView,
    clipboard: &ClipboardView,
    phone: &PhoneView,
    streaming: bool,
) -> Vec<Question> {
    let mut waiting = Vec::new();
    match status {
        Status::PendingConsent { connection, .. } => waiting.push(Question::Cast(*connection)),
        Status::ShowingCode { connection, .. } => waiting.push(Question::Code(*connection)),
        Status::Waiting | Status::Failed { .. } => {}
    }
    if streaming {
        if let Some(ask) = &files.ask {
            waiting.push(Question::FilesAsk(ask.connection, ask.prompt));
        }
        if let Some(transfer) = &files.transfer {
            if let TransferStage::Offered { offer, .. } = transfer.stage {
                waiting.push(Question::Offer(transfer.connection, offer));
            }
        }
        if let Some(ask) = &clipboard.ask {
            waiting.push(Question::ClipboardAsk(ask.connection, ask.prompt));
        }
        if let Some(ask) = &phone.ask {
            waiting.push(Question::PhoneAsk(ask.connection, ask.prompt));
        }
        if let Some(link) = &phone.link {
            waiting.push(Question::LinkOpen(link.connection, link.offer.id));
        }
    }
    waiting
}

#[derive(Debug, Default)]
pub(super) struct QuestionSlot {
    shown: Option<(Question, Instant)>,
    /// Counts the questions shown so far.
    number: u64,
}

impl QuestionSlot {
    /// The question to draw now: the one already shown for as long as it is
    /// still waiting, otherwise the first of `waiting`.
    pub(super) fn show(&mut self, waiting: &[Question], now: Instant) -> Option<Question> {
        let kept = self.shown.filter(|(q, _)| waiting.contains(q));
        self.shown = kept.or_else(|| waiting.first().map(|q| (*q, now)));
        if kept.is_none() && self.shown.is_some() {
            self.number += 1;
        }
        self.shown.map(|(q, _)| q)
    }

    /// Another number for every question put on screen, so that each starts
    /// at its top (`page::set_question_number`).
    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// As if the question had been on screen long enough to be answered.
    #[cfg(any(test, feature = "probe"))]
    pub(super) fn arm_for_test(&mut self) {
        if let Some((_, since)) = &mut self.shown {
            *since = Instant::now()
                .checked_sub(ARM_AFTER)
                .expect("a running clock");
        }
    }

    /// Whether the shown question has been up long enough to be answered. Time
    /// while the PC app shows another page counts too.
    pub(super) fn armed(&self, now: Instant) -> bool {
        self.shown
            .is_some_and(|(_, since)| now.duration_since(since) >= ARM_AFTER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> ConnectionId {
        ConnectionId::for_test(n)
    }

    #[test]
    fn a_visible_question_is_not_replaced() {
        let mut slot = QuestionSlot::default();
        let now = Instant::now();
        let offer = Question::Offer(id(1), 1);
        let cast = Question::Cast(id(2));
        assert_eq!(slot.show(&[offer], now), Some(offer));
        // A cast request goes to the front of the list, but not on screen.
        assert_eq!(slot.show(&[cast, offer], now), Some(offer));
        assert_eq!(slot.show(&[cast], now), Some(cast));
        assert_eq!(slot.show(&[], now), None);
    }

    #[test]
    fn a_clipboard_question_takes_its_turn_and_waits_before_it_can_be_answered() {
        // A real prompt id: they are only made by asking.
        let dir = tempfile::tempdir().unwrap();
        let store = openplay_crypto::pairing::PairedStore::new(dir.path().join("paired.json"));
        let prompt = openplay_abilities::Abilities::new(store)
            .request(
                "1",
                "Guest",
                openplay_abilities::Ability::Clipboard,
                openplay_abilities::Scope::Session,
            )
            .unwrap()
            .id();
        let clipboard = ClipboardView {
            ask: Some(crate::net::ClipboardAsk {
                connection: id(1),
                sender_name: "Guest".into(),
                prompt,
                via_internet: false,
            }),
            ..Default::default()
        };
        let files = FilesView::default();
        let question = Question::ClipboardAsk(id(1), prompt);
        assert_eq!(
            pending(
                &Status::Waiting,
                &files,
                &clipboard,
                &PhoneView::default(),
                true
            ),
            [question]
        );
        // Only a device that is casting can ask.
        assert!(pending(
            &Status::Waiting,
            &files,
            &clipboard,
            &PhoneView::default(),
            false
        )
        .is_empty());

        // Behind an offer on screen, then up, with its buttons off at first.
        let mut slot = QuestionSlot::default();
        let start = Instant::now();
        let offer = Question::Offer(id(2), 1);
        slot.show(&[offer], start);
        assert_eq!(slot.show(&[question, offer], start), Some(offer));
        let later = start + ARM_AFTER;
        assert_eq!(slot.show(&[question], later), Some(question));
        assert!(!slot.armed(later));
        assert!(slot.armed(later + ARM_AFTER));
    }

    #[test]
    fn every_new_question_waits_before_it_can_be_answered() {
        let mut slot = QuestionSlot::default();
        let start = Instant::now();
        assert!(!slot.armed(start));
        slot.show(&[Question::Offer(id(1), 1)], start);
        assert!(!slot.armed(start));
        let later = start + ARM_AFTER;
        assert!(slot.armed(later));
        // The same connection offering other files is another question.
        slot.show(&[Question::Offer(id(1), 2)], later);
        assert!(!slot.armed(later));
        // So is the code after Allow.
        slot.show(&[Question::Cast(id(1))], later);
        slot.show(&[Question::Code(id(1))], later + ARM_AFTER);
        assert!(!slot.armed(later + ARM_AFTER));
    }
}
