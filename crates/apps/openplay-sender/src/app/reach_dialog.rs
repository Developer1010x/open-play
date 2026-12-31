//! The "Not listed?" dialog, second half: share once to a receiver on another
//! network with a Reach ID. EXPERIMENTAL.

use egui::RichText;
use openplay_common::AppConfig;
use openplay_reach::ReachId;
use openplay_ui as theme;

use super::add_dialog::{field, way, TITLE};
use super::{errors, SenderApp};
use crate::casting::ReachTarget;
use crate::receiver_list::DiscoveredReceiver;

/// Read before every cast through a relay.
const NOTICE: &str = "EXPERIMENTAL. This connects through a relay server you choose. It \
     will see your IP address, when you connect and how much data flows, but not what you \
     share. If you give a STUN server, that one will also see your IP address. You will need \
     the code shown on the other screen, each time. It has not been tried across real networks.";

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

    pub(super) fn is_open(&self) -> bool {
        self.shown
    }

    /// Draws the dialog. Gives the target when the user has agreed and all is right.
    /// `leave` is set when the other half of the dialog was asked for.
    fn show(&mut self, ctx: &egui::Context, leave: &mut bool) -> Option<ReachTarget> {
        let mut open = self.shown;
        let mut entered = false;
        let pressed = theme::dialog(ctx, TITLE, &mut open, "Share once", |ui| {
            *leave = way(ui, true) == Some(false);
            ui.label(NOTICE);
            entered |= field(ui, "Reach ID", &mut self.id, "XXXX-XXXX-XXX");
            entered |= field(ui, "Relay address", &mut self.relay, "relay.example.org");
            entered |= field(ui, "STUN server", &mut self.stun, "none");
            let problem = mistyped(&self.id).then_some(MISTYPED);
            if let Some(error) = problem.or(self.error.as_deref()) {
                ui.label(RichText::new(errors::line(error)).color(theme::DANGER));
            }
            let ready = !self.id.trim().is_empty() && problem.is_none();
            entered &= ready;
            ready
        });
        let cast = pressed || entered;
        self.shown = open && !*leave;
        if !self.shown {
            self.id.clear();
        }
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
        let mut leave = false;
        let target = self.reach.show(ctx, &mut leave);
        self.show_add |= leave;
        if let Some(target) = target {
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

    /// An ID is as good as a key till it is used, so it does not wait in the box.
    #[test]
    fn closing_the_dialog_forgets_the_id_and_keeps_the_relay() {
        let ctx = egui::Context::default();
        let mut dialog = ReachDialog::default();
        dialog.open(&AppConfig::default());
        dialog.id = "0000-0000-000".into();
        dialog.relay = "relay.example.org".into();
        let mut close = egui::Pos2::ZERO;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 760.0),
                )),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                assert!(dialog.show(ctx, &mut false).is_none());
            });
            for shape in output.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    if t.galley.text() == "Close" {
                        close = t.visual_bounding_rect().center();
                    }
                }
            }
            close
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let pos = frame(vec![]);
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(!dialog.shown, "Close was not pressed");
        assert_eq!(dialog.id, "");
        assert_eq!(dialog.relay, "relay.example.org");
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
