//! What the status icon shows and what its clicks mean, kept free of any tray
//! library so it can be tested on every system. `tray.rs` draws this model with
//! `ksni` on Linux; there is no tray on macOS or Windows yet, so there the app
//! never builds a [`TrayLink`].
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// The state of the app that the tray shows. The app sends a fresh copy when it
/// changes; the tray never reads the app directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub casting: bool,
    pub receiving: bool,
    /// Somebody is waiting for this computer's answer to a cast.
    pub cast_request: bool,
}

/// What a click in the tray asks the app to do.
///
/// There is deliberately no variant that accepts a sender. A cast request only
/// opens the real prompt window, where the person sees the sender's name and
/// code before deciding; a menu item is too easy to hit by mistake, and the
/// prompt is the receiver's whole security model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Show the window, on whichever page it was.
    OpenWindow,
    /// Show the window on the Share page, where receivers are chosen.
    OpenToCast,
    /// Show the window on the Receive page, where the prompt is.
    ShowCastPrompt,
    /// Show the window on the Share page, where each cast has its Stop button.
    StopCasting,
    SetReceiving(bool),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Action {
        label: String,
        command: TrayCommand,
    },
    Toggle {
        label: String,
        checked: bool,
        command: TrayCommand,
    },
    Submenu {
        label: String,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

fn action(label: &str, command: TrayCommand) -> MenuEntry {
    MenuEntry::Action {
        label: label.to_string(),
        command,
    }
}

/// The tray menu for a given state.
pub fn menu(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if state.cast_request {
        entries.push(action(
            "Someone wants to cast — show the prompt",
            TrayCommand::ShowCastPrompt,
        ));
        entries.push(MenuEntry::Separator);
    }
    // The sender's receiver list lives inside `SenderApp` and is not public,
    // so the choice is made in the window.
    entries.push(MenuEntry::Submenu {
        label: "Cast to".to_string(),
        entries: vec![action("Open OpenPlay to cast", TrayCommand::OpenToCast)],
    });
    if state.casting {
        entries.push(action("Stop casting…", TrayCommand::StopCasting));
    }
    entries.push(MenuEntry::Toggle {
        label: "Receive".to_string(),
        checked: state.receiving,
        command: TrayCommand::SetReceiving(!state.receiving),
    });
    entries.push(MenuEntry::Separator);
    entries.push(action("Open OpenPlay", TrayCommand::OpenWindow));
    entries.push(action("Quit", TrayCommand::Quit));
    entries
}

/// What to do when the window's close button is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    /// Let the app end.
    Quit,
    /// Cancel the close and hide the window; the tray brings it back.
    Hide,
}

/// Closing hides the window only when the tray can bring it back: the tray is
/// on screen, and the window system can hide a window at all. Quit from the
/// tray always quits.
pub fn close_action(quit_requested: bool, tray_visible: bool, can_hide: bool) -> CloseAction {
    if !quit_requested && tray_visible && can_hide {
        CloseAction::Hide
    } else {
        CloseAction::Quit
    }
}

/// Whether eframe's window can be hidden and shown again. On Wayland winit 0.30
/// cannot: `set_visible` is a no-op there, and a minimised window can never be
/// restored by the app. This mirrors winit's own choice of backend: Wayland
/// whenever `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is set and not empty.
pub fn can_hide_window(wayland_display: Option<&str>, wayland_socket: Option<&str>) -> bool {
    let set = |v: Option<&str>| v.is_some_and(|v| !v.is_empty());
    !(set(wayland_display) || set(wayland_socket))
}

/// The app's end of the tray: clicks come in on `commands`, state goes out on
/// `states`. Both are plain channels because the tray runs on its own thread.
pub struct TrayLink {
    pub commands: mpsc::Receiver<TrayCommand>,
    states: mpsc::Sender<TrayState>,
    last: Option<TrayState>,
    /// Set by the tray thread while a tray host shows the icon.
    visible: Arc<AtomicBool>,
}

impl TrayLink {
    pub fn new(
        commands: mpsc::Receiver<TrayCommand>,
        states: mpsc::Sender<TrayState>,
        visible: Arc<AtomicBool>,
    ) -> Self {
        Self {
            commands,
            states,
            last: None,
            visible,
        }
    }

