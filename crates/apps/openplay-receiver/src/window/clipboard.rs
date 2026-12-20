//! Shared Clipboard on the receiver's screen: the question, the "Send
//! clipboard" button, and text from the other device being put on the
//! clipboard.
//!
//! The clipboard is read only in the moment after "Send clipboard" is
//! pressed, never in the background. The window asks the system for the
//! clipboard's text (the same request as Ctrl+V) and sends what comes back.
//! That gives the text only: a mark a password manager may have put on a
//! copy is not visible here.

use std::time::{Duration, Instant};

use egui::{RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::files::{question_window, two_buttons};
use super::ReceiverWindow;
use crate::net::{ClipboardAsk, ClipboardPeer};

/// How long the window waits for the system to hand over the clipboard after
/// "Send clipboard" was pressed.
const PASTE_WAIT: Duration = Duration::from_secs(2);

/// How long "text arrived" stays on screen.
const TOAST_TIME: Duration = Duration::from_secs(6);

/// What the window itself remembers about the clipboard.
#[derive(Default)]
pub(super) struct ClipboardPanel {
    /// "Send clipboard" was pressed for this device, and the clipboard's
    /// text has been asked for.
    waiting: Option<(ConnectionId, Instant)>,
    /// A sentence to show for a while.
    toast: Option<(String, Instant)>,
}

impl ReceiverWindow {
    /// Puts text that arrived from another device on the system clipboard,
    /// and remembers to say so. The combined app calls this on every page:
    /// text must reach the clipboard when it arrives, not when the receiving
    /// page is next looked at, over whatever was copied since.
    pub fn take_arrived_clipboard(&mut self, ctx: &egui::Context) {
        let Some(arrived) = self
            .net
            .as_ref()
            .and_then(|net| net.take_arrived_clipboard())
        else {
            return;
        };
        ctx.copy_text(arrived.text);
        self.clipboard.toast = Some((
            format!("Text from {} is on your clipboard.", arrived.sender_name),
            Instant::now(),
        ));
    }

    /// Draws the clipboard question and controls, and moves text between the
    /// network side and the system clipboard.
    pub(super) fn clipboard_overlay(&mut self, ctx: &egui::Context, cast_question: bool) {
        self.take_arrived_clipboard(ctx);
        let Some(net) = &self.net else {
            return;
        };

        // The clipboard's text, handed over because "Send clipboard" was
        // pressed. A paste nobody asked for is not ours to send.
        if let Some((connection, asked)) = self.clipboard.waiting {
            let pasted = ctx.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
            });
            if let Some(text) = pasted {
                self.clipboard.waiting = None;
                net.send_clipboard(connection, text);
            } else if asked.elapsed() >= PASTE_WAIT {
                self.clipboard.waiting = None;
                self.clipboard.toast = Some((
                    "The clipboard could not be read, or has no text.".to_string(),
                    Instant::now(),
                ));
            }
        }

        let view = net.clipboard();
        if let Some(note) = view.note.clone() {
            net.dismiss_clipboard_note();
            self.clipboard.toast = Some((note, Instant::now()));
        }
        if self
            .clipboard
            .toast
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= TOAST_TIME)
        {
            self.clipboard.toast = None;
        }

        if let Some(ask) = view.ask.as_ref().filter(|_| !cast_question) {
            question_window(ctx, "clipboard-ask", |ui| self.clipboard_ask(ui, ask));
            return;
        }
        if view.shared.is_empty() && self.clipboard.toast.is_none() {
            return;
        }
        egui::Window::new("clipboard-shared")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::LEFT_BOTTOM, Vec2::new(16.0, -16.0))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                for peer in &view.shared {
                    self.clipboard_peer(ui, ctx, peer);
                }
                if let Some((text, _)) = &self.clipboard.toast {
                    ui.label(RichText::new(text).small().color(theme::MUTED));
                }
            });
    }

    fn clipboard_ask(&mut self, ui: &mut egui::Ui, ask: &ClipboardAsk) {
        ui.label(
            RichText::new("Share clipboards with this device?")
                .size(22.0)
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(&ask.sender_name)
                        .size(24.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(
                        "For this cast only, text only. Text it sends is put on this \
                         clipboard. Your text goes to it only when you press \
                         \"Send clipboard\" here.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
            });
        });
        ui.add_space(4.0);
        let (allow, deny) = two_buttons(ui, "Allow", "Deny");
        if let Some(net) = &self.net {
            if allow {
                net.decide_clipboard(ask.connection, true);
            } else if deny {
                net.decide_clipboard(ask.connection, false);
            }
        }
    }

    fn clipboard_peer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, peer: &ClipboardPeer) {
        ui.label(RichText::new(format!("Clipboard shared with {}", peer.sender_name)).strong());
        ui.horizontal(|ui| {
            let waiting = self.clipboard.waiting.is_some();
            if ui
                .add_enabled(!waiting, egui::Button::new("Send clipboard"))
                .clicked()
            {
                // The same request as Ctrl+V: the text comes back as a paste
                // event on a later frame.
                self.clipboard.waiting = Some((peer.connection, Instant::now()));
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            if ui.button("Stop").clicked() {
                if let Some(net) = &self.net {
                    net.stop_clipboard(peer.connection);
                }
            }
        });
    }
}
