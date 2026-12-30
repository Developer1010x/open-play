//! How something that went wrong is told: what happened, and what to do next. The
//! system's own words for it are kept behind "Details", for whoever helps.

use egui::{RichText, Ui};

use crate::{DANGER, MUTED, SURFACE};

/// One thing that went wrong, in words for the person at the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// What happened, as a sentence.
    pub what: String,
    /// What to do next, as a sentence.
    pub next: String,
    /// The raw error, shown only when "Details" is opened.
    pub details: Option<String>,
}

impl Problem {
    pub fn new(what: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            next: next.into(),
            details: None,
        }
    }

    /// Adds the raw error for "Details".
    pub fn with_details(mut self, raw: impl Into<String>) -> Self {
        self.details = Some(raw.into());
        self
    }

    /// Draws it as a card. Returns whether "OK" was pressed, to take it away.
    pub fn show(&self, ui: &mut Ui) -> bool {
        egui::Frame::none()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(2.0_f32, DANGER))
            .rounding(12.0)
            .inner_margin(egui::Margin::same(14.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&self.what).size(16.0).strong());
                ui.label(&self.next);
                let ok = ui.button("OK").clicked();
                if let Some(details) = &self.details {
                    ui.push_id("problem", |ui| {
                        ui.collapsing("Details", |ui| {
                            ui.label(RichText::new(details).small().color(MUTED));
                        });
                    });
                }
                ok
            })
            .inner
    }
}
