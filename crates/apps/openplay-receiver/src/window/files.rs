//! Quick Send on the receiver's screen: "may this device send you files?",
//! "accept these files?", the progress, and where the files went.
//!
//! Like the cast prompt, these are questions a person answers. By default
//! nothing happens: no page here accepts by itself, and none opens a file.

use std::time::Instant;

use egui::{RichText, Vec2};
use openplay_ui as theme;
use openplay_ui::bytes_text;

use super::page::{answer_size, answers, device_name, question_window, sized};
use super::question::Question;
use super::ReceiverWindow;
use crate::net::{FilesAsk, FilesView, TransferStage, TransferView};

impl ReceiverWindow {
    /// What to show about files, if the network side is running.
    pub(super) fn files_view(&self) -> FilesView {
        self.net.as_ref().map(|n| n.files()).unwrap_or_default()
    }

    /// Draws the files question, if it is the one on screen, and the transfer's
    /// progress or result.
    pub(super) fn files_overlay(
        &mut self,
        ctx: &egui::Context,
        view: &FilesView,
        question: Option<Question>,
    ) {
        if let (Some(Question::FilesAsk(..)), Some(ask)) = (question, &view.ask) {
            let room = self.room.is_some();
            question_window(ctx, "files-ask", room, |ui| self.files_ask(ui, ask));
        }
        let Some(transfer) = &view.transfer else {
            return;
        };
        match &transfer.stage {
            TransferStage::Offered {
                offer,
                names,
                count,
                total,
            } => {
                if matches!(question, Some(Question::Offer(..))) {
                    let room = self.room.is_some();
                    question_window(ctx, "files-offer", room, |ui| {
                        self.files_offer(ui, transfer, *offer, names, *count, *total);
                    });
                }
            }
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
                .size(sized(ui, 22.0))
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                device_name(ui, &ask.sender_name, 24.0);
                ui.label(
                    RichText::new(
                        "For this connection only. You are asked again for each set of files, \
                         and nothing is saved until you accept.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
            });
        });
        let armed = self.questions.armed(Instant::now());
        let (allow, deny) = answers(ui, |ui| two_buttons(ui, "Allow", "Deny", armed));
        if let Some(net) = &self.net {
            if allow {
                net.decide_files(ask.connection, ask.prompt, true);
            } else if deny {
                net.decide_files(ask.connection, ask.prompt, false);
            }
        }
    }

    fn files_offer(
        &mut self,
        ui: &mut egui::Ui,
        transfer: &TransferView,
        offer: u64,
        names: &[(String, u64)],
        count: usize,
        total: u64,
    ) {
        let what = if count == 1 {
            "1 file"
        } else {
            &format!("{count} files")
        };
        ui.label(
            RichText::new(format!("Accept {what}?"))
                .size(sized(ui, 22.0))
                .strong(),
        );
        ui.label(
            RichText::new(format!(
                "From {}, {}",
                transfer.sender_name,
                bytes_text(total)
            ))
            .color(theme::MUTED),
        );
        ui.label(
            RichText::new(
                "Saved in your Downloads folder. Nothing is opened, and no file you \
                 have is replaced. The names are chosen by the sender.",
            )
            .small()
            .color(theme::MUTED),
        );
        let armed = self.questions.armed(Instant::now());
        // The files scroll by themselves when there is no room for all, and
        // leave it for the buttons below them.
        let buttons = answer_size(ui).y + ui.spacing().interact_size.y.max(36.0);
        let left = ui.available_height()
            - buttons
            - 3.0 * ui.spacing().item_spacing.y
            - 28.0
            - sized(ui, 16.0);
        theme::card(ui, |ui| {
            let left = left.max(ui.spacing().interact_size.y);
            egui::ScrollArea::vertical()
                .id_salt(("offer", offer))
                .auto_shrink([false, true])
                .max_height(left)
                .min_scrolled_height(left)
                .show(ui, |ui| offered_files(ui, names, count));
        });
        let (accept, decline, stop) = answers(ui, |ui| {
            let (accept, decline) = two_buttons(ui, "Accept", "Decline", armed);
            let stop = ui
                .add_enabled(armed, egui::Button::new("Stop files from this device"))
                .on_hover_text(
                    "Declines these files and ends the permission. The cast carries on.",
                );
            theme::refusal(&stop);
            (accept, decline, stop.clicked())
        });
        if let Some(net) = &self.net {
            if accept {
                net.decide_transfer(transfer.connection, offer, true);
            } else if decline {
                net.decide_transfer(transfer.connection, offer, false);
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

/// The first names of an offer, with their sizes, and how many more there are.
fn offered_files(ui: &mut egui::Ui, names: &[(String, u64)], count: usize) {
    for (name, size) in names {
        ui.horizontal(|ui| {
            // The size is drawn first, on the right, so a very long
            // name is cut short instead of pushing the buttons away.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(bytes_text(*size)).color(theme::MUTED));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // Cut short, it shows the whole name on hover.
                    ui.add(egui::Label::new(RichText::new(name).monospace()).truncate());
                });
            });
        });
    }
    if count > names.len() {
        ui.label(RichText::new(format!("and {} more", count - names.len())).color(theme::MUTED));
    }
}

/// A green and a red button, centred. Returns which was clicked.
pub(super) fn two_buttons(ui: &mut egui::Ui, yes: &str, no: &str, enabled: bool) -> (bool, bool) {
    let mut clicked = (false, false);
    ui.horizontal_top(|ui| {
        let button = answer_size(ui);
        ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
        clicked.0 =
            theme::marked_button(ui, theme::Mark::Check, yes, theme::SUCCESS, button, enabled)
                .clicked();
        ui.add_space(8.0);
        clicked.1 =
            theme::marked_button(ui, theme::Mark::Cross, no, theme::DANGER, button, enabled)
                .clicked();
    });
    clicked
}
