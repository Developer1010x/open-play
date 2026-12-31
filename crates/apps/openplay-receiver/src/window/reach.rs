//! Reach on the screen: the switch with its notice, and the ID to give away.
//!
//! EXPERIMENTAL. Off at every start, and not offered in room mode: who may open a
//! shared screen to the internet is not for a passer-by to decide.

use std::time::Instant;

use egui::{RichText, Vec2};
use openplay_common::AppConfig;
use openplay_ui as theme;

use super::page::{panel_width, sized};
use super::video::CONTROLS_TIMEOUT;
use super::{overlay, ReceiverWindow};
use crate::net::{ReachSettings, ReachView};

const LABEL: &str = "Reach (EXPERIMENTAL): receive over the internet";

/// Read before Reach can be turned on, each time.
const NOTICE: &str =
    "This connects through a relay server you choose. It will see your IP address, when you \
     connect and how much data flows, but not what is cast. If you give a STUN server, that \
     one will also see your IP address. Anyone with the ID can ask to cast; you still have \
     to press Allow, and they need the code. It has not been tried across real networks.";

/// What a click asks for.
#[derive(Debug)]
pub(super) enum Ask {
    On(ReachSettings),
    Off,
}

/// The switch and what is typed for it.
#[derive(Default)]
pub(super) struct ReachPanel {
    /// The notice is open.
    pub(super) asking: bool,
    relay: String,
    stun: String,
    error: Option<String>,
    /// What turning it off did.
    off_note: Option<&'static str>,
}

impl ReachPanel {
    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        view: &ReachView,
        config: &AppConfig,
        relayed_cast: bool,
    ) -> Option<Ask> {
        if !matches!(view, ReachView::Off) {
            let off = card(ui, |ui| {
                show_view(ui, view);
                ui.button("Turn Reach off").clicked()
            });
            if off {
                self.off_note = Some(off_note(relayed_cast));
            }
            return off.then_some(Ask::Off);
        }
        if let Some(note) = self.off_note {
            ui.label(RichText::new(note).small().color(theme::MUTED));
        }
        if !self.asking {
            if ui.button(LABEL).clicked() {
                self.asking = true;
                self.error = None;
                self.off_note = None;
                // What was typed last stays, else what the config gives.
                if self.relay.is_empty() {
                    self.relay.clone_from(&config.reach_relay);
                    self.stun.clone_from(&config.reach_stun_server);
                }
            }
            return None;
        }
        card(ui, |ui| self.notice(ui))
    }

    fn notice(&mut self, ui: &mut egui::Ui) -> Option<Ask> {
        ui.label(RichText::new(LABEL).strong());
        ui.label(RichText::new(NOTICE).small().color(theme::TEXT));
        // Each label over its field: side by side they leave a narrow window.
        for (name, text, hint) in [
            ("Relay address", &mut self.relay, "relay.example.org"),
            ("STUN server", &mut self.stun, "none"),
        ] {
            let label = ui.label(name).id;
            let field = egui::TextEdit::singleline(text)
                .hint_text(hint)
                .vertical_align(egui::Align::Center)
                .min_size(theme::touch_size(ui, Vec2::ZERO))
                .desired_width(f32::INFINITY);
            ui.add(field).labelled_by(label);
        }
        ui.label(
            RichText::new(
                "Without a STUN server the cast connects only if the two computers can \
                 already reach each other.",
            )
            .small()
            .color(theme::MUTED),
        );
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(theme::DANGER));
        }
        let mut ask = None;
        ui.horizontal(|ui| {
            let size = theme::touch_size(ui, Vec2::new(140.0, 36.0));
            if theme::primary_button(ui, "Turn Reach on", theme::ACCENT, size, true).clicked() {
                match ReachSettings::parse(&self.relay, &self.stun) {
                    Ok(settings) => {
                        self.asking = false;
                        ask = Some(Ask::On(settings));
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if ui.button("Not now").clicked() {
                self.asking = false;
            }
        });
        ask
    }
}

fn card<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    theme::card(ui, |ui| ui.vertical_centered(contents).inner)
}

fn off_note(relayed_cast: bool) -> &'static str {
    if relayed_cast {
        "Reach is off and its ID no longer works. The cast that came through the relay \
         carries on till you press Stop."
    } else {
        "Reach is off and its ID no longer works."
    }
}

