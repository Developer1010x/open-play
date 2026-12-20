//! Quick Send on the receiver's screen: "may this device send you files?",
//! "accept these files?", the progress, and where the files went.
//!
//! Like the cast prompt, these are questions a person answers. By default
//! nothing happens: no page here accepts by itself, and none opens a file.

use egui::{RichText, Vec2};
use openplay_ui as theme;

use super::ReceiverWindow;
use crate::net::{FilesAsk, FilesView, TransferStage, TransferView};

impl ReceiverWindow {
    /// What to show about files, if the network side is running.
    pub(super) fn files_view(&self) -> FilesView {
        self.net.as_ref().map(|n| n.files()).unwrap_or_default()
    }

    /// Draws the files question or the transfer, over the video.
    ///
    /// One question at a time: while the cast prompt or the code is on screen
    /// (`cast_question`), a files question waits behind it.
    pub(super) fn files_overlay(&mut self, ctx: &egui::Context, cast_question: bool) {
        let view = self.files_view();
        if let Some(ask) = view.ask.as_ref().filter(|_| !cast_question) {
            question_window(ctx, "files-ask", |ui| self.files_ask(ui, ask));
            return;
        }
        let Some(transfer) = &view.transfer else {
            return;
        };
        match &transfer.stage {
            TransferStage::Offered { .. } if cast_question => {}
            TransferStage::Offered {
                names,
                count,
                total,
            } => question_window(ctx, "files-offer", |ui| {
                self.files_offer(ui, transfer, names, *count, *total);
            }),
            // Progress and results sit in a corner: the cast stays visible.
            stage => {
                egui::Window::new("files-progress")
                    .title_bar(false)
                    .resizable(false)
                    .collapsible(false)
                    .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
                    .show(ctx, |ui| {
                        ui.set_width(340.0);
                        self.files_progress(ui, transfer, stage);
                    });
            }
        }
    }

    fn files_ask(&mut self, ui: &mut egui::Ui, ask: &FilesAsk) {
        ui.label(
            RichText::new("Allow this device to send you files?")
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
                        "For this cast only. You are asked again for each set of files, \
                         and nothing is saved until you accept.",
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
                net.decide_files(ask.connection, true);
            } else if deny {
                net.decide_files(ask.connection, false);
            }
        }
    }

    fn files_offer(
        &mut self,
        ui: &mut egui::Ui,
        transfer: &TransferView,
        names: &[(String, u64)],
        count: usize,
        total: u64,
    ) {
        let what = if count == 1 {
            "1 file"
        } else {
            &format!("{count} files")
        };
        ui.label(RichText::new(format!("Accept {what}?")).size(22.0).strong());
        ui.label(
            RichText::new(format!(
                "From {}, {}",
                transfer.sender_name,
                bytes_text(total)
            ))
            .color(theme::MUTED),
        );
        theme::card(ui, |ui| {
            for (name, size) in names {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).monospace());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(bytes_text(*size)).color(theme::MUTED));
                    });
                });
            }
            if count > names.len() {
                ui.label(
                    RichText::new(format!("and {} more", count - names.len())).color(theme::MUTED),
                );
            }
        });
        ui.label(
            RichText::new(
                "Saved in your Downloads folder. Nothing is opened, and no file you \
                 have is replaced. The names are chosen by the sender.",
            )
            .small()
            .color(theme::MUTED),
        );
        ui.add_space(4.0);
        let (accept, decline) = two_buttons(ui, "Accept", "Decline");
        let stop = ui
            .small_button("Stop files from this device")
            .on_hover_text("Declines these files and ends the permission. The cast carries on.")
            .clicked();
        if let Some(net) = &self.net {
            if accept {
                net.decide_transfer(transfer.connection, true);
            } else if decline {
                net.decide_transfer(transfer.connection, false);
            } else if stop {
                net.stop_files(transfer.connection);
            }
        }
    }

    fn files_progress(
        &mut self,
        ui: &mut egui::Ui,
        transfer: &TransferView,
        stage: &TransferStage,
    ) {
        match stage {
            TransferStage::Receiving { written, total } => {
                ui.label(
                    RichText::new(format!("Receiving files from {}", transfer.sender_name))
                        .strong(),
                );
                let fraction = if *total == 0 {
                    0.0
                } else {
                    (*written as f64 / *total as f64) as f32
                };
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                ui.label(
                    RichText::new(format!(
                        "{} of {}",
                        bytes_text(*written),
                        bytes_text(*total)
                    ))
                    .small()
                    .color(theme::MUTED),
                );
                if ui.button("Cancel").clicked() {
                    if let Some(net) = &self.net {
                        net.cancel_transfer(transfer.connection);
                    }
                }
            }
            TransferStage::Saved { count, folder } => {
                let what = if *count == 1 {
                    "1 file"
                } else {
                    &format!("{count} files")
                };
                ui.label(
                    RichText::new(format!("{what} saved"))
                        .strong()
                        .color(theme::SUCCESS),
                );
                ui.label(
                    RichText::new(format!("In {folder}"))
                        .small()
                        .color(theme::MUTED),
                );
                self.dismiss_button(ui);
            }
            TransferStage::Ended { text } => {
                ui.label(
                    RichText::new("Files not received")
                        .strong()
                        .color(theme::WARNING),
                );
                ui.label(RichText::new(text).small().color(theme::MUTED));
                self.dismiss_button(ui);
            }
            TransferStage::Offered { .. } => {}
        }
    }

    fn dismiss_button(&mut self, ui: &mut egui::Ui) {
        if ui.button("OK").clicked() {
            if let Some(net) = &self.net {
                net.dismiss_transfer();
            }
        }
    }
}

/// A question in the middle of the screen, over whatever is shown.
pub(super) fn question_window(ctx: &egui::Context, id: &str, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Window::new(id)
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.vertical_centered(contents);
        });
}

/// A green and a red button, centred. Returns which was clicked.
pub(super) fn two_buttons(ui: &mut egui::Ui, yes: &str, no: &str) -> (bool, bool) {
    let mut clicked = (false, false);
    ui.horizontal(|ui| {
        let button = Vec2::new(140.0, 42.0);
        ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
        clicked.0 = theme::primary_button(ui, yes, theme::SUCCESS, button, true).clicked();
        ui.add_space(8.0);
        clicked.1 = theme::primary_button(ui, no, theme::DANGER, button, true).clicked();
    });
    clicked
}

/// A size for a person: "512 bytes", "3.4 MB", "1.20 GB".
pub(super) fn bytes_text(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    match bytes {
        0..KB => format!("{bytes} bytes"),
        KB..MB => format!("{:.0} KB", bytes as f64 / KB as f64),
        MB..GB => format!("{:.1} MB", bytes as f64 / MB as f64),
        _ => format!("{:.2} GB", bytes as f64 / GB as f64),
    }
}

#[cfg(test)]
mod tests {
    use super::bytes_text;

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(bytes_text(0), "0 bytes");
        assert_eq!(bytes_text(1023), "1023 bytes");
        assert_eq!(bytes_text(1024), "1 KB");
        assert_eq!(bytes_text(3 * 1024 * 1024 + 400 * 1024), "3.4 MB");
        assert_eq!(bytes_text(2 * 1024 * 1024 * 1024), "2.00 GB");
        assert_eq!(bytes_text(u64::MAX), "17179869184.00 GB");
    }
}
