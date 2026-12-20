//! Shared Clipboard in the sender's window: "Share clipboard" on a live
//! OpenPlay cast, then "Send clipboard", and text from the receiver being
//! put on the clipboard.
//!
//! The clipboard is read only in the moment after "Send clipboard" is
//! pressed, never in the background: the window asks the system for the
//! clipboard's text (the same request as Ctrl+V) and passes on what comes
//! back. That gives the text only; a mark a password manager may have put on
//! a copy is not visible here.

use std::time::Duration;

use egui::RichText;
use openplay_ui as theme;

use super::SenderApp;
use crate::control::{CastControl, ClipboardShare};

/// How long the window waits for the system to hand over the clipboard.
const PASTE_WAIT: Duration = Duration::from_secs(2);

impl SenderApp {
    /// Puts text that arrived from a receiver on the system clipboard, and
    /// says so on that cast's card. The combined app calls this on every
    /// page: text must reach the clipboard when it arrives, not when the
    /// sharing page is next looked at, over whatever was copied since.
    pub fn take_arrived_clipboard(&mut self, ctx: &egui::Context) {
        for cast in &self.casts {
            if let Some(text) = cast.control.take_clipboard_arrived() {
                ctx.copy_text(text);
                cast.control
                    .set_clipboard_note(format!("Text from {} is on your clipboard.", cast.name));
            }
        }
    }

    /// Hands a paste that "Send clipboard" asked for to the cast that asked.
    /// Once a frame, on the sharing page.
    pub(super) fn send_pasted_clipboard(&mut self, ctx: &egui::Context) {
        // A paste that arrived this frame. It is ours to send only if a cast
        // asked for it by "Send clipboard".
        let mut pasted = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        for cast in &self.casts {
            let control = &cast.control;
            let Some(since) = control.clipboard_read_since() else {
                continue;
            };
            if let Some(text) = pasted.take() {
                control.end_clipboard_read();
                control.send_clipboard(text);
            } else if since.elapsed() >= PASTE_WAIT {
                control.end_clipboard_read();
                control.set_clipboard_note(
                    "The clipboard could not be read, or has no text.".to_string(),
                );
            }
        }
    }
}

/// The clipboard line of one cast card.
pub(super) fn clipboard_row(ui: &mut egui::Ui, control: &CastControl) {
    let status = control.clipboard();
    if !control.files_possible() && status == ClipboardShare::Off {
        return;
    }
    match &status {
        ClipboardShare::Off | ClipboardShare::NotShared(_) => {
            ui.horizontal_wrapped(|ui| {
                if control.files_possible() && ui.button("Share clipboard").clicked() {
                    control.start_clipboard();
                }
                if let ClipboardShare::NotShared(why) = &status {
                    ui.label(RichText::new(why).small().color(theme::WARNING));
                }
            });
        }
        ClipboardShare::Asking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Waiting for Allow on the receiver, for the clipboard...")
                        .small()
                        .color(theme::MUTED),
                );
                if ui.small_button("Cancel").clicked() {
                    control.stop_clipboard();
                }
            });
        }
        ClipboardShare::On => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Clipboard shared")
                        .small()
                        .color(theme::SUCCESS),
                );
                let reading = control.clipboard_read_since().is_some();
                if ui
                    .add_enabled(!reading, egui::Button::new("Send clipboard"))
                    .clicked()
                {
                    // The same request as Ctrl+V: the text comes back as a
                    // paste event on a later frame.
                    control.begin_clipboard_read();
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
                if ui.small_button("Stop").clicked() {
                    control.stop_clipboard();
                }
            });
        }
    }
    if let Some(note) = control.clipboard_note() {
        ui.label(RichText::new(note).small().color(theme::MUTED));
    }
}
