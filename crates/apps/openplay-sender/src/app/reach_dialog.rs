//! "Reach ID": cast once to a receiver on another network. EXPERIMENTAL.

use egui::{RichText, Vec2};
use openplay_common::AppConfig;
use openplay_reach::ReachId;
use openplay_ui as theme;

use super::SenderApp;
use crate::casting::ReachTarget;
use crate::receiver_list::DiscoveredReceiver;

/// Read before every cast through a relay.
const NOTICE: &str =
    "For a screen on another network. This connects through a relay server you choose. It \
     will see your IP address, when you connect and how much data flows, but not what you \
     cast. If you give a STUN server, that one will also see your IP address. You will need \
     the code shown on the receiver, each time. It has not been tried across real networks.";

const MISTYPED: &str = "This ID has a typing mistake";

/// Characters of a Reach ID, without the dashes.
const ID_CHARS: usize = 11;

/// What is typed. It is kept only while the app runs, and the ID only till it is used.
#[derive(Default)]
pub(super) struct ReachDialog {
    shown: bool,
    relay: String,
    stun: String,
    id: String,
    error: Option<String>,
}

impl ReachDialog {
    pub(super) fn open(&mut self, config: &AppConfig) {
        self.shown = true;
        self.error = None;
        if self.relay.is_empty() {
            self.relay.clone_from(&config.reach_relay);
            self.stun.clone_from(&config.reach_stun_server);
        }
    }

    /// Draws the dialog. Gives the target when the user has agreed and all is right.
    fn show(&mut self, ctx: &egui::Context) -> Option<ReachTarget> {
        let mut open = self.shown;
        let mut cast = false;
        egui::Window::new("Cast with a Reach ID (EXPERIMENTAL)")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_max_width(400.0);
                ui.label(RichText::new(NOTICE).small());
                egui::Grid::new("reach").num_columns(2).show(ui, |ui| {
                    let field = |ui: &mut egui::Ui, label: &str, text: &mut String, hint: &str| {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(text).hint_text(hint));
                        ui.end_row();
                    };
                    field(ui, "Reach ID", &mut self.id, "XXXX-XXXX-XXX");
                    field(ui, "Relay address", &mut self.relay, "relay.example.org");
                    field(ui, "STUN server", &mut self.stun, "none");
                });
                let problem = mistyped(&self.id).then_some(MISTYPED);
                if let Some(error) = problem.or(self.error.as_deref()) {
                    ui.label(RichText::new(error).color(theme::DANGER));
                }
                let size = theme::touch_size(ui, Vec2::new(160.0, 32.0));
                let ready = !self.id.trim().is_empty() && problem.is_none();
                cast = theme::primary_button(ui, "Cast once", theme::ACCENT, size, ready).clicked();
            });
        self.shown = open;
        if !cast {
            return None;
        }
        match ReachTarget::typed(&self.relay, &self.id, &self.stun) {
            Ok(target) => {
                self.shown = false;
                self.id.clear();
                self.error = None;
                Some(target)
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

/// Whether the whole ID is there and cannot be right. While it is still being typed
/// there is nothing to complain about.
fn mistyped(id: &str) -> bool {
    let typed = id.chars().filter(|c| !c.is_whitespace() && *c != '-');
    typed.count() >= ID_CHARS && id.parse::<ReachId>().is_err()
}

impl SenderApp {
    pub(super) fn reach_dialog(&mut self, ctx: &egui::Context) {
        if !self.reach.shown {
            return;
        }
        if let Some(target) = self.reach.show(ctx) {
            // Not into the list of receivers: the ID works for this cast only.
            self.start_cast(DiscoveredReceiver::reach(target));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typing_mistake_is_told_when_the_id_is_complete_and_not_before() {
        for fine in ["", "0000", "0000-0000-00", "0000-0000-000", "oooo oooo ooo"] {
            assert!(!mistyped(fine), "{fine:?}");
        }
        for wrong in ["0000-0000-001", "0000-0000-0000", "UUUU-UUUU-UUU"] {
            assert!(mistyped(wrong), "{wrong:?}");
        }
    }

    #[test]
    fn the_dialog_names_no_server_unless_the_user_did() {
        let mut dialog = ReachDialog::default();
        assert!(!dialog.shown);
        dialog.open(&AppConfig::default());
        assert!(dialog.shown);
        assert_eq!((dialog.relay.as_str(), dialog.stun.as_str()), ("", ""));

        let config = AppConfig {
            reach_relay: "relay.example.org".into(),
            ..AppConfig::default()
        };
        dialog.open(&config);
        assert_eq!(dialog.relay, "relay.example.org");
        dialog.relay = "other.example.org".into();
        dialog.open(&config);
        assert_eq!(dialog.relay, "other.example.org", "what was typed stays");
    }
}
