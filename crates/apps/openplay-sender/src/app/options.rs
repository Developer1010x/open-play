use egui::RichText;
use openplay_common::AppConfig;
use openplay_ui as theme;

use super::SenderApp;
use crate::receiver_list::Protocol;

/// Options for picture quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Quality {
    /// As given in `config.toml`.
    Configured,
    /// For old or slow machines and slow Wi-Fi.
    Light,
    LowLatency,
    Balanced,
    Sharp,
}

impl Quality {
    const ALL: [Quality; 5] = [
        Quality::Configured,
        Quality::Light,
        Quality::LowLatency,
        Quality::Balanced,
        Quality::Sharp,
    ];

    fn label(self) -> &'static str {
        match self {
            Quality::Configured => "My config",
            Quality::Light => "Light",
            Quality::LowLatency => "Low latency",
            Quality::Balanced => "Balanced",
            Quality::Sharp => "Sharp",
        }
    }

    /// Returns bitrate (kbps) and frames per second.
    pub(super) fn settings(self, config: &AppConfig) -> (u32, u32) {
        match self {
            Quality::Configured => (config.max_bitrate_kbps, config.framerate),
            Quality::Light => (2_000, 20),
            Quality::LowLatency => (5_000, 60),
            Quality::Balanced => (6_000, 30),
            Quality::Sharp => (15_000, 30),
        }
    }

    /// Scale down to this height, if any.
    pub(super) fn max_height(self) -> Option<u32> {
        (self == Quality::Light).then_some(720)
    }
}
impl SenderApp {
    pub(super) fn options(&mut self, ui: &mut egui::Ui) {
        let openplay = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key))
            .is_none_or(|r| r.protocol() == Protocol::OpenPlay);

        ui.label(RichText::new("Options").strong());
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for quality in Quality::ALL {
                    ui.selectable_value(&mut self.quality, quality, quality.label());
                }
            });
            let (bitrate, fps) = self.quality.settings(&self.config);
            ui.label(
                RichText::new(format!(
                    "{:.1} Mbps at {fps} frames per second",
                    bitrate as f32 / 1000.0
                ))
                .small()
                .color(theme::MUTED),
            );
            ui.separator();

            ui.add_enabled(
                openplay,
                egui::Checkbox::new(&mut self.share_audio, "Share computer sound"),
            )
            .on_disabled_hover_text("Only OpenPlay receivers can play sound");

            let airplay = self
                .selected_key
                .as_ref()
                .and_then(|key| self.receivers.get(key))
                .is_some_and(|r| r.protocol() == Protocol::AirPlay);
            ui.add_enabled(
                airplay && cfg!(target_os = "linux"),
                egui::Checkbox::new(&mut self.sound_only, "Sound only"),
            )
            .on_hover_text(
                "Send this computer's sound, not the screen, to an AirPlay TV or speaker",
            )
            .on_disabled_hover_text("Only for AirPlay receivers, and only on Linux");

            ui.add_enabled(
                openplay && cfg!(target_os = "linux"),
                egui::Checkbox::new(&mut self.second_screen, "Second Screen"),
            )
            .on_hover_text(
                "Show an extra screen on the receiver instead of a copy of this one. \
                 Works on desktops that can make a virtual monitor, such as GNOME.",
            )
            .on_disabled_hover_text("Only OpenPlay receivers on Linux can be a second screen");

            ui.checkbox(
                &mut self.config.do_not_disturb_while_casting,
                "Pause notifications while casting",
            )
            .on_hover_text("So chat pop-ups do not show on the shared screen");
            let dnd_note = if self.dnd.is_paused() {
                Some("Notifications paused while casting")
            } else if self.dnd.could_not_pause() {
                Some("Notifications could not be paused on this desktop")
            } else {
                None
            };
            if let Some(note) = dnd_note {
                ui.label(RichText::new(note).small().color(theme::MUTED));
            }

            ui.horizontal(|ui| {
                ui.checkbox(&mut self.limit_enabled, "Stop after");
                ui.add_enabled(
                    self.limit_enabled,
                    egui::DragValue::new(&mut self.limit_minutes)
                        .range(1..=24 * 60)
                        .suffix(" min"),
                );
                if !self.limit_enabled {
                    ui.label(
                        RichText::new("runs till you stop it")
                            .small()
                            .color(theme::MUTED),
                    );
                }
            });
            ui.separator();

            if ui
                .button("Choose another screen or window")
                .on_hover_text("The desktop will ask again when the next cast starts")
                .clicked()
            {
                self.status = match openplay_capture::forget_screen_choice() {
                    Ok(_) => "You will be asked what to share at the next cast".to_string(),
                    Err(e) => format!("Could not forget the screen choice: {e}"),
                };
            }

            ui.add_enabled_ui(openplay, |ui| {
                ui.collapsing("Share only a part of it", |ui| {
                    ui.label(
                        RichText::new("Pixels to cut from each edge")
                            .small()
                            .color(theme::MUTED),
                    );
                    egui::Grid::new("crop").num_columns(4).show(ui, |ui| {
                        for (label, value) in [
                            ("Left", &mut self.crop.left),
                            ("Right", &mut self.crop.right),
                            ("Top", &mut self.crop.top),
                            ("Bottom", &mut self.crop.bottom),
                        ] {
                            ui.label(label);
                            ui.add(egui::DragValue::new(value).range(0..=8000).speed(4));
                            if label == "Right" {
                                ui.end_row();
                            }
                        }
                    });
                });
            });
        });
    }
}
