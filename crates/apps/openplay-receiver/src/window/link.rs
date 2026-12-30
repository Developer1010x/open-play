//! Pick Up on the receiver's screen: the link that waits for Open, and the
//! box a person types or pastes a link into for the other device.
//!
//! The question "send web links to and from this device?" is one of
//! `phone.rs`'s, and the box is drawn in its panel. Open and Dismiss go
//! through `question.rs` like every other question, so they are off for the
//! first moment and touch control is paused while they are up.

use std::collections::HashMap;
use std::time::Instant;

use egui::RichText;
use openplay_abilities::{validate_link, Ability, MAX_LINK_CHARS};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::files::{question_window, two_buttons};
use super::question::Question;
use super::ReceiverWindow;
use crate::net::{LinkPeer, LinkShown, NetHandle, PhoneView};

/// What is typed for each device and not sent yet.
pub(super) type Drafts = HashMap<ConnectionId, String>;

impl ReceiverWindow {
    /// Draws the link that waits, if it is the question on screen.
    pub(super) fn link_overlay(
        &mut self,
        ctx: &egui::Context,
        view: &PhoneView,
        question: Option<Question>,
    ) {
        let (Some(Question::LinkOpen(_, id)), Some(shown)) = (question, &view.link) else {
            return;
        };
        if shown.offer.id == id {
            question_window(ctx, "link-open", |ui| self.link_question(ui, shown));
        }
    }

    fn link_question(&mut self, ui: &mut egui::Ui, shown: &LinkShown) {
        ui.label(RichText::new("Open this link?").size(22.0).strong());
        ui.label(
            RichText::new(format!(
                "From {} (name chosen by the sender)",
                shown.sender_name
            ))
            .color(theme::MUTED),
        );
        theme::show_link(
            ui,
            &theme::ShownLink {
                host: &shown.offer.host,
                url: &shown.offer.url,
                look_alike: shown.offer.look_alike_warning,
                local: shown.offer.local_network_warning,
                via_internet: shown.via_internet,
                height: ui.ctx().screen_rect().height(),
            },
        );
        ui.add_space(4.0);
        let armed = self.questions.armed(Instant::now());
        let (open, dismiss) = two_buttons(ui, "Open", "Dismiss", armed);
        if let Some(net) = &self.net {
            if open || dismiss {
                net.answer_link(shown.connection, shown.offer.id, open);
            }
        }
    }
}

