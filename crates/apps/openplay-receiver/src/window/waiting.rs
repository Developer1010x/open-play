//! The page shown when no sender is connected, and the one shown when
//! something went wrong.
//!
//! The first level is for a person who has never seen OpenPlay: this screen's
//! name and what to press on the other device. Everything else is in closed
//! sections, except what is on: while an iPhone or someone on the internet can
//! come in, the page says so without a press.

use egui::text::LayoutJob;
use egui::{Align, FontId, Layout, RichText, TextFormat, TextStyle};
use openplay_ui as theme;
use tracing::warn;

use super::errors::Problem;
use super::page::{fitted, note, page, section, sized};
use super::{is_fullscreen, toggle_fullscreen, ReceiverWindow};

/// Shown for a minute after a sender with another version was refused.
const VERSION_NOTE_TEXT: &str = "A device with a different OpenPlay version tried to connect. \
     Update OpenPlay on both devices.";

/// The labels of the closed sections.
pub(super) const NOT_LISTED: &str = "Not listed there?";
pub(super) const MORE: &str = "More";
pub(super) const DETAILS: &str = "Details";

/// Which sections are open. All closed at every start.
#[derive(Default)]
pub(super) struct Sections {
    pub(super) not_listed: bool,
    pub(super) more: bool,
    pub(super) details: bool,
}

impl ReceiverWindow {
    /// Page shown when no sender is connected. In room mode everything is
    /// large enough to read from the back of a meeting room.
    pub(super) fn waiting_page(&mut self, ui: &mut egui::Ui) {
        page(ui, "waiting", self.room.is_some(), |ui| {
            self.name_line(ui, 44.0);
            ui.label(
                RichText::new("Ready")
                    .size(sized(ui, 20.0))
                    .strong()
                    .color(theme::SUCCESS),
            );
            self.version_note(ui);
            if let Some(why) = self.room_refused {
                ui.label(RichText::new(why).color(theme::WARNING));
            }
            self.steps(ui);
            self.states(ui);
            self.main_button(ui);
            self.not_listed(ui);
            self.more(ui, true);
        });
    }

    /// The page when something went wrong: what happened, then what to do.
    /// `reason`, as the program words it, is under "Details". On a locked room
    /// screen that and "More" wait for the admin.
    pub(super) fn failed_page(&mut self, ui: &mut egui::Ui, reason: &str) {
        let problem = Problem::of(reason, self.net.is_some());
        let locked = self.is_room_locked();
        page(ui, "failed", self.room.is_some(), |ui| {
            self.name_line(ui, 28.0);
            ui.label(
                RichText::new(problem.what())
                    .size(sized(ui, 22.0))
                    .strong()
                    .color(theme::WARNING),
            );
            ui.label(problem.next());
            // Not found by name, but a sender can still come by address.
            self.version_note(ui);
            if !locked {
                self.states(ui);
            }
            self.main_button(ui);
            if problem.still_receiving() {
                self.not_listed(ui);
            }
            if locked {
                return;
            }
            section(ui, DETAILS, &mut self.open.details);
            if self.open.details {
                theme::card(ui, |ui| {
                    if !reason.is_empty() {
                        ui.label(RichText::new(reason).monospace());
                    }
                    note(ui, "The log file has more.");
                });
            }
            self.more(ui, false);
        });
    }

    /// This screen's name, as large as fits.
    fn name_line(&self, ui: &mut egui::Ui, points: f32) {
        let name = &self.config.display_name;
        let size = fitted(ui, name, points);
        ui.label(RichText::new(name).size(size).strong());
    }

