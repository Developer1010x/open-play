//! The consent prompt and the code page.
//!
//! These are the gates between a stranger on the network and this screen, so
//! they live on their own: a change to them shows up by itself in review.

use std::time::Instant;

use egui::{RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui::{self as theme, Mark};

use super::ReceiverWindow;
use crate::net::Status;

/// Shown on the prompt for a sender which came through a relay.
pub(super) const VIA_RELAY: &str =
    "This request came over the internet, through a relay. It is NOT from this network. \
     Allow it only if you gave someone the Reach ID.";

/// Shown with the code for a sender which came through a relay.
const CODE_VIA_RELAY: &str = "This device is on the internet and came through a relay.";

impl ReceiverWindow {
    /// Approval prompt.
    ///
    /// This is the first gate between a stranger on the network and this screen, so
    /// it shows the sender's name and by default nothing happens. Approval must
    /// always be a clear action by a person, never a timeout which accepts. The code
    /// check comes after this.
    pub(super) fn consent(
        &mut self,
        ui: &mut egui::Ui,
        sender_name: &str,
        connection: ConnectionId,
        via_relay: bool,
        files_only: bool,
    ) {
        // The sender says which of the two it asks for, and the session is
        // held to it: one approved for files is ended if it offers a picture
        // or sound (`handle_offer`).
        let (question, detail) = if files_only {
            (
                "Allow this device to connect to send files?",
                Some("It will not show its screen. You are asked again before any file is saved."),
            )
        } else {
            ("Allow this device to cast?", None)
        };
        ui.label(RichText::new(question).size(24.0).strong());
        if let Some(detail) = detail {
            ui.label(RichText::new(detail).color(theme::MUTED));
        }
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(sender_name)
                        .size(26.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                // Read from across a meeting room in room mode.
                let warning = RichText::new(
                    "The name is chosen by the sender. Allow only a device you know.",
                );
                let warning = if self.room.is_some() {
                    warning.size(20.0)
                } else {
                    warning.small()
                };
                ui.label(warning.color(theme::MUTED));
            });
        });
        if via_relay {
            // On this network, being here says a little about who asks. Over a relay
            // it can be anyone who has the ID.
            ui.label(RichText::new(VIA_RELAY).strong().color(theme::WARNING));
            // A sender over Reach never keeps a secret, so there is nothing to
            // remember it by: it needs the code each time.
            self.remember = false;
        } else {
            ui.checkbox(
                &mut self.remember,
                "Remember this device (no code next time)",
            );
        }
        ui.add_space(4.0);
        let armed = self.questions.armed(Instant::now());
        ui.horizontal(|ui| {
            let button = Vec2::new(140.0, theme::TOUCH_TARGET);
            ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
            if theme::marked_button(ui, Mark::Check, "Allow", theme::SUCCESS, button, armed)
                .clicked()
            {
                self.decide(connection, true);
            }
            ui.add_space(8.0);
            if theme::marked_button(ui, Mark::Cross, "Deny", theme::DANGER, button, armed).clicked()
            {
                self.decide(connection, false);
            }
        });
    }

    pub(super) fn code(
        &mut self,
        ui: &mut egui::Ui,
        sender_name: &str,
        code: &str,
        connection: ConnectionId,
        via_relay: bool,
    ) {
        ui.label(RichText::new(format!("Type this code on {sender_name}")).size(20.0));
        if via_relay {
            ui.label(RichText::new(CODE_VIA_RELAY).color(theme::WARNING));
        }
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                // Space in the middle so the code is easy to read from a distance.
                let (first, second) = code.split_at(code.len() / 2);
                let size = if self.room.is_some() { 128.0 } else { 64.0 };
                ui.label(
                    RichText::new(format!("{first} {second}"))
                        .monospace()
                        .size(size)
                        .strong(),
                );
            });
        });
        let cancel = ui.add_sized(
            Vec2::new(140.0, theme::TOUCH_TARGET),
            egui::Button::new("Cancel"),
        );
        // Saying no works from the keyboard too.
        theme::refusal(&cancel);
        if cancel.clicked() {
            self.decide(connection, false);
        }
    }

    pub(super) fn decide(&mut self, connection: ConnectionId, accept: bool) {
        #[cfg(test)]
        self.decisions.push((connection, accept));
        if let Some(net) = &self.net {
            net.decide(connection, accept, self.remember);
        }
        // Each prompt starts unticked; a tick never carries to the next sender.
        self.remember = false;
    }

    /// The prompt or the code, floating over the videos already on screen.
    pub(super) fn floating_question(&mut self, ctx: &egui::Context, status: &Status) {
        egui::Window::new("question")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                // Room for the large code of room mode.
                ui.set_width(if self.room.is_some() { 640.0 } else { 460.0 });
                ui.vertical_centered(|ui| match status {
                    Status::PendingConsent {
                        sender_name,
                        connection,
                        via_relay,
                        files_only,
                    } => self.consent(ui, sender_name, *connection, *via_relay, *files_only),
                    Status::ShowingCode {
                        sender_name,
                        code,
                        connection,
                        via_relay,
                    } => self.code(ui, sender_name, code, *connection, *via_relay),
                    _ => {}
                });
            });
    }
}