/// One row for each device Pick Up is on with. `controlled` says that a
/// device types and clicks here: then nothing is sent, since it could have
/// pasted this computer's clipboard into the box itself.
pub(super) fn link_rows(
    ui: &mut egui::Ui,
    net: &NetHandle,
    peers: &[LinkPeer],
    drafts: &mut Drafts,
    controlled: bool,
) {
    for peer in peers {
        ui.push_id(("pick-up", peer.connection), |ui| {
            if peer.connected {
                ui.label(RichText::new(format!("Send a link to {}", peer.sender_name)).strong());
                let draft = drafts.entry(peer.connection).or_default();
                let refusal = validate_link(draft.trim()).err().map(|e| e.reason());
                if theme::link_entry(ui, draft, MAX_LINK_CHARS, refusal, controlled) {
                    if let Ok(link) = validate_link(draft.trim()) {
                        net.send_link(peer.connection, link);
                        draft.clear();
                    }
                }
                if controlled {
                    ui.label(
                        RichText::new("Locked while another device controls this computer.")
                            .small()
                            .color(theme::MUTED),
                    );
                }
                if peer.via_internet {
                    ui.label(
                        RichText::new(
                            "This cast comes over the internet, through a relay. Links \
                             cross the internet.",
                        )
                        .small()
                        .color(theme::WARNING),
                    );
                }
            } else {
                ui.label(
                    RichText::new(format!(
                        "Pick Up allowed for {}. Waiting for it to connect.",
                        peer.sender_name
                    ))
                    .strong(),
                );
            }
            if ui.button("Stop Pick Up").clicked() {
                net.stop_phone(peer.connection, Ability::Link);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use openplay_abilities::{Abilities, LinkPrompt, Scope};
    use openplay_common::AppConfig;
    use openplay_crypto::pairing::PairedStore;

    use super::*;
    use crate::net::{InputShown, NetHandle};

    fn shown(raw: &str) -> LinkShown {
        let mut grants = Abilities::new(PairedStore::new(std::path::PathBuf::new()));
        let id = grants
            .request("1", "Guest", Ability::Link, Scope::Session)
            .unwrap()
            .id();
        grants.decide(id, true);
        LinkShown {
            connection: ConnectionId::for_test(1),
            sender_name: "Guest".into(),
            via_internet: false,
            offer: LinkPrompt::new().offer(&grants, "1", "Guest", raw).unwrap(),
        }
    }

    type Texts = Vec<(String, egui::Pos2)>;

    /// Runs one frame of `draw` and gives the texts on screen.
    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        draw: impl FnMut(&egui::Context),
    ) -> Texts {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let texts = ctx.run(input, draw).shapes;
        let texts = texts.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos)),
            _ => None,
        });
        texts.collect()
    }

    /// Finds the button `text` and clicks it.
    fn click(ctx: &egui::Context, text: &str, mut draw: impl FnMut(&egui::Context)) {
        // A new egui window is laid out before it is drawn.
        let at = (0..3)
            .find_map(|_| {
                let texts = frame(ctx, vec![], &mut draw);
                texts.iter().find(|(t, _)| t == text).map(|(_, at)| *at)
            })
            .expect("the button is drawn")
            + egui::vec2(4.0, 4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, vec![egui::Event::PointerMoved(at)], &mut draw);
        frame(ctx, vec![button(true)], &mut draw);
        frame(ctx, vec![button(false)], &mut draw);
    }

    #[test]
    fn open_and_dismiss_are_dead_for_the_first_moment() {
        for (text, up_for, expected) in [
            ("Open", Duration::ZERO, None),
            ("Dismiss", Duration::ZERO, None),
            ("Open", Duration::from_secs(60), Some("open true")),
            ("Dismiss", Duration::from_secs(60), Some("open false")),
        ] {
            let ctx = egui::Context::default();
            let (net, mut sent) = NetHandle::for_test(Default::default());
            let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let link = shown("https://example.org/page");
            let question = Question::LinkOpen(link.connection, link.offer.id);
            let view = PhoneView {
                link: Some(link),
                ..Default::default()
            };
            let since = Instant::now().checked_sub(up_for).unwrap();
            w.questions.show(&[question], since);
            click(&ctx, text, |ctx| w.link_overlay(ctx, &view, Some(question)));
            let answer = std::iter::from_fn(&mut sent).map(|(_, a)| a).next();
            assert_eq!(answer.as_deref(), expected, "{text} after {up_for:?}");
        }
    }

    /// Pick Up stopped, then allowed again in the same cast: the box is empty.
    #[test]
    fn a_typed_link_does_not_come_back_after_a_stop() {
        let ctx = egui::Context::default();
        let (net, _sent) = NetHandle::for_test(Default::default());
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        w.link_drafts
            .insert(ConnectionId::for_test(1), "https://example.org/".into());
        let stopped = PhoneView::default();
        frame(&ctx, vec![], |ctx| w.phone_overlay(ctx, &stopped, None));
        assert!(w.link_drafts.is_empty());
    }

    #[test]
    fn a_link_over_a_relayed_cast_says_so() {
        for via_internet in [false, true] {
            let ctx = egui::Context::default();
            let (net, _sent) = NetHandle::for_test(Default::default());
            let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let link = LinkShown {
                via_internet,
                ..shown("https://example.org/")
            };
            let question = Question::LinkOpen(link.connection, link.offer.id);
            let view = PhoneView {
                link: Some(link),
                ..Default::default()
            };
            let mut texts = Texts::new();
            for _ in 0..3 {
                texts = frame(&ctx, vec![], |ctx| {
                    w.link_overlay(ctx, &view, Some(question))
                });
            }
            let said = texts.iter().any(|(t, _)| t.contains("through a relay"));
            assert_eq!(said, via_internet);
        }
    }

    /// The smallest window, the longest host and every warning: both buttons
    /// stay on screen, and so does the end of the host, which says whose
    /// name it is.
    #[test]
    fn the_buttons_stay_on_screen_whatever_the_link_is() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        theme::apply_touch_sizes(&ctx);
        let (net, _sent) = NetHandle::for_test(Default::default());
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let host = format!("{}xn--pple-43d.local", "www.bank.example.".repeat(13));
        let link = LinkShown {
            via_internet: true,
            ..shown(&format!("https://{host}/{}", "a".repeat(1600)))
        };
        assert!(link.offer.look_alike_warning && link.offer.local_network_warning);
        let question = Question::LinkOpen(link.connection, link.offer.id);
        let view = PhoneView {
            link: Some(link),
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 360.0));
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let draw = |ctx: &egui::Context| w.link_overlay(ctx, &view, Some(question));
            shapes = ctx.run(input, draw).shapes;
        }
        let seen = |text: &str| {
            shapes.iter().any(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    let size = t.galley.size();
                    screen
                        .intersect(c.clip_rect)
                        .contains_rect(egui::Rect::from_min_size(t.pos, size))
                }
                _ => false,
            })
        };
        assert!(
            seen("Open") && seen("Dismiss"),
            "a button is off the screen"
        );
        let end_of_host = shapes.iter().any(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == host => {
                let end = t.pos.y + t.galley.size().y;
                screen.y_range().contains(end) && c.clip_rect.y_range().contains(end - 1.0)
            }
            _ => false,
        });
        assert!(end_of_host, "the end of the host is out of view");
    }

    #[test]
    fn a_typed_link_is_sent_but_not_while_a_device_controls_this_computer() {
        for controlled in [false, true] {
            let ctx = egui::Context::default();
            let (net, mut sent) = NetHandle::for_test(Default::default());
            let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let peer = ConnectionId::for_test(1);
            w.link_drafts.insert(peer, " https://example.org/ ".into());
            let view = PhoneView {
                links: vec![LinkPeer {
                    connection: peer,
                    sender_name: "Guest".into(),
                    connected: true,
                    via_internet: false,
                }],
                input: controlled.then(|| InputShown {
                    connection: peer,
                    text: "Phone controls this computer".into(),
                    paused: false,
                    hint: "",
                    drawn: true,
                }),
                ..Default::default()
            };
            click(&ctx, "Send link", |ctx| w.phone_overlay(ctx, &view, None));
            let links = std::iter::from_fn(&mut sent).map(|(_, a)| a);
            assert_eq!(
                links.collect::<Vec<_>>(),
                if controlled {
                    vec![]
                } else {
                    vec!["https://example.org/".to_string()]
                }
            );
        }
    }
}
