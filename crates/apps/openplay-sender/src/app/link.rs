//! Pick Up in the sender's window: the line on a live OpenPlay cast's card
//! with the box for a link, and the link from a receiver that waits for Open.
//!
//! The waiting link is drawn at the top of the page, one at a time across all
//! casts, and its buttons are off until it has been in view for a moment.

use std::time::Instant;

use egui::{RichText, Vec2};
use openplay_abilities::{validate_link, LinkOffer, LinkPromptId, MAX_LINK_CHARS};
use openplay_ui as theme;

use super::SenderApp;
use crate::control::CastControl;
use crate::pick_up::LinkShare;

/// The link in view: which one, since when, and the pass it was last drawn in.
#[derive(Default)]
pub(super) struct LinkCard {
    shown: Option<(String, LinkPromptId, Instant)>,
    pass: u64,
}

impl LinkCard {
    /// Says that `key`'s link `id` is drawn in `pass`, and whether it has been
    /// in view long enough to be answered. A link that was out of view, on
    /// another page, starts again.
    fn armed(&mut self, key: &str, id: LinkPromptId, pass: u64, now: Instant) -> bool {
        let kept = self.shown.take().filter(|(of, shown, _)| {
            of.as_str() == key && *shown == id && pass <= self.pass.saturating_add(1)
        });
        let shown = kept.unwrap_or_else(|| (key.to_string(), id, now));
        let armed = now.duration_since(shown.2) >= theme::ARM_AFTER;
        self.shown = Some(shown);
        self.pass = pass;
        armed
    }

    /// Which of the waiting links to draw: the one in view for as long as it
    /// waits, else the first.
    fn choose<'a>(&self, waiting: &'a [(String, LinkOffer)]) -> Option<&'a (String, LinkOffer)> {
        let in_view = self.shown.as_ref().and_then(|(key, id, _)| {
            waiting
                .iter()
                .find(|(k, offer)| k == key && offer.id == *id)
        });
        in_view.or_else(|| waiting.first())
    }
}

impl SenderApp {
    /// Whether a receiver's link waits for Open or Dismiss.
    pub fn link_waits(&self) -> bool {
        self.casts
            .iter()
            .any(|c| c.control.pick_up().offer().is_some())
    }

    /// The link that waits, if there is one.
    pub(super) fn link_card(&mut self, ui: &mut egui::Ui) {
        let waiting: Vec<(String, LinkOffer)> = self
            .casts
            .iter()
            .filter_map(|c| Some((c.key.clone(), c.control.pick_up().offer()?.clone())))
            .collect();
        let Some((key, offer)) = self.link_card.choose(&waiting) else {
            self.link_card.shown = None;
            return;
        };
        let Some(cast) = self.casts.iter().find(|c| c.key == *key) else {
            return;
        };
        let pass = ui.ctx().cumulative_pass_nr();
        let armed = self.link_card.armed(key, offer.id, pass, Instant::now());
        if !armed {
            ui.ctx().request_repaint_after(theme::ARM_AFTER);
        }
        if let Some(open) = link_question(ui, &cast.name, offer, cast.control.via_internet(), armed)
        {
            cast.control.pick_up().answer(offer.id, open);
        }
    }
}

/// Draws one waiting link. Gives the answer when a button is pressed.
fn link_question(
    ui: &mut egui::Ui,
    receiver: &str,
    offer: &LinkOffer,
    via_internet: bool,
    armed: bool,
) -> Option<bool> {
    let mut answer = None;
    theme::card(ui, |ui| {
        ui.push_id("pick-up-question", |ui| {
            ui.label(RichText::new("Open this link?").size(18.0).strong());
            ui.label(RichText::new(format!("From {receiver}")).color(theme::MUTED));
            theme::show_link(
                ui,
                &theme::ShownLink {
                    host: &offer.host,
                    url: &offer.url,
                    look_alike: offer.look_alike_warning,
                    local: offer.local_network_warning,
                    via_internet,
                },
            );
            ui.horizontal(|ui| {
                let size = theme::touch_size(ui, Vec2::new(140.0, 36.0));
                for (mark, text, fill, open) in [
                    (theme::Mark::Check, "Open", theme::SUCCESS, true),
                    (theme::Mark::Cross, "Dismiss", theme::DANGER, false),
                ] {
                    if theme::marked_button(ui, mark, text, fill, size, armed).clicked() {
                        answer = Some(open);
                    }
                }
            });
        });
    });
    answer
}

