//! The page shown when no sender is connected, and the one shown when the
//! network side failed.

use egui::RichText;
use openplay_ui as theme;
use tracing::warn;

use super::{centred_column, is_fullscreen, toggle_fullscreen, ReceiverWindow};

impl ReceiverWindow {
    /// Page shown when no sender is connected.
    pub(super) fn waiting_page(&mut self, ui: &mut egui::Ui) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(&self.config.display_name).size(34.0).strong());
            ui.label(
                RichText::new("Ready to cast")
                    .size(16.0)
                    .color(theme::SUCCESS),
            );
            ui.add_space(8.0);
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label("Pick this name in OpenPlay on the other computer.");
                    let address = self
                        .local_address
                        .map_or_else(|| "this computer".to_string(), |ip| ip.to_string());
                    ui.label(
                        RichText::new(format!(
                            "Not listed there? Add {address}, port {}",
                            self.config.port
                        ))
                        .small()
                        .color(theme::MUTED),
                    );
                });
            });
            ui.add_space(8.0);
            self.view_buttons(ui);
            self.forget_button(ui);
        });
    }

    fn view_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Keep the two buttons in the centre.
            ui.add_space(((ui.available_width() - 320.0) / 2.0).max(0.0));
            let label = if is_fullscreen(ui.ctx()) {
                "Leave fullscreen (Esc)"
            } else {
                "Fullscreen (F11)"
            };
            if ui.button(label).clicked() {
                toggle_fullscreen(ui.ctx());
            }
            if ui
                .selectable_label(self.show_stats, "Show stats (S)")
                .clicked()
            {
                self.show_stats = !self.show_stats;
            }
        });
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
            self.view_buttons(ui);
        });
    }
}