/// The ID, or why there is none now.
fn show_view(ui: &mut egui::Ui, view: &ReachView) {
    let line = |ui: &mut egui::Ui, text: String| {
        ui.label(RichText::new(text).color(theme::MUTED));
    };
    let left = |until: &Instant| until.saturating_duration_since(Instant::now()).as_secs();
    match view {
        ReachView::Off => {}
        ReachView::Connecting => line(ui, "Reach: getting an ID...".into()),
        ReachView::Ready { id, until } => {
            ui.label("Reach ID (EXPERIMENTAL), for one person to cast over the internet");
            ui.label(
                RichText::new(id.to_text())
                    .monospace()
                    .size(sized(ui, 44.0))
                    .strong(),
            );
            let left = left(until);
            line(ui, format!("New ID in {}:{:02}", left / 60, left % 60));
        }
        ReachView::Used => line(
            ui,
            "Reach: the ID was used. A new one comes when that request is answered.".into(),
        ),
        ReachView::Pause { why, until } => {
            line(ui, format!("Reach: {why}. New ID in {} s", left(until)));
        }
        ReachView::Full => line(ui, "Reach: no ID, because the screen is full.".into()),
    }
}

impl ReceiverWindow {
    /// For the waiting page while "More" is closed: the ID and the switch
    /// while Reach is on, and what turning it off did.
    pub(super) fn reach_state(&mut self, ui: &mut egui::Ui) {
        let on = |net: &crate::net::NetHandle| !matches!(net.reach(), ReachView::Off);
        if self.net.as_ref().is_some_and(on) {
            self.reach_ui(ui);
        } else if let Some(note) = self.reach.off_note.filter(|_| !self.config.room_mode) {
            ui.label(RichText::new(note).small().color(theme::MUTED));
        }
    }

    /// The panel under "More".
    pub(super) fn reach_ui(&mut self, ui: &mut egui::Ui) {
        let Some(net) = &self.net else { return };
        if self.config.room_mode {
            return;
        }
        let relayed = net.has_relayed_cast();
        match self.reach.ui(ui, &net.reach(), &self.config, relayed) {
            Some(Ask::On(settings)) => net.reach_on(settings),
            Some(Ask::Off) => net.reach_off(),
            None => {}
        }
    }

    /// While someone casts, the ID and the switch come up with the other controls.
    pub(super) fn reach_overlay(&mut self, ctx: &egui::Context) {
        let on = |net: &crate::net::NetHandle| !matches!(net.reach(), ReachView::Off);
        let note = self.reach.off_note.is_some() && !self.reach.asking;
        if !(self.net.as_ref().is_some_and(on) || note)
            || self.second_screen.is_some()
            || self.last_pointer_move.elapsed() >= CONTROLS_TIMEOUT
        {
            return;
        }
        let corner = egui::Align2::CENTER_TOP;
        // Beside Mute and the volume of the picture, or below them.
        let top = if ctx.screen_rect().width() < 1000.0 {
            72.0
        } else {
            16.0
        };
        overlay(ctx, "reach", corner, [0.0, top], |ui| {
            ui.set_max_width(panel_width(ctx, 440.0));
            self.reach_ui(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Draws the panel once and returns its text and what was asked.
    fn draw(
        panel: &mut ReachPanel,
        ctx: &egui::Context,
        view: &ReachView,
        config: &AppConfig,
        events: Vec<egui::Event>,
    ) -> (Vec<(String, egui::Rect)>, Option<Ask>) {
        let mut asked = None;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                asked = panel.ui(ui, view, config, false);
            });
        });
        let mut texts = Vec::new();
        for clipped in output.shapes {
            if let egui::Shape::Text(text) = clipped.shape {
                let rect = text.visual_bounding_rect();
                texts.push((text.galley.text().to_string(), rect));
            }
        }
        (texts, asked)
    }

    fn click(
        panel: &mut ReachPanel,
        ctx: &egui::Context,
        view: &ReachView,
        config: &AppConfig,
        label: &str,
    ) -> Option<Ask> {
        draw(panel, ctx, view, config, vec![]); // egui needs a frame to lay out
        let (texts, _) = draw(panel, ctx, view, config, vec![]);
        let found = texts.iter().find(|(text, _)| text == label);
        let at = found
            .unwrap_or_else(|| panic!("no {label:?} in {texts:?}"))
            .1
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let events = vec![egui::Event::PointerMoved(at), button(true), button(false)];
        draw(panel, ctx, view, config, events).1
    }