    /// What to do on the other device.
    fn steps(&self, ui: &mut egui::Ui) {
        let steps = [
            "Open OpenPlay.".to_string(),
            "Press Share.".to_string(),
            format!("Pick \"{}\".", self.config.display_name),
        ];
        theme::card(ui, |ui| {
            // Left aligned, so that the numbers stand under each other.
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.label(RichText::new("On the other device:").strong());
                let font = TextStyle::Body.resolve(ui.style());
                for (n, step) in steps.iter().enumerate() {
                    let mut line = LayoutJob::default();
                    let bold = FontId::new(font.size * 1.15, font.family.clone());
                    line.append(
                        &format!("{}", n + 1),
                        0.0,
                        TextFormat::simple(bold, theme::SUCCESS),
                    );
                    let text = TextFormat::simple(font.clone(), theme::TEXT);
                    line.append(step, font.size * 0.8, text);
                    ui.label(line);
                }
            });
        });
    }

    /// While "More" is closed: what is on in it, so that a person sees that
    /// others can reach this computer, and what went wrong there.
    fn states(&mut self, ui: &mut egui::Ui) {
        if self.open.more {
            return;
        }
        #[cfg(target_os = "linux")]
        self.apple.state_ui(ui);
        self.apple_rx.state_ui(ui, &self.config.display_name);
        #[cfg(target_os = "linux")]
        let failed = self.apple.has_failed() || self.apple_rx.has_failed();
        #[cfg(not(target_os = "linux"))]
        let failed = self.apple_rx.has_failed();
        if failed {
            let problem = Problem::AppleOff;
            ui.label(RichText::new(problem.what()).color(theme::WARNING));
            ui.label(problem.next());
        }
        self.reach_state(ui);
    }

    /// #229: the sender's window says why it was refused, but the person at
    /// this one sees nothing. Fixed text, nothing from the sender.
    fn version_note(&self, ui: &mut egui::Ui) {
        if self.refused_other_version() {
            ui.label(RichText::new(VERSION_NOTE_TEXT).color(theme::WARNING));
        }
    }

    /// A sender with another version was refused in the last minute.
    pub(super) fn refused_other_version(&self) -> bool {
        self.net
            .as_ref()
            .is_some_and(|net| net.refused_other_version())
    }

    /// Fullscreen, or in room mode its own buttons.
    fn main_button(&mut self, ui: &mut egui::Ui) {
        if self.room.is_some() {
            self.room_buttons(ui);
        } else {
            self.fullscreen_button(ui);
        }
    }

    pub(super) fn fullscreen_button(&self, ui: &mut egui::Ui) {
        let label = if is_fullscreen(ui.ctx()) {
            "Leave fullscreen (Esc)".to_string()
        } else {
            theme::with_key(ui.ctx(), "Fullscreen", theme::Action::Fullscreen)
        };
        if ui.button(label).clicked() {
            toggle_fullscreen(ui.ctx());
        }
    }

    /// For a sender that does not list this screen: what to type there.
    fn not_listed(&mut self, ui: &mut egui::Ui) {
        let was_open = self.open.not_listed;
        section(ui, NOT_LISTED, &mut self.open.not_listed);
        if !self.open.not_listed {
            return;
        }
        if !was_open {
            // The network may have changed since the window was opened.
            self.find_addresses();
        }
        let port = self.config.port;
        theme::card(ui, |ui| {
            ui.label("First check that both devices are on the same Wi-Fi.");
            match self.local_address {
                Some(ip) => {
                    ui.label("Then add this screen by its address on the other device:");
                    ui.label(
                        RichText::new(format!("{ip}, port {port}"))
                            .size(sized(ui, 20.0))
                            .strong(),
                    );
                }
                None => {
                    ui.label(
                        RichText::new(
                            "This computer is not on a network. Connect it to Wi-Fi or a cable.",
                        )
                        .color(theme::WARNING),
                    );
                }
            }
            // Reach R1: on a VPN (Tailscale/WireGuard), the address above
            // is the LAN one, useless from another network. Show the VPN
            // address too, so someone elsewhere on the same VPN can add it.
            if let Some(vpn) = self.vpn_address {
                ui.label(
                    RichText::new(format!("From another network: add {vpn}, port {port}"))
                        .color(theme::ACCENT),
                );
                note(
                    ui,
                    "Both computers must be on the same VPN (e.g. Tailscale).",
                );
            }
        });
    }

    /// Everything a person can do without. `waiting`: on the page that waits
    /// for a sender, not on the one of a fault.
    fn more(&mut self, ui: &mut egui::Ui, waiting: bool) {
        section(ui, MORE, &mut self.open.more);
        if !self.open.more {
            return;
        }
        self.apple_switches(ui, waiting);
        self.reach_ui(ui);
        self.forget_button(ui);
        // On a locked room screen these wait for the admin.
        if !self.is_room_locked() {
            let stats = theme::with_key(ui.ctx(), "Show stats", theme::Action::Stats);
            ui.checkbox(&mut self.show_stats, stats);
            self.settings_buttons(ui);
        }
    }

    fn is_room_locked(&self) -> bool {
        self.room.as_ref().is_some_and(super::RoomLock::is_locked)
    }

    /// The two receivers for iPhones, iPads and Macs: only one may be on. On
    /// the page of a fault only to switch one off, as its code has no place there.
    fn apple_switches(&mut self, ui: &mut egui::Ui, waiting: bool) {
        #[cfg(target_os = "linux")]
        let uxplay_on = self.apple.is_on();
        #[cfg(not(target_os = "linux"))]
        let uxplay_on = false;
        #[cfg(target_os = "linux")]
        if waiting || uxplay_on {
            let rust_on = self.apple_rx.is_on();
            let name = self.config.display_name.clone();
            ui.add_enabled_ui(!rust_on, |ui| self.apple.ui(ui, &name));
        }
        if waiting || self.apple_rx.is_on() {
            self.apple_rx.ui(ui, &self.config.display_name, uxplay_on);
        }
    }

    fn forget_button(&self, ui: &mut egui::Ui) {
        let Some(net) = &self.net else { return };
        let count = net.paired().count();
        if count > 0
            && ui
                .button(format!("Forget remembered devices ({count})"))
                .clicked()
        {
            if let Err(e) = net.paired().forget_all() {
                warn!("Could not forget the remembered devices: {e}");
            }
        }
    }
}