/// The Pick Up line of one cast card. Never drawn for a session for files
/// only.
pub(super) fn link_row(ui: &mut egui::Ui, control: &CastControl) {
    let possible = control.files_possible();
    let status = control.pick_up().status().clone();
    if !possible && status == LinkShare::Off {
        return;
    }
    match &status {
        LinkShare::Off | LinkShare::NotOn(_) => {
            ui.horizontal_wrapped(|ui| {
                if possible && ui.button("Pick Up").clicked() {
                    control.pick_up().start();
                }
                let (text, colour) = match &status {
                    LinkShare::NotOn(why) => (why.as_str(), theme::WARNING),
                    _ => (
                        "Send a web link to the receiver, or get one from it.",
                        theme::MUTED,
                    ),
                };
                ui.label(RichText::new(text).small().color(colour));
            });
        }
        LinkShare::Asking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Waiting for Allow on the receiver, for Pick Up...")
                        .small()
                        .color(theme::MUTED),
                );
                if ui.small_button("Cancel").clicked() {
                    control.pick_up().stop();
                }
            });
        }
        LinkShare::On => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Pick Up is on").small().color(theme::SUCCESS));
                if ui.small_button("Stop").clicked() {
                    control.pick_up().stop();
                }
            });
            // Out of the lock while the box is drawn.
            let mut draft = control.pick_up().take_draft();
            let checked = validate_link(draft.trim());
            let refusal = checked.as_ref().err().map(|e| e.reason());
            let send = theme::link_entry(ui, &mut draft, MAX_LINK_CHARS, refusal, false);
            // Checked again: this frame's typing is in `draft` now.
            match validate_link(draft.trim()) {
                Ok(link) if send => control.pick_up().send(link),
                _ => control.pick_up().keep_draft(draft),
            }
        }
    }
    if control.via_internet() {
        ui.label(
            RichText::new(
                "This cast goes through a relay over the internet. Links cross the \
                 internet.",
            )
            .small()
            .color(theme::WARNING),
        );
    }
    let note = control.pick_up().note().map(str::to_string);
    if let Some(note) = note {
        ui.label(RichText::new(note).small().color(theme::MUTED));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use openplay_abilities::{Abilities, Ability, LinkPrompt, Scope};
    use openplay_crypto::pairing::PairedStore;

    use super::*;

    fn offers(links: &[&str]) -> Vec<LinkOffer> {
        let mut grants = Abilities::new(PairedStore::new(std::path::PathBuf::new()));
        let id = grants
            .request("r", "Board", Ability::Link, Scope::Session)
            .unwrap()
            .id();
        grants.decide(id, true);
        let mut prompt = LinkPrompt::new();
        let mut offer = |raw: &&str| {
            let offer = prompt.offer(&grants, "r", "Board", raw).unwrap();
            prompt.cancel(offer.id);
            offer
        };
        links.iter().map(&mut offer).collect()
    }

    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui));
        });
        let texts = output.shapes.iter().filter_map(|clipped| {
            let egui::Shape::Text(t) = &clipped.shape else {
                return None;
            };
            Some((t.galley.text().to_string(), t.pos))
        });
        texts.collect()
    }

    /// Clicks the button `text` and gives what the question answered.
    fn click(offer: &LinkOffer, text: &str, armed: bool) -> Option<bool> {
        let ctx = egui::Context::default();
        let mut answer = None;
        let mut draw = |events| {
            frame(&ctx, events, |ui| {
                answer = link_question(ui, "Board", offer, false, armed).or(answer)
            })
        };
        let texts = draw(vec![]);
        let at = texts.iter().find(|(t, _)| t == text).unwrap().1 + egui::vec2(4.0, 4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![egui::Event::PointerMoved(at)]);
        draw(vec![button(true)]);
        draw(vec![button(false)]);
        answer
    }

    #[test]
    fn the_buttons_are_dead_until_armed_and_the_host_is_shown() {
        let offer = &offers(&["https://xn--pple-43d.com/login"])[0];
        assert_eq!(click(offer, "Open", false), None);
        assert_eq!(click(offer, "Dismiss", false), None);
        assert_eq!(click(offer, "Open", true), Some(true));
        assert_eq!(click(offer, "Dismiss", true), Some(false));

        let texts = frame(&egui::Context::default(), vec![], |ui| {
            link_question(ui, "Board", offer, false, false);
        });
        let has = |words: &str| texts.iter().any(|(t, _)| t.contains(words));
        assert!(texts.iter().any(|(t, _)| t == "xn--pple-43d.com"));
        assert!(has("https://xn--pple-43d.com/login") && has("may imitate"));
    }

    #[test]
    fn a_link_over_a_relayed_cast_says_so() {
        let offer = &offers(&["https://example.org/"])[0];
        for via_internet in [false, true] {
            let texts = frame(&egui::Context::default(), vec![], |ui| {
                link_question(ui, "Board", offer, via_internet, false);
            });
            let said = texts.iter().any(|(t, _)| t.contains("through a relay"));
            assert_eq!(said, via_internet);
        }
    }

    #[test]
    fn a_link_arms_after_a_moment_in_view_and_again_after_it_was_out_of_view() {
        let offers = offers(&["https://one.example/", "https://two.example/"]);
        let (one, two) = (offers[0].id, offers[1].id);
        let mut card = LinkCard::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!card.armed("a", one, 1, at(0)));
        assert!(!card.armed("a", one, 2, at(799)));
        assert!(card.armed("a", one, 3, at(800)));
        // Another page was open for some passes.
        assert!(!card.armed("a", one, 9, at(5000)));
        assert!(card.armed("a", one, 10, at(5800)));
        // Another link, or another cast's link with the same id.
        assert!(!card.armed("a", two, 11, at(5900)));
        assert!(!card.armed("b", two, 12, at(6800)));
    }

    #[test]
    fn a_link_in_view_is_not_replaced_by_another_casts_link() {
        let offers = offers(&["https://one.example/", "https://two.example/"]);
        let of = |key: &str, n: usize| (key.to_string(), offers[n].clone());
        let mut card = LinkCard::default();
        card.armed("b", offers[1].id, 1, Instant::now());
        let waiting = [of("a", 0), of("b", 1)];
        assert_eq!(card.choose(&waiting).unwrap().0, "b");
        assert_eq!(card.choose(&waiting[..1]).unwrap().0, "a");
    }

    /// What is typed stays while it is no link, and "Send link" is dead.
    #[test]
    fn only_a_checked_link_leaves_the_box() {
        let control = CastControl::new(None);
        control.set_files_possible(true);
        control.pick_up().set_status(LinkShare::On);
        control.pick_up().keep_draft("javascript:alert(1)".into());
        let ctx = egui::Context::default();
        let texts = frame(&ctx, vec![], |ui| link_row(ui, &control));
        assert!(texts
            .iter()
            .any(|(t, _)| t.starts_with("This cannot be sent")));
        assert_eq!(control.pick_up().take_draft(), "javascript:alert(1)");
        assert!(control.pick_up().take_to_send().is_none());

        // Over a relay the card says that links cross the internet.
        control.set_via_internet(true);
        let texts = frame(&ctx, vec![], |ui| link_row(ui, &control));
        assert!(texts.iter().any(|(t, _)| t.contains("cross the internet")));
    }
}
