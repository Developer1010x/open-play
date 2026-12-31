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

    /// Adds the raw error for "Details", made fit to be seen by [`for_details`].
    pub fn with_details(mut self, raw: impl Into<String>) -> Self {
        self.details = Some(for_details(&raw.into()));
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

/// A raw error as it may stand on a screen that others see: a fingerprint is cut
/// short, and the home folder, which has the person's name, is `~`.
pub fn for_details(raw: &str) -> String {
    let mut text = raw.to_string();
    if let Some(home) = home() {
        for separator in ['/', '\\'] {
            text = text.replace(&format!("{home}{separator}"), &format!("~{separator}"));
        }
    }
    let mut short = String::new();
    for word in text.split_inclusive(|c: char| !c.is_ascii_hexdigit()) {
        let digits = word.trim_end_matches(|c: char| !c.is_ascii_hexdigit());
        if digits.len() >= 32 {
            short.push_str(&digits[..8]);
            short.push('…');
            short.push_str(&word[digits.len()..]);
        } else {
            short.push_str(word);
        }
    }
    short
}

/// The home folder of whoever runs this.
fn home() -> Option<String> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var(name).ok()?;
    let home = home.trim_end_matches(['/', '\\']);
    (!home.is_empty()).then(|| home.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_have_no_whole_fingerprint_and_no_name_of_the_person() {
        let print = "0123456789abcdef".repeat(4);
        let home = home().expect("a home folder");
        let raw = format!("{home}/config.toml: {home}2/x presented {print}, port 7290");
        let details = Problem::new("a", "b").with_details(raw).details.unwrap();
        assert_eq!(
            details,
            format!("~/config.toml: {home}2/x presented 01234567…, port 7290")
        );
    }
}
