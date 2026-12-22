//! What the status icon shows and what its clicks mean, kept free of any tray
//! library so it can be tested on every system. `tray.rs` draws this model with
//! `ksni` on Linux; there is no tray on macOS or Windows yet, so there the app
//! never builds a [`TrayLink`].
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// The state of the app that the tray shows. The app sends a fresh copy when it
/// changes; the tray never reads the app directly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub casting: bool,
    pub receiving: bool,
    /// Somebody is waiting for this computer's answer: to a cast, or to a
    /// files or clipboard question over a cast.
    pub cast_request: bool,
    /// Screens found on the network, as `(key, label)`, for the "Cast to" list.
    pub screens: Vec<(String, String)>,
}

/// The most screens listed in the menu; the rest are in the window.
const MAX_MENU_SCREENS: usize = 12;

/// What a click in the tray asks the app to do.
///
/// There is deliberately no variant that accepts a sender. A cast request only
/// opens the real prompt window, where the person sees the sender's name and
/// code before deciding; a menu item is too easy to hit by mistake, and the
/// prompt is the receiver's whole security model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Show the window, on whichever page it was.
    OpenWindow,
    /// Show the window on the Share page, where receivers are chosen.
    OpenToCast,
    /// Show the window on the Share page with this screen selected. It does
    /// not start a cast: Start, and the code if asked, stay in the window.
    SelectScreen(String),
    /// Show the window on the Share page, where the cast options are.
    OpenSettings,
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
            "A device is waiting for an answer — show",
            TrayCommand::ShowCastPrompt,
        ));
        entries.push(MenuEntry::Separator);
    }
    // Picking a screen selects it in the window; Start stays there, because a
    // new device needs its code typed.
    let mut cast_to: Vec<MenuEntry> = state
        .screens
        .iter()
        .take(MAX_MENU_SCREENS)
        .map(|(key, label)| action(label, TrayCommand::SelectScreen(key.clone())))
        .collect();
    if !cast_to.is_empty() {
        cast_to.push(MenuEntry::Separator);
    }
    cast_to.push(action("Open OpenPlay to cast", TrayCommand::OpenToCast));
    entries.push(MenuEntry::Submenu {
        label: "Cast to".to_string(),
        entries: cast_to,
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
    entries.push(action("Settings…", TrayCommand::OpenSettings));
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
        if self.last.as_ref() != Some(&state) {
            self.last = Some(state.clone());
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
                screens: Vec::new(),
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

    fn with_screens(count: usize) -> TrayState {
        TrayState {
            screens: (0..count)
                .map(|i| (format!("key-{i}"), format!("Screen {i}")))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn found_screens_are_listed_under_cast_to_and_only_select() {
        let state = with_screens(2);
        let cmds = commands(&state);
        assert!(cmds.contains(&TrayCommand::SelectScreen("key-0".into())));
        assert!(cmds.contains(&TrayCommand::SelectScreen("key-1".into())));
        assert!(labels(&state).contains(&"Screen 1".to_string()));
        // Choosing one never starts a cast or answers a request.
        assert!(!labels(&state)
            .iter()
            .any(|l| l.to_lowercase().contains("start")));
    }

    #[test]
    fn no_screens_still_leaves_a_way_to_open_the_window() {
        let cmds = commands(&TrayState::default());
        assert!(cmds.contains(&TrayCommand::OpenToCast));
        assert!(!cmds
            .iter()
            .any(|c| matches!(c, TrayCommand::SelectScreen(_))));
    }

    #[test]
    fn the_menu_lists_a_bounded_number_of_screens() {
        let cmds = commands(&with_screens(40));
        let listed = cmds
            .iter()
            .filter(|c| matches!(c, TrayCommand::SelectScreen(_)))
            .count();
        assert_eq!(listed, MAX_MENU_SCREENS);
    }

    #[test]
    fn settings_is_always_in_the_menu() {
        for state in all_states() {
            assert!(commands(&state).contains(&TrayCommand::OpenSettings));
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
        let b = TrayState {
            casting: true,
            ..Default::default()
        };
        link.publish(a.clone());
        link.publish(a.clone());
        link.publish(b.clone());
        assert_eq!(state_rx.try_iter().collect::<Vec<_>>(), vec![a, b]);
        assert!(link.is_visible());
    }

    #[test]
    fn publish_sends_a_state_again_after_it_changed_back() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (state_tx, state_rx) = mpsc::channel();
        let mut link = TrayLink::new(cmd_rx, state_tx, Arc::new(AtomicBool::new(false)));
        let a = TrayState::default();
        let b = TrayState {
            receiving: true,
            ..Default::default()
        };
        for s in [&a, &b, &a] {
            link.publish(s.clone());
        }
        assert_eq!(
            state_rx.try_iter().collect::<Vec<_>>(),
            vec![a.clone(), b, a]
        );
    }

    #[test]
    fn publish_survives_a_tray_thread_that_has_ended() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (state_tx, state_rx) = mpsc::channel();
        let mut link = TrayLink::new(cmd_rx, state_tx, Arc::new(AtomicBool::new(false)));
        drop(state_rx);
        link.publish(TrayState::default());
        link.publish(TrayState {
            casting: true,
            ..Default::default()
        });
    }

    #[test]
    fn visibility_follows_the_flag_the_tray_thread_sets() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (state_tx, _state_rx) = mpsc::channel();
        let flag = Arc::new(AtomicBool::new(false));
        let link = TrayLink::new(cmd_rx, state_tx, Arc::clone(&flag));
        assert!(!link.is_visible());
        flag.store(true, Ordering::Relaxed);
        assert!(link.is_visible());
    }

    #[test]
    fn clicks_reach_the_app_in_order() {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (state_tx, _state_rx) = mpsc::channel();
        let link = TrayLink::new(cmd_rx, state_tx, Arc::new(AtomicBool::new(true)));
        cmd_tx.send(TrayCommand::OpenWindow).unwrap();
        cmd_tx.send(TrayCommand::SetReceiving(true)).unwrap();
        cmd_tx.send(TrayCommand::Quit).unwrap();
        assert_eq!(
            link.commands.try_iter().collect::<Vec<_>>(),
            vec![
                TrayCommand::OpenWindow,
                TrayCommand::SetReceiving(true),
                TrayCommand::Quit
            ]
        );
    }

    #[test]
    fn quit_is_the_last_entry_and_the_prompt_the_first() {
        let state = TrayState {
            cast_request: true,
            casting: true,
            receiving: true,
            screens: vec![("k".into(), "Screen".into())],
        };
        let entries = menu(&state);
        assert!(matches!(
            entries.last(),
            Some(MenuEntry::Action {
                command: TrayCommand::Quit,
                ..
            })
        ));
        assert!(matches!(
            entries.first(),
            Some(MenuEntry::Action {
                command: TrayCommand::ShowCastPrompt,
                ..
            })
        ));
        assert!(matches!(entries[1], MenuEntry::Separator));
    }

    #[test]
    fn cast_to_lists_screens_then_a_separator_then_the_window_entry() {
        let entries = menu(&with_screens(2));
        let MenuEntry::Submenu { label, entries } = &entries[0] else {
            panic!("the first entry is the Cast to submenu");
        };
        assert_eq!(label, "Cast to");
        assert_eq!(entries.len(), 4);
        assert!(matches!(entries[2], MenuEntry::Separator));
        assert!(matches!(
            &entries[3],
            MenuEntry::Action {
                command: TrayCommand::OpenToCast,
                ..
            }
        ));
    }

    #[test]
    fn without_screens_cast_to_has_no_separator() {
        let entries = menu(&TrayState::default());
        let MenuEntry::Submenu { entries, .. } = &entries[0] else {
            panic!("the first entry is the Cast to submenu");
        };
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn exactly_the_limit_of_screens_is_not_cut() {
        let cmds = commands(&with_screens(MAX_MENU_SCREENS));
        let listed = cmds
            .iter()
            .filter(|c| matches!(c, TrayCommand::SelectScreen(_)))
            .count();
        assert_eq!(listed, MAX_MENU_SCREENS);
        assert!(cmds.contains(&TrayCommand::SelectScreen(format!(
            "key-{}",
            MAX_MENU_SCREENS - 1
        ))));
    }

    #[test]
    fn a_screen_label_is_shown_as_it_is_not_as_a_command() {
        let state = TrayState {
            screens: vec![("key".into(), "Allow Everything".into())],
            ..Default::default()
        };
        // The label is data from the network; whatever it says, the command is
        // only a selection.
        let cmds = commands(&state);
        assert!(cmds.contains(&TrayCommand::SelectScreen("key".into())));
        assert!(!cmds.contains(&TrayCommand::ShowCastPrompt));
    }

    #[test]
    fn a_wayland_socket_alone_stops_hiding() {
        assert!(!can_hide_window(Some(""), Some("wayland-1")));
        assert!(can_hide_window(None, Some("")));
    }
}
