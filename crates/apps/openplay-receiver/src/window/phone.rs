//! Touch control, Camera Link and Notice Sync on the receiver's screen: the
//! question, the "being controlled" and "camera is on" indicators with their
//! Stop buttons, and each device's "Show this phone's notices" switch. The
//! same question and the same corner serve Pick Up (`link.rs`).
//!
//! The indicators are drawn on top of everything else, on every frame, for
//! as long as the session says so. Touch control plays nothing until this
//! window has told the session it drew the indicator.

use std::time::{Duration, Instant};

use egui::{RichText, Vec2};
use openplay_abilities::Ability;
use openplay_ui as theme;

use super::files::{question_window, two_buttons};
use super::question::Question;
use super::ReceiverWindow;
use crate::net::{PhoneAsk, PhoneView};

/// How long a note stays on screen.
const NOTE_TIME: Duration = Duration::from_secs(6);

impl ReceiverWindow {
    /// What to show about the phone abilities.
    pub(super) fn phone_view(&self) -> PhoneView {
        self.net.as_ref().map(|n| n.phone()).unwrap_or_default()
    }

    pub(super) fn phone_overlay(
        &mut self,
        ctx: &egui::Context,
        view: &PhoneView,
        question: Option<Question>,
    ) {
        if self.net.is_none() {
            return;
        }
        if let (Some(Question::PhoneAsk(..)), Some(ask)) = (question, &view.ask) {
            let ask = ask.clone();
            question_window(ctx, "phone-ask", |ui| self.phone_ask(ui, &ask));
        }
        let Some(net) = &self.net else {
            return;
        };
        if let Some(note) = view.note.clone() {
            net.dismiss_phone_note();
            self.phone_note = Some((note, Instant::now()));
        }
        self.phone_note
            .take_if(|(_, since)| since.elapsed() >= NOTE_TIME);

        // The indicators: top of the screen, above everything.
        if view.input.is_some() || view.camera.is_some() {
            egui::Area::new(egui::Id::new("phone-indicators"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 12.0))
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(theme::SURFACE)
                        .stroke(egui::Stroke::new(2.0_f32, theme::WARNING))
                        .show(ui, |ui| {
                            ui.set_max_width(560.0);
                            if let Some(input) = &view.input {
                                ui.label(RichText::new(&input.text).strong().color(theme::WARNING));
                                if input.paused {
                                    ui.label(
                                        RichText::new("Paused while a question is on screen.")
                                            .small()
                                            .color(theme::MUTED),
                                    );
                                }
                                ui.label(RichText::new(input.hint).small().color(theme::MUTED));
                                if stop_button(ui, "Stop control") {
                                    net.stop_phone(input.connection, Ability::Input);
                                }
                                if !input.drawn {
                                    net.input_indicator_drawn(input.connection);
                                }
                            }
                            if let Some(camera) = &view.camera {
                                ui.label(
                                    RichText::new(&camera.text).strong().color(theme::WARNING),
                                );
                                if stop_button(ui, "Stop camera") {
                                    net.stop_phone(camera.connection, Ability::Camera);
                                }
                            }
                        });
                });
        }

        // Before the way out below: a link typed before a Stop must not be
        // there when Pick Up is allowed again.
        self.link_drafts
            .retain(|id, _| view.links.iter().any(|p| p.connection == *id));
        if view.notices.is_empty() && view.links.is_empty() && self.phone_note.is_none() {
            return;
        }
        egui::Window::new("phone-notices")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-16.0, 16.0))
            .show(ctx, |ui| {
                ui.set_width(320.0);
                // The switch lets notices in, so a device that types and
                // clicks here must not reach it: it is off limits while
                // touch control is on. Stop only ever takes access away.
                let controlled = view.input.is_some();
                for peer in &view.notices {
                    ui.label(RichText::new(&peer.sender_name).strong());
                    let mut show = peer.show;
                    let switch = egui::Checkbox::new(&mut show, "Show this phone's notices");
                    if ui.add_enabled(!controlled, switch).changed() {
                        net.show_notices(peer.connection, show);
                    }
                    if controlled {
                        ui.label(
                            RichText::new("Locked while another device controls this computer.")
                                .small()
                                .color(theme::MUTED),
                        );
                    }
                    if stop_button(ui, "Stop notices") {
                        net.stop_phone(peer.connection, Ability::Notices);
                    }
                }
                super::link::link_rows(ui, net, &view.links, &mut self.link_drafts, controlled);
                if let Some((text, _)) = &self.phone_note {
                    ui.label(RichText::new(text).small().color(theme::MUTED));
                }
            });
    }

    fn phone_ask(&mut self, ui: &mut egui::Ui, ask: &PhoneAsk) {
        ui.label(RichText::new(ask.question()).size(22.0).strong());
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(&ask.sender_name)
                        .size(24.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(explanation(ask.ability))
                        .small()
                        .color(theme::MUTED),
                );
                if let Some(line) = ask.device_line() {
                    ui.label(RichText::new(line).small().color(theme::WARNING));
                }
                if ask.via_internet {
                    ui.label(
                        RichText::new(theme::RELAYED_CAST)
                            .small()
                            .color(theme::WARNING),
                    );
                }
            });
        });
        ui.add_space(4.0);
        let (allow, deny) = two_buttons(ui, "Allow", "Deny", self.questions.armed(Instant::now()));
        if let Some(net) = &self.net {
            if allow {
                net.decide_phone(ask, true);
            } else if deny {
                net.decide_phone(ask, false);
            }
        }
    }
}

/// What a yes means, for each question.
fn explanation(ability: Ability) -> &'static str {
    match ability {
        Ability::Input => {
            "For this cast only. It can type and click here. Your desktop asks once \
             more before it starts, and a bar at the top shows it with a Stop button."
        }
        Ability::Camera => {
            "For this cast only. Its picture goes to a virtual camera on this \
             computer while the camera is on."
        }
        Ability::Notices => {
            "For this cast only. Nothing is shown until you turn on \"Show this phone's \
             notices\"; the text is shown on this screen."
        }
        Ability::Link => {
            "For this cast only. Each link it sends is shown here first, and opens only \
             if you press Open. You can send links to it as well."
        }
        _ => "For this cast only.",
    }
}

fn stop_button(ui: &mut egui::Ui, text: &str) -> bool {
    theme::marked_button(
        ui,
        theme::Mark::Stop,
        text,
        theme::DANGER,
        Vec2::new(180.0, theme::TOUCH_TARGET),
        true,
    )
    .clicked()
}