    /// Sends the state to the tray if it changed since the last call.
    pub fn publish(&mut self, state: TrayState) {
        if self.last != Some(state) {
            self.last = Some(state);
            // The tray thread may have ended (no tray host); nothing to do then.
            let _ = self.states.send(state);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_states() -> Vec<TrayState> {
        let mut states = Vec::new();
        for bits in 0..8u8 {
            states.push(TrayState {
                casting: bits & 1 != 0,
                receiving: bits & 2 != 0,
                cast_request: bits & 4 != 0,
            });
        }
        states
    }

    fn flatten(entries: &[MenuEntry]) -> Vec<MenuEntry> {
        let mut out = Vec::new();
        for e in entries {
            out.push(e.clone());
            if let MenuEntry::Submenu { entries, .. } = e {
                out.extend(flatten(entries));
            }
        }
        out
    }

    fn labels(state: &TrayState) -> Vec<String> {
        flatten(&menu(state))
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Action { label, .. }
                | MenuEntry::Toggle { label, .. }
                | MenuEntry::Submenu { label, .. } => Some(label),
                MenuEntry::Separator => None,
            })
            .collect()
    }

    fn commands(state: &TrayState) -> Vec<TrayCommand> {
        flatten(&menu(state))
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Action { command, .. } | MenuEntry::Toggle { command, .. } => {
                    Some(command)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_tray_never_offers_allow() {
        for state in all_states() {
            for label in labels(&state) {
                let lower = label.to_lowercase();
                assert!(
                    !lower.contains("allow") && !lower.contains("accept"),
                    "{label:?} in {state:?}"
                );
            }
        }
    }

    #[test]
    fn a_cast_request_only_opens_the_prompt_window() {
        let asking = TrayState {
            cast_request: true,
            ..Default::default()
        };
        let first = &menu(&asking)[0];
        assert!(matches!(
            first,
            MenuEntry::Action {
                command: TrayCommand::ShowCastPrompt,
                ..
            }
        ));
        assert!(!commands(&TrayState::default()).contains(&TrayCommand::ShowCastPrompt));
    }

    #[test]
    fn every_state_can_open_cast_and_quit() {
        for state in all_states() {
            let cmds = commands(&state);
            for needed in [
                TrayCommand::OpenWindow,
                TrayCommand::OpenToCast,
                TrayCommand::Quit,
            ] {
                assert!(cmds.contains(&needed), "{needed:?} missing in {state:?}");
            }
        }
    }

    #[test]
    fn stop_shows_only_while_casting() {
        for state in all_states() {
            assert_eq!(
                commands(&state).contains(&TrayCommand::StopCasting),
                state.casting,
                "{state:?}"
            );
        }
    }

    #[test]
    fn the_receive_toggle_flips_the_current_state() {
        for receiving in [false, true] {
            let state = TrayState {
                receiving,
                ..Default::default()
            };
            let toggle = menu(&state)
                .into_iter()
                .find_map(|e| match e {
                    MenuEntry::Toggle {
                        checked, command, ..
                    } => Some((checked, command)),
                    _ => None,
                })
                .expect("a Receive toggle");
            assert_eq!(toggle, (receiving, TrayCommand::SetReceiving(!receiving)));
        }
    }

    #[test]
    fn closing_hides_only_when_the_tray_can_bring_it_back() {
        assert_eq!(close_action(false, true, true), CloseAction::Hide);
        // No tray host (GNOME without AppIndicator): hiding would strand it.
        assert_eq!(close_action(false, false, true), CloseAction::Quit);
        // Wayland: the window cannot be hidden.
        assert_eq!(close_action(false, true, false), CloseAction::Quit);
    }

    #[test]
    fn quit_always_quits() {
        for tray in [false, true] {
            for hide in [false, true] {
                assert_eq!(close_action(true, tray, hide), CloseAction::Quit);
            }
        }
    }

    #[test]
    fn wayland_is_detected_as_winit_does() {
        assert!(can_hide_window(None, None));
        assert!(can_hide_window(Some(""), Some("")));
        assert!(!can_hide_window(Some("wayland-0"), None));
        assert!(!can_hide_window(None, Some("3")));
    }

    #[test]
    fn publish_sends_only_changes() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (state_tx, state_rx) = mpsc::channel();
        let mut link = TrayLink::new(cmd_rx, state_tx, Arc::new(AtomicBool::new(true)));
        let a = TrayState::default();
        let b = TrayState { casting: true, ..a };
        link.publish(a);
        link.publish(a);
        link.publish(b);
        assert_eq!(state_rx.try_iter().collect::<Vec<_>>(), vec![a, b]);
        assert!(link.is_visible());
    }
}
