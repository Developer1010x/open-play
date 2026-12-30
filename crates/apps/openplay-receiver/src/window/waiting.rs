//! The page shown when no sender is connected, and the one shown when the
//! network side failed.

use egui::RichText;
use openplay_ui as theme;
use tracing::warn;

use super::{
    centred_column, centred_column_width, is_fullscreen, toggle_fullscreen, ReceiverWindow,
};

/// Shown for a minute after a sender with another version was refused.
const VERSION_NOTE_TEXT: &str = "A device with a different OpenPlay version tried to connect. \
     Update OpenPlay on both devices.";

impl ReceiverWindow {
    /// Page shown when no sender is connected. In room mode everything is
    /// large enough to read from the back of a meeting room.
    pub(super) fn waiting_page(&mut self, ui: &mut egui::Ui) {
        let room = self.room.is_some();
        let width = if room { 1000.0 } else { 520.0 };
        // Room sizes, or the text unchanged outside room mode.
        let big = |text: RichText, size: f32| if room { text.size(size) } else { text };
        // Taller than a laptop screen once the iPhone switch is on.
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                centred_column_width(ui, width, |ui| {
                    ui.label(
                        big(RichText::new(&self.config.display_name).size(34.0), 72.0).strong(),
                    );
                    ui.label(
                        big(RichText::new("Ready to cast").size(16.0), 28.0).color(theme::SUCCESS),
                    );
                    ui.add_space(8.0);
                    theme::card(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(big(
                                RichText::new("Pick this name in OpenPlay on the other computer."),
                                30.0,
                            ));
                            let address = self
                                .local_address
                                .map_or_else(|| "this computer".to_string(), |ip| ip.to_string());
                            let hint = RichText::new(format!(
                                "Not listed there? Add {address}, port {}",
                                self.config.port
                            ));
                            ui.label(
                                if room { hint.size(24.0) } else { hint.small() }
                                    .color(theme::MUTED),
                            );

                            // Reach R1: on a VPN (Tailscale/WireGuard), the address above
                            // is the LAN one, useless from another network. Show the VPN
                            // address too, so someone elsewhere on the same VPN can add it.
                            if let Some(vpn) = self.vpn_address {
                                ui.add_space(4.0);
                                let line = RichText::new(format!(
                                    "From another network: add {vpn}, port {}",
                                    self.config.port
                                ));
                                ui.label(
                                    if room { line.size(24.0) } else { line.small() }
                                        .color(theme::ACCENT),
                                );
                                let note = RichText::new(
                                    "Both computers must be on the same VPN (e.g. Tailscale).",
                                );
                                ui.label(
                                    if room { note.size(20.0) } else { note.small() }
                                        .color(theme::MUTED),
                                );
                            }
                        });
                    });
                    self.version_note(ui, room);
                    if let Some(why) = self.room_refused {
                        ui.label(RichText::new(why).color(theme::WARNING));
                    }
                    ui.add_space(8.0);
                    if room {
                        self.room_buttons(ui);
                    } else {
                        self.view_buttons(ui);
                    }
                    self.forget_button(ui);
                    self.reach_ui(ui);
                    // Two AirPlay receivers: only one of them may be on.
                    #[cfg(target_os = "linux")]
                    let uxplay_on = self.apple.is_on();
                    #[cfg(not(target_os = "linux"))]
                    let uxplay_on = false;
                    #[cfg(target_os = "linux")]
                    {
                        let rust_on = self.apple_rx.is_on();
                        let name = self.config.display_name.clone();
                        ui.add_enabled_ui(!rust_on, |ui| self.apple.ui(ui, &name));
                    }
                    self.apple_rx.ui(ui, &self.config.display_name, uxplay_on);
                });
            });
    }

    /// #229: the sender's window says why it was refused, but the person at
    /// this one sees nothing. Fixed text, nothing from the sender.
    fn version_note(&self, ui: &mut egui::Ui, room: bool) {
        if !self.refused_other_version() {
            return;
        }
        let note = RichText::new(VERSION_NOTE_TEXT).color(theme::WARNING);
        ui.label(if room { note.size(24.0) } else { note });
    }

    /// A sender with another version was refused in the last minute.
    pub(super) fn refused_other_version(&self) -> bool {
        self.net
            .as_ref()
            .is_some_and(|net| net.refused_other_version())
    }

    pub(super) fn view_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Keep the two buttons in the centre.
            ui.add_space(((ui.available_width() - 320.0) / 2.0).max(0.0));
            let label = if is_fullscreen(ui.ctx()) {
                "Leave fullscreen (Esc)".to_string()
            } else {
                theme::with_key(ui.ctx(), "Fullscreen", theme::Action::Fullscreen)
            };
            if ui.button(label).clicked() {
                toggle_fullscreen(ui.ctx());
            }
            if ui
                .selectable_label(
                    self.show_stats,
                    theme::with_key(ui.ctx(), "Show stats", theme::Action::Stats),
                )
                .clicked()
            {
                self.show_stats = !self.show_stats;
            }
        });
        self.settings_button(ui);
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

    pub(super) fn failed_page(&mut self, ui: &mut egui::Ui, reason: &str) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(&self.config.display_name).size(28.0).strong());
            ui.label(RichText::new(reason).color(theme::WARNING));
            // Not found by name, but a sender can still come by address.
            self.version_note(ui, self.room.is_some());
            if self.room.is_some() {
                self.room_buttons(ui);
            } else {
                self.view_buttons(ui);
            }
            self.reach_ui(ui);
        });
    }
}
