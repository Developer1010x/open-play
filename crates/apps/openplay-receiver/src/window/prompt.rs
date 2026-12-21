//! The consent prompt and the code page.
//!
//! These are the gates between a stranger on the network and this screen, so
//! they live on their own: a change to them shows up by itself in review.

use std::time::Instant;

use egui::{RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::ReceiverWindow;
use crate::net::Status;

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
    ) {
        ui.label(
            RichText::new("Allow this device to cast?")
                .size(24.0)
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(sender_name)
                        .size(26.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(
                        "The name is chosen by the sender. Allow only a device you know.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
            });
        });
        ui.checkbox(
            &mut self.remember,
            "Remember this device (no code next time)",
        );
        ui.add_space(4.0);
        let armed = self.questions.armed(Instant::now());
        ui.horizontal(|ui| {
            let button = Vec2::new(140.0, 42.0);
            ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
            if theme::primary_button(ui, "Allow", theme::SUCCESS, button, armed).clicked() {
                self.decide(connection, true);
            }
            ui.add_space(8.0);
            if theme::primary_button(ui, "Deny", theme::DANGER, button, armed).clicked() {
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
    ) {
        ui.label(RichText::new(format!("Type this code on {sender_name}")).size(20.0));
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                // Space in the middle so the code is easy to read from a distance.
                let (first, second) = code.split_at(code.len() / 2);
                ui.label(
                    RichText::new(format!("{first} {second}"))
                        .monospace()
                        .size(64.0)
                        .strong(),
                );
            });
        });
        if ui.button("Cancel").clicked() {
            self.decide(connection, false);
        }
    }

    pub(super) fn decide(&mut self, connection: ConnectionId, accept: bool) {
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
                ui.set_width(460.0);
                ui.vertical_centered(|ui| match status {
                    Status::PendingConsent {
                        sender_name,
                        connection,
                    } => self.consent(ui, sender_name, *connection),
                    Status::ShowingCode {
                        sender_name,
                        code,
                        connection,
                    } => self.code(ui, sender_name, code, *connection),
                    _ => {}
                });
            });
    }
}
