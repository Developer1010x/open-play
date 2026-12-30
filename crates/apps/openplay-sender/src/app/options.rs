//! The cast options in the sender's window: picture quality, screen size and
//! the other choices made before a cast starts.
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
    pub(super) const ALL: [Quality; 5] = [
        Quality::Configured,
        Quality::Light,
        Quality::LowLatency,
        Quality::Balanced,
        Quality::Sharp,
    ];

    pub(super) fn label(self) -> &'static str {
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
/// Size of the new screen a Second Screen makes. It should match the
/// receiver's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScreenSize {
    /// The receiver's own size if it says one (Android does), else 1280x720.
    Automatic,
    Hd,
    FullHd,
    Qhd,
    Uhd,
}

impl ScreenSize {
    const ALL: [ScreenSize; 5] = [
        ScreenSize::Automatic,
        ScreenSize::Hd,
        ScreenSize::FullHd,
        ScreenSize::Qhd,
        ScreenSize::Uhd,
    ];

    /// Asked for first, but the cast goes on with whatever size the desktop
    /// makes. A fixed size fails if the desktop does not follow it.
    pub(super) const DEFAULT: ScreenSize = ScreenSize::Automatic;

    fn label(self) -> &'static str {
        match self {
            ScreenSize::Automatic => "Automatic",
            ScreenSize::Hd => "1280 x 720",
            ScreenSize::FullHd => "1920 x 1080",
            ScreenSize::Qhd => "2560 x 1440",
            ScreenSize::Uhd => "3840 x 2160",
        }
    }

    /// Width and height in pixels, or `None` for automatic.
    pub(super) fn pixels(self) -> Option<(u32, u32)> {
        match self {
            ScreenSize::Automatic => None,
            ScreenSize::Hd => Some((1280, 720)),
            ScreenSize::FullHd => Some((1920, 1080)),
            ScreenSize::Qhd => Some((2560, 1440)),
            ScreenSize::Uhd => Some((3840, 2160)),
        }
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

            // Sound Only to an OpenPlay receiver always sends the sound, so the
            // box is shown ticked and cannot be changed while it is on.
            let sound_only_openplay = self.sound_only && openplay && cfg!(target_os = "linux");
            let mut share_audio = self.share_audio || sound_only_openplay;
            // Not offered where the sound cannot be captured: a cast with it
            // ticked would only fail there.
            let can_capture_sound = openplay_pipeline::system_audio_supported();
            if !can_capture_sound {
                share_audio = false;
            }
            ui.add_enabled(
                openplay && !sound_only_openplay && can_capture_sound,
                egui::Checkbox::new(&mut share_audio, "Share computer sound"),
            )
            .on_disabled_hover_text(if can_capture_sound {
                "Only OpenPlay receivers can play sound"
            } else {
                "Sharing computer sound is not built for this system yet"
            });
            if !sound_only_openplay {
                self.share_audio = share_audio;
            }

            let airplay = self
                .selected_key
                .as_ref()
                .and_then(|key| self.receivers.get(key))
                .is_some_and(|r| r.protocol() == Protocol::AirPlay);
            ui.add_enabled(
                (airplay || openplay) && cfg!(target_os = "linux"),
                egui::Checkbox::new(&mut self.sound_only, "Sound Only"),
            )
            .on_hover_text(
                "Send this computer's sound, not the screen, to an OpenPlay receiver, \
                 or to an AirPlay TV or speaker",
            )
            .on_disabled_hover_text("Only on Linux, for AirPlay and OpenPlay receivers");

            ui.add_enabled(
                openplay && cfg!(target_os = "linux") && !self.sound_only,
                egui::Checkbox::new(&mut self.second_screen, "Second Screen"),
            )
            .on_hover_text(
                "Show an extra screen on the receiver instead of a copy of this one. \
                 Works on desktops that can make a virtual monitor, such as GNOME.",
            )
            .on_disabled_hover_text(
                "Only OpenPlay receivers on Linux can be a second screen, and not with Sound Only",
            );
            if self.second_screen && openplay && cfg!(target_os = "linux") && !self.sound_only {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Screen size");
                    for size in ScreenSize::ALL {
                        ui.selectable_value(&mut self.second_screen_size, size, size.label());
                    }
                })
                .response
                .on_hover_text(
                    "Choose the receiver's screen size, so the picture is shown sharp, at its own size. \
                     The receiver shows its size under Second screen in its controls.",
                );
            }

            if ui
                .add_enabled(
                    openplay,
                    egui::Checkbox::new(
                        &mut self.config.compress_files,
                        "Compress files while sending",
                    ),
                )
                .on_hover_text("Used only if the receiver can unpack them")
                .on_disabled_hover_text("Files can be sent only to OpenPlay receivers")
                .changed()
            {
                for cast in &self.casts {
                    cast.control.set_compress_files(self.config.compress_files);
                }
            }

            // Shown unticked where it does nothing; the setting itself is kept.
            let can_pause = self.dnd.is_supported();
            let mut pause = self.config.do_not_disturb_while_casting && can_pause;
            ui.add_enabled(
                can_pause,
                egui::Checkbox::new(&mut pause, "Pause notifications while casting"),
            )
            .on_hover_text("So chat pop-ups do not show on the shared screen")
            .on_disabled_hover_text("OpenPlay cannot pause notifications on this system yet");
            if can_pause {
                self.config.do_not_disturb_while_casting = pause;
            }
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
            if self.awake.may_lock() {
                ui.label(
                    RichText::new("This computer may lock by itself, which can stop the cast")
                        .small()
                        .color(theme::MUTED),
                );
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

            // Only Linux has a choice to forget: there the desktop asks what
            // to share. macOS and Windows always share the main screen.
            if cfg!(target_os = "linux")
                && ui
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_sizes_are_even_and_listed_once() {
        for size in ScreenSize::ALL {
            if let Some((w, h)) = size.pixels() {
                // 4:2:0 video needs even sizes; the label must say the same.
                assert_eq!((w % 2, h % 2), (0, 0), "{size:?}");
                assert_eq!(size.label(), format!("{w} x {h}"));
            }
            assert_eq!(ScreenSize::ALL.iter().filter(|s| **s == size).count(), 1);
        }
        assert!(ScreenSize::ALL.contains(&ScreenSize::DEFAULT));
        assert_eq!(ScreenSize::DEFAULT.pixels(), None);
        assert_eq!(ScreenSize::Automatic.pixels(), None);
    }
}