    #[test]
    fn the_notice_comes_first_and_nothing_is_on_without_a_relay_address() {
        let (ctx, config) = (egui::Context::default(), AppConfig::default());
        let mut panel = ReachPanel::default();
        let off = ReachView::Off;
        assert!(click(&mut panel, &ctx, &off, &config, LABEL).is_none());
        let (texts, _) = draw(&mut panel, &ctx, &off, &config, vec![]);
        assert!(texts.iter().any(|(text, _)| text == NOTICE), "{texts:?}");

        assert_eq!(panel.relay, "", "there is no built-in relay");
        assert_eq!(panel.stun, "", "there is no built-in STUN server");
        let asked = click(&mut panel, &ctx, &off, &config, "Turn Reach on");
        assert!(asked.is_none());
        assert!(panel.error.is_some());

        panel.relay = "relay.example.org".into();
        let asked = click(&mut panel, &ctx, &off, &config, "Turn Reach on");
        assert!(matches!(asked, Some(Ask::On(_))));
    }

    #[test]
    fn the_config_only_fills_in_the_address() {
        let ctx = egui::Context::default();
        let config = AppConfig {
            reach_relay: "relay.example.org".into(),
            ..AppConfig::default()
        };
        let mut panel = ReachPanel::default();
        let (_, asked) = draw(&mut panel, &ctx, &ReachView::Off, &config, vec![]);
        assert!(asked.is_none(), "Reach must not turn itself on");
        assert!(click(&mut panel, &ctx, &ReachView::Off, &config, LABEL).is_none());
        assert_eq!(panel.relay, "relay.example.org");
    }

    #[test]
    fn the_id_is_large_and_turning_off_says_what_happens() {
        let (ctx, config) = (egui::Context::default(), AppConfig::default());
        let mut panel = ReachPanel::default();
        let id = openplay_reach::ReachId::random();
        let ready = ReachView::Ready {
            id: id.clone(),
            until: Instant::now() + Duration::from_secs(600),
        };
        draw(&mut panel, &ctx, &ready, &config, vec![]);
        let (texts, _) = draw(&mut panel, &ctx, &ready, &config, vec![]);
        let shown = texts.iter().find(|(text, _)| *text == id.to_text());
        assert!(shown.expect("the ID is not shown").1.height() > 30.0);
        assert!(texts.iter().any(|(t, _)| t.starts_with("New ID in 9:")));

        let asked = click(&mut panel, &ctx, &ready, &config, "Turn Reach off");
        assert!(matches!(asked, Some(Ask::Off)));
        let (texts, _) = draw(&mut panel, &ctx, &ReachView::Off, &config, vec![]);
        assert!(texts.iter().any(|(text, _)| text == off_note(false)));
        assert!(off_note(true).contains("carries on"));
        // It names the button there is over the picture.
        let button = format!("press {}.", super::super::video::STOP);
        assert!(off_note(true).contains(&button), "{}", off_note(true));
    }

    /// The person at the screen must see that it is not someone in the building.
    #[test]
    fn the_prompt_says_when_a_request_came_through_a_relay() {
        let ctx = egui::Context::default();
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), None, false);
        let id = openplay_signaling::ConnectionId::for_test(1);
        for via_relay in [true, false] {
            window.remember = true; // must not carry over to a relayed sender
            let mut prompt = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    window.consent(ui, "Someone", id, via_relay, false)
                });
            };
            let _ = ctx.run(Default::default(), &mut prompt);
            let output = ctx.run(Default::default(), &mut prompt);
            let has = |wanted: &str| {
                output.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Text(text)
                        if text.galley.text().contains(wanted))
                })
            };
            assert!(has("Allow") && has("Deny"));
            assert_eq!(has("NOT from this network"), via_relay);
            assert_eq!(has("Remember this device"), !via_relay);
            assert_eq!(window.remember, !via_relay);
        }
    }

    /// L1. The code page repeats that the sender is on the internet.
    #[test]
    fn the_code_page_says_when_the_sender_came_through_a_relay() {
        let ctx = egui::Context::default();
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), None, false);
        let id = openplay_signaling::ConnectionId::for_test(1);
        for via_relay in [true, false] {
            let mut page = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    window.code(ui, "Someone", "123456", id, via_relay)
                });
            };
            let output = ctx.run(Default::default(), &mut page);
            let relay_line = output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text)
                    if text.galley.text().contains("through a relay"))
            });
            assert_eq!(relay_line, via_relay);
        }
    }
}
