//! The running casts in the sender's window: the box for the receiver's code,
//! one card per cast with its figures, and the footer.
use std::time::Duration;

use egui::{RichText, Vec2};
use openplay_ui as theme;

use super::casts::{offers_quick_send, why_not};
use super::SenderApp;
use crate::control::CastStats;
use crate::receiver_list::Protocol;

impl SenderApp {
    /// Input box for the code shown on the receiver of cast `index`.
    pub(super) fn code_entry(&mut self, ui: &mut egui::Ui, index: usize, focus: bool) {
        let cast = &mut self.casts[index];
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(format!("Type the code shown on {}", cast.name)).strong());
                let field = ui.add(
                    egui::TextEdit::singleline(&mut cast.code_input)
                        .id_salt(&cast.key)
                        .font(egui::FontId::monospace(30.0))
                        .char_limit(CODE_DIGITS)
                        .desired_width(150.0)
                        .horizontal_align(egui::Align::Center),
                );
                cast.code_input.retain(|c| c.is_ascii_digit());
                let complete = cast.code_input.len() == CODE_DIGITS;
                // Enter takes the focus away, so check for that and not for focus.
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // No keyboard on a tablet: a number pad types the same digits.
                if theme::touch_mode(ui.ctx()) {
                    theme::digit_pad(ui, &mut cast.code_input, CODE_DIGITS);
                }
                let connect = theme::touch_size(ui, Vec2::new(150.0, 36.0));
                let clicked =
                    theme::primary_button(ui, "Connect", theme::ACCENT, connect, complete)
                        .clicked();
                if complete && (clicked || entered) {
                    cast.control
                        .submit_code(std::mem::take(&mut cast.code_input));
                } else if focus && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
            });
        });
    }

    /// The running casts, each with its own Stop button.
    pub(super) fn active_casts(&mut self, ui: &mut egui::Ui) {
        let mut stop = None;
        let reading = self
            .casts
            .iter()
            .any(|cast| cast.control.clipboard_read_since().is_some());
        for (index, cast) in self.casts.iter().enumerate() {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(&cast.name).strong());
                    if cast.files_only {
                        theme::badge(ui, "Quick Send", theme::ACCENT);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Stop").clicked() {
                            stop = Some(index);
                        }
                        if let Some(left) = cast.control.time_left() {
                            let left = format!("{} left", clock(left));
                            theme::badge(ui, &left, theme::WARNING);
                        }
                    });
                });
                ui.label(RichText::new(&cast.status).small().color(theme::MUTED));
                if let Some(stats) = cast.control.stats() {
                    stats_row(ui, &stats);
                }
                if !cast.files_only {
                    super::files::files_row(ui, &cast.control, self.tokio_rt.handle());
                    super::clipboard::clipboard_row(ui, &cast.control, reading);
                    ui.push_id(("pick-up", &cast.key), |ui| {
                        super::link::link_row(ui, &cast.control, self.controlled);
                    });
                } else if cast.control.files_possible() && !cast.control.files_queued() {
                    // Till the receiver has let us in, the line above says
                    // what is waited for. Nothing but files in this session.
                    super::files::files_row(ui, &cast.control, self.tokio_rt.handle());
                }
            });
        }
        if let Some(index) = stop {
            self.stop_cast(index);
        }
    }

    /// Bottom bar with the main button.
    pub(super) fn footer(&mut self, ui: &mut egui::Ui) {
        let full_width = theme::touch_size(ui, Vec2::new(ui.available_width(), 44.0));
        self.clipboard_arrived_line(ui);
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).small().color(theme::MUTED));
        }
        let selected = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key))
            .cloned();
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        let blocked = selected
            .as_ref()
            .and_then(|r| why_not(&active, &r.key(), r.protocol()));
        // Why it cannot start is said in a line of its own, readable, and not
        // in the greyed out button.
        let why = match (&selected, blocked) {
            (None, _) => Some("Select a receiver first"),
            (Some(_), reason) => reason,
        };
        if let Some(why) = why {
            ui.label(RichText::new(why).color(theme::MUTED));
        }
        // A session for files only is not a cast.
        let casting = self.casts.iter().filter(|c| !c.files_only).count();
        let text = if casting == 0 {
            "Start casting"
        } else {
            "Cast to this one also"
        };
        let ready = why.is_none();
        if let Some(receiver) = selected.as_ref().filter(|r| ready && offers_quick_send(r)) {
            self.quick_send_row(ui, receiver);
        }
        if theme::marked_button(
            ui,
            theme::Mark::Play,
            text,
            theme::SUCCESS,
            full_width,
            ready,
        )
        .clicked()
        {
            if let Some(receiver) = selected {
                self.start_cast(receiver);
            }
        }
        let stop_all = match (self.casts.len(), casting) {
            (0, _) => return,
            (_, 0) => "Stop sending files",
            (1, _) => "Stop casting",
            _ => "Stop all",
        };
        if theme::marked_button(
            ui,
            theme::Mark::Stop,
            stop_all,
            theme::DANGER,
            full_width,
            true,
        )
        .clicked()
        {
            self.stop_all_casts();
        }
    }
}

fn stats_row(ui: &mut egui::Ui, stats: &CastStats) {
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            theme::stat(ui, &format!("{:.0}", stats.fps), "pictures a second");
            theme::stat(
                ui,
                &format!("{:.1}", stats.video_kbps / 1000.0),
                "Mbit/s for the picture",
            );
            if stats.audio_kbps > 0.0 {
                theme::stat(
                    ui,
                    &format!("{:.0}", stats.audio_kbps),
                    "kbit/s for the sound",
                );
            }
            let round_trip = stats
                .round_trip_ms
                .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"));
            theme::stat(ui, &round_trip, "delay");
        });
        ui.label(
            RichText::new(encoder_words(stats.encoder))
                .small()
                .color(theme::MUTED),
        )
        .on_hover_text(stats.encoder);
    });
}

/// What makes the picture, in plain words; the technical name is the hover text.
fn encoder_words(label: &str) -> &str {
    if label.ends_with("(Hardware)") {
        "Picture made by the graphics chip"
    } else if label.ends_with("(Software)") {
        "Picture made by the processor"
    } else {
        label
    }
}

/// `1:05:09` or `4:30`.
fn clock(left: Duration) -> String {
    let seconds = left.as_secs();
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
/// Number of digits in the approval code.
const CODE_DIGITS: usize = openplay_crypto::pairing::CODE_DIGITS;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encoder_is_named_in_plain_words() {
        assert_eq!(
            encoder_words("VA-API H.264 (Hardware)"),
            "Picture made by the graphics chip"
        );
        assert_eq!(
            encoder_words("x264 (Software)"),
            "Picture made by the processor"
        );
        assert_eq!(encoder_words("Sound only"), "Sound only");
    }

    #[test]
    fn time_left_reads_like_a_clock() {
        assert_eq!(clock(Duration::from_secs(270)), "4:30");
        assert_eq!(clock(Duration::from_secs(3909)), "1:05:09");
    }
}
