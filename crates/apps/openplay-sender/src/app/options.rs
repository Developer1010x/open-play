//! The choices made before sharing starts. "Share sound too" is on the page itself;
//! everything else is under "More options", which is closed at first.
use egui::RichText;
use openplay_common::AppConfig;
use openplay_ui as theme;

use super::casts::{offers_quick_send, why_not};
use super::SenderApp;
use crate::receiver_list::Protocol;

/// Why there is no "Share sound too" on this computer.
pub(super) const NO_SOUND_HERE: &str =
    "The sound of this computer cannot be shared on this system yet.";

/// Options for picture quality. The names are the same in the status icon's menu.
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
        Quality::LowLatency,
        Quality::Balanced,
        Quality::Sharp,
        Quality::Light,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Quality::Configured => "Automatic",
            Quality::Light => "Save data",
            Quality::LowLatency => "Smooth",
            Quality::Balanced => "Balanced",
            Quality::Sharp => "Sharp",
        }
    }

    /// When to choose it.
    fn about(self) -> &'static str {
        match self {
            Quality::Configured => "As this computer is set up. Good for most people.",
            Quality::LowLatency => "For films and anything that moves a lot.",
            Quality::Balanced => "For slides and web pages.",
            Quality::Sharp => "For small text. Needs good Wi-Fi.",
            Quality::Light => "For weak Wi-Fi or an old computer.",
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

/// Said under "Second Screen" on a Mac, whether it is ticked or not.
const SECOND_SCREEN_ON_A_MAC: &str = "Experimental on a Mac: uses a part of macOS that Apple \
    does not document, and may stop working after a macOS update.";

/// A box to tick, and under it a line of text: what it does. One that cannot be
/// used now has no box, and the line says why. Text and not a hint on hover, since
/// a finger cannot hover.
fn option(ui: &mut egui::Ui, why_not: Option<&str>, on: &mut bool, label: &str, about: &str) {
    if why_not.is_some() {
        ui.label(RichText::new(label).color(theme::MUTED));
    } else {
        ui.checkbox(on, label);
    }
    remark(ui, why_not.unwrap_or(about));
}

fn remark(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::MUTED));
}

impl SenderApp {
    /// Protocol of the chosen receiver.
    fn chosen(&self) -> Option<Protocol> {
        let key = self.selected_key.as_ref()?;
        Some(self.receivers.get(key)?.protocol())
    }

    /// Everything below the list of screens.
    pub(super) fn options(&mut self, ui: &mut egui::Ui) {
        self.sound_option(ui);
        egui::CollapsingHeader::new("More options")
            .open(self.options_open.take())
            .show_unindented(ui, |ui| theme::card(ui, |ui| self.more_options(ui)));
    }

    /// "Share sound too", only where it can work. Why it is not there is said under
    /// "More options".
    fn sound_option(&mut self, ui: &mut egui::Ui) {
        if self.why_no_sound().is_some() {
            return;
        }
        // Sound Only to an OpenPlay receiver always sends the sound, so there is
        // nothing to choose while it is on.
        if self.sound_only && cfg!(target_os = "linux") {
            let why = Some("Sound Only is on, so the sound is always shared.");
            option(ui, why, &mut self.share_audio, "Share sound too", "");
        } else {
            ui.checkbox(&mut self.share_audio, "Share sound too");
        }
    }

    fn why_no_sound(&self) -> Option<&'static str> {
        if !openplay_pipeline::system_audio_supported() {
            Some(NO_SOUND_HERE)
        } else if self.chosen().is_some_and(|p| p != Protocol::OpenPlay) {
            Some("The sound can be shared only to a device with OpenPlay.")
        } else {
            None
        }
    }

    fn more_options(&mut self, ui: &mut egui::Ui) {
        // With nothing chosen yet every option is open.
        let openplay = self.chosen().is_none_or(|p| p == Protocol::OpenPlay);
        let airplay = self.chosen() == Some(Protocol::AirPlay);
        let linux = cfg!(target_os = "linux");

        ui.label(RichText::new("Picture quality").strong());
        ui.horizontal_wrapped(|ui| {
            for quality in Quality::ALL {
                ui.selectable_value(&mut self.quality, quality, quality.label());
            }
        });
        let (bitrate, fps) = self.quality.settings(&self.config);
        ui.label(self.quality.about());
        remark(
            ui,
            &format!(
                "{:.1} Mbps at {fps} frames per second",
                bitrate as f32 / 1000.0
            ),
        );
        ui.separator();

        if let Some(why) = self.why_no_sound() {
            option(ui, Some(why), &mut self.share_audio, "Share sound too", "");
        }
        let why = match (linux, airplay || openplay) {
            (false, _) => Some("Works only from a Linux computer so far."),
            (_, false) => Some("Not for this kind of TV."),
            _ => None,
        };
        option(
            ui,
            why,
            &mut self.sound_only,
            "Sound Only",
            "Send this computer's sound and not its screen.",
        );
        let mac = cfg!(target_os = "macos");
        let why = if !(linux || mac) {
            Some("Works from a Linux computer or a Mac so far.")
        } else if !openplay {
            Some("Only to a device with OpenPlay.")
        } else if self.sound_only {
            Some("Not together with Sound Only.")
        } else {
            None
        };
        option(
            ui,
            why,
            &mut self.second_screen,
            "Second Screen",
            if mac {
                "Show an extra, empty screen there instead of a copy of this one."
            } else {
                "Show an extra, empty screen there instead of a copy of this one. Works on \
                 desktops that can make one, such as GNOME."
            },
        );
        if mac {
            remark(ui, SECOND_SCREEN_ON_A_MAC);
        }
        if self.second_screen && why.is_none() {
            ui.label("Size of the extra screen");
            ui.horizontal_wrapped(|ui| {
                for size in ScreenSize::ALL {
                    ui.selectable_value(&mut self.second_screen_size, size, size.label());
                }
            });
            remark(
                ui,
                "Choose the size of the other screen, and the picture is sharp there. It \
                 shows its size under Second Screen in its controls.",
            );
            if mac {
                remark(ui, "On a Mac, Automatic is 1920 x 1080.");
            }
        }
        ui.separator();

        let compress = self.config.compress_files;
        option(
            ui,
            (!openplay).then_some("Files can be sent only to a device with OpenPlay."),
            &mut self.config.compress_files,
            "Compress files while sending",
            "Used only if the other device can unpack them.",
        );
        if self.config.compress_files != compress {
            for cast in &self.casts {
                cast.control.set_compress_files(self.config.compress_files);
            }
        }
        self.pause_option(ui);
        ui.horizontal_wrapped(|ui| {
            let limit = ui.checkbox(&mut self.limit_enabled, "Stop by itself after a time");
            if self.limit_enabled {
                ui.add(
                    egui::DragValue::new(&mut self.limit_minutes)
                        .range(1..=24 * 60)
                        .suffix(" min"),
                )
                .labelled_by(limit.id);
            }
        });
        if !self.limit_enabled {
            remark(ui, "Off: it goes on till you stop it.");
        }
        ui.separator();

        self.screen_choice(ui, openplay);
        ui.separator();

        self.files_without_sharing(ui);
        ui.separator();
        remark(
            ui,
            &format!(
                "Other devices see this computer as {}",
                self.config.display_name
            ),
        );
    }

    fn pause_option(&mut self, ui: &mut egui::Ui) {
        // Shown unticked where it does nothing; the setting itself is kept.
        let can_pause = self.dnd.is_supported();
        let mut pause = self.config.do_not_disturb_while_casting && can_pause;
        let about = if self.dnd.is_paused() {
            "Notifications are paused now."
        } else if self.dnd.could_not_pause() {
            "Notifications could not be paused on this desktop. Switch them off by hand."
        } else {
            "So that messages do not show on the shared screen."
        };
        option(
            ui,
            (!can_pause).then_some("OpenPlay cannot pause notifications on this system yet."),
            &mut pause,
            "Pause notifications while sharing",
            about,
        );
        if can_pause {
            self.config.do_not_disturb_while_casting = pause;
        }
        if self.awake.may_lock() {
            remark(
                ui,
                "This computer may lock by itself, which can stop the sharing.",
            );
        }
    }

    /// What of this computer is shared.
    fn screen_choice(&mut self, ui: &mut egui::Ui, openplay: bool) {
        // Only Linux has a choice to forget: there the desktop asks what
        // to share. macOS and Windows always share the main screen.
        if cfg!(target_os = "linux") {
            if ui.button("Choose another screen or window").clicked() {
                self.status = match openplay_capture::forget_screen_choice() {
                    Ok(_) => "You will be asked what to share the next time.".to_string(),
                    Err(e) => {
                        tracing::warn!(%e, "Could not forget the screen choice");
                        "The choice could not be changed. Close OpenPlay, open it again and \
                         try once more."
                            .to_string()
                    }
                };
            }
            remark(ui, "You are asked again when you share the next time.");
        } else {
            remark(ui, "The main screen of this computer is shared.");
        }

        if !openplay {
            ui.label(RichText::new("Share only a part of it").color(theme::MUTED));
            remark(ui, "Only to a device with OpenPlay.");
            return;
        }
        ui.collapsing("Share only a part of it", |ui| {
            remark(ui, "Pixels to cut from each edge");
            egui::Grid::new("crop").num_columns(4).show(ui, |ui| {
                for (label, value) in [
                    ("Left", &mut self.crop.left),
                    ("Right", &mut self.crop.right),
                    ("Top", &mut self.crop.top),
                    ("Bottom", &mut self.crop.bottom),
                ] {
                    let name = ui.label(label);
                    ui.add(egui::DragValue::new(value).range(0..=8000).speed(4))
                        .labelled_by(name.id);
                    if label == "Right" {
                        ui.end_row();
                    }
                }
            });
        });
    }

    /// "Quick Send" to the chosen screen with nothing shared.
    fn files_without_sharing(&self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Quick Send").strong());
        remark(ui, "Send files without sharing the screen.");
        let selected = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key));
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        match selected {
            None => remark(ui, "Choose a screen in the list first."),
            Some(r) if !offers_quick_send(r) => remark(ui, "Only to a device with OpenPlay."),
            Some(r) => match why_not(&active, &r.key(), r.protocol()) {
                Some(why) => remark(ui, why),
                None => self.quick_send_row(ui, r),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_quality_has_a_plain_name_and_keeps_its_figures() {
        let config = AppConfig::default();
        let shown: Vec<_> = Quality::ALL
            .iter()
            .map(|q| (q.label(), q.settings(&config), q.max_height()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "Automatic",
                    (config.max_bitrate_kbps, config.framerate),
                    None
                ),
                ("Smooth", (5_000, 60), None),
                ("Balanced", (6_000, 30), None),
                ("Sharp", (15_000, 30), None),
                ("Save data", (2_000, 20), Some(720)),
            ]
        );
    }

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
