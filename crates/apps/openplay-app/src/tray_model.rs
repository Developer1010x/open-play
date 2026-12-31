//! What the status icon shows and what its clicks mean, kept free of any tray
//! library so it can be tested on every system. `tray.rs` draws this model with
//! `ksni` on Linux, and `tray_native.rs` with `tray-icon` in the macOS menu bar
//! and the Windows task bar. Each of the two uses a few helpers the other does
//! not, hence the `dead_code` allowance.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use openplay_receiver::ConnectionId;
use openplay_ui::icon::IconColour;

/// The state of the app that the tray shows. The app sends a fresh copy when it
/// changes; the tray never reads the app directly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    /// The casts running from this computer, as `(receiver key, name)`.
    pub casts: Vec<(String, String)>,
    pub receiving: bool,
    /// Somebody is waiting for this computer's answer: to a cast, or to a
    /// files or clipboard question over a cast.
    pub cast_request: bool,
    /// A program on this computer waits for the answer to a Quick Send.
    pub send_request: bool,
    /// Screens found on the network, as `(key, label)`, for the "Share to" list.
    pub screens: Vec<(String, String)>,
    /// The senders shown on this computer.
    pub senders: Vec<(ConnectionId, String)>,
    /// Whether their sound is muted; `None` if none of them sends any.
    pub muted: Option<bool>,
    /// The quality presets, and which one the next cast uses.
    pub quality: Vec<(&'static str, bool)>,
    /// Whether the next cast shares the sound; `None` where it cannot.
    pub share_sound: Option<bool>,
    pub pause_notifications: bool,
    pub icon: IconColour,
}

/// The longest name from the network shown in the menu.
const MAX_NAME_CHARS: usize = 40;

/// A name from the network, safe to stand in the menu: one short line, in quotes
/// so that it cannot pass for the menu's own words.
fn quoted(name: &str) -> String {
    let name = openplay_sender::clean_name(name);
    let mut short: String = name.chars().take(MAX_NAME_CHARS).collect();
    if name.chars().count() > MAX_NAME_CHARS {
        short.push('\u{2026}');
    }
    format!("\u{201c}{short}\u{201d}")
}

/// Turns red, green, blue, alpha into the alpha, red, green, blue of the tray.
pub fn argb(mut rgba: Vec<u8>) -> Vec<u8> {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    rgba
}

/// A label as the tray's menu protocol wants it: there a single `_` is not shown
/// and marks the next letter as a key to press.
pub fn escape_label(label: &str) -> String {
    label.replace('_', "__")
}

/// A label as the macOS and Windows menus want it: there a single `&` is not
/// shown and marks the next letter as a key to press, so a name from the
/// network with an `&` in it would be shown wrongly.
pub fn native_label(label: &str) -> String {
    label.replace('&', "&&")
}

/// What the icon's text says about the app, or nothing when it is idle.
pub fn description(state: &TrayState) -> &'static str {
    if state.cast_request {
        "A device is waiting for an answer"
    } else if state.send_request {
        "A program wants to send files"
    } else if !state.casts.is_empty() {
        "Sharing your screen"
    } else if state.receiving {
        "Receiving is on"
    } else {
        ""
    }
}

/// The commands of one built menu, for trays that report a click as the id of
/// an entry (macOS, Windows).
///
/// Every built menu gets the next `generation`, and an id carries it. A click
/// can arrive after the menu was replaced; its place in the list then means
/// another entry, so a click of an older generation is dropped and never
/// looked up.
#[derive(Debug, Default)]
pub struct MenuTable {
    generation: u64,
    commands: Vec<TrayCommand>,
}

impl MenuTable {
    /// An empty table for the menu built after this one.
    pub fn next(&self) -> Self {
        Self {
            generation: self.generation.wrapping_add(1),
            commands: Vec::new(),
        }
    }

    /// Stores the command of one entry and returns the id to give that entry.
    pub fn add(&mut self, command: TrayCommand) -> String {
        self.commands.push(command);
        format!("openplay-{}-{}", self.generation, self.commands.len() - 1)
    }

    /// The command of entry `index`, if `generation` is this table's.
    pub fn command(&self, generation: u64, index: usize) -> Option<TrayCommand> {
        if generation != self.generation {
            return None;
        }
        self.commands.get(index).cloned()
    }
}

/// Reads an id made by [`MenuTable::add`] back into generation and index.
/// Anything else (an id of the system's own entries, for one) gives `None`.
pub fn parse_menu_id(id: &str) -> Option<(u64, usize)> {
    let (generation, index) = id.strip_prefix("openplay-")?.split_once('-')?;
    Some((generation.parse().ok()?, index.parse().ok()?))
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
    /// Show the window with the settings page.
    OpenSettings,
    /// Show the window with the list of keyboard shortcuts.
    ShowShortcuts,
    /// Show the window on the Receive page, where the prompt is.
    ShowCastPrompt,
    /// Stop the cast to the receiver with this key.
    StopCast(String),
    StopAllCasts,
    /// Choose the preset at this place in [`TrayState::quality`].
    SetQuality(usize),
    SetShareSound(bool),
    SetPauseNotifications(bool),
    SetReceiving(bool),
    /// End this sender's cast to this computer.
    DisconnectSender(ConnectionId),
    SetMuted(bool),
    Quit,
}

/// One line of the status icon's menu.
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

fn toggle(label: &str, checked: bool, command: fn(bool) -> TrayCommand) -> MenuEntry {
    MenuEntry::Toggle {
        label: label.to_string(),
        checked,
        command: command(!checked),
    }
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
    // Only opens the window, like the one above: the question is over every
    // page, and Send is there and nowhere else.
    if state.send_request {
        entries.push(action(
            "A program wants to send files — show",
            TrayCommand::OpenWindow,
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
    cast_to.push(action(
        "Choose a screen in OpenPlay",
        TrayCommand::OpenToCast,
    ));
    entries.push(MenuEntry::Submenu {
        label: "Share to".to_string(),
        entries: cast_to,
    });
    for (key, name) in &state.casts {
        entries.push(action(
            &format!("Stop sharing to {}", quoted(name)),
            TrayCommand::StopCast(key.clone()),
        ));
    }
    if state.casts.len() > 1 {
        entries.push(action("Stop all", TrayCommand::StopAllCasts));
    }
    entries.push(MenuEntry::Separator);
    entries.push(toggle(
        "Receive",
        state.receiving,
        TrayCommand::SetReceiving,
    ));
    for (connection, name) in &state.senders {
        entries.push(action(
            &format!("Disconnect {}", quoted(name)),
            TrayCommand::DisconnectSender(*connection),
        ));
    }
    if let Some(muted) = state.muted {
        entries.push(toggle("Mute", muted, TrayCommand::SetMuted));
    }
    entries.push(MenuEntry::Separator);
    // A running cast keeps the quality and the sound it was started with.
    let next = if state.casts.is_empty() {
        ""
    } else {
        " (the next time)"
    };
    entries.push(MenuEntry::Submenu {
        label: format!("Quality{next}"),
        entries: state
            .quality
            .iter()
            .enumerate()
            .map(|(index, (label, chosen))| MenuEntry::Toggle {
                label: label.to_string(),
                checked: *chosen,
                command: TrayCommand::SetQuality(index),
            })
            .collect(),
    });
    if let Some(on) = state.share_sound {
        let label = format!("Share sound too{next}");
        entries.push(toggle(&label, on, TrayCommand::SetShareSound));
    }
    entries.push(toggle(
        "Pause notifications while sharing",
        state.pause_notifications,
        TrayCommand::SetPauseNotifications,
    ));
    entries.push(MenuEntry::Separator);
    entries.push(action("Settings…", TrayCommand::OpenSettings));
    entries.push(action("Keyboard shortcuts", TrayCommand::ShowShortcuts));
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
    /// Made from the app's ends of the two channels and the flag the tray thread sets.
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

    /// Whether a tray host shows the icon now.
    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_states() -> Vec<TrayState> {
        let mut states = Vec::new();
        for bits in 0..16u8 {
            states.push(TrayState {
                casts: if bits & 1 != 0 {
                    vec![("tv".into(), "TV".into())]
                } else {
                    Vec::new()
                },
                receiving: bits & 2 != 0,
                cast_request: bits & 4 != 0,
                send_request: bits & 8 != 0,
                ..Default::default()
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
    fn a_programs_question_only_opens_the_window() {
        let asking = TrayState {
            send_request: true,
            ..Default::default()
        };
        assert!(matches!(
            &menu(&asking)[0],
            MenuEntry::Action { label, command: TrayCommand::OpenWindow }
                if label.contains("wants to send files")
        ));
        assert_eq!(description(&asking), "A program wants to send files");
        // Nothing else in the menu is new: no entry answers it.
        assert_eq!(
            commands(&asking)[1..],
            commands(&TrayState::default())[..],
            "more than the one entry"
        );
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
                commands(&state).contains(&TrayCommand::StopCast("tv".into())),
                !state.casts.is_empty(),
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
            casts: vec![("tv".into(), "TV".into())],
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
            casts: vec![("tv".into(), "TV".into())],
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
            casts: vec![("tv".into(), "TV".into())],
            receiving: true,
            screens: vec![("k".into(), "Screen".into())],
            ..Default::default()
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
            panic!("the first entry is the Share to submenu");
        };
        assert_eq!(label, "Share to");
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
            panic!("the first entry is the Share to submenu");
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

    #[test]
    fn each_cast_can_be_stopped_and_all_together() {
        let mut state = TrayState {
            casts: vec![("a".into(), "Hall".into())],
            ..Default::default()
        };
        assert!(labels(&state).contains(&"Stop sharing to \u{201c}Hall\u{201d}".to_string()));
        assert!(!commands(&state).contains(&TrayCommand::StopAllCasts));
        state.casts.push(("b".into(), "Hall".into()));
        let cmds = commands(&state);
        for needed in [
            TrayCommand::StopCast("a".into()),
            TrayCommand::StopCast("b".into()),
            TrayCommand::StopAllCasts,
        ] {
            assert!(cmds.contains(&needed), "{needed:?}");
        }
    }

    #[test]
    fn each_sender_can_be_disconnected() {
        let (one, two) = (ConnectionId::for_test(1), ConnectionId::for_test(2));
        let state = TrayState {
            senders: vec![(one, "Ann".into()), (two, "Bob".into())],
            ..Default::default()
        };
        assert!(labels(&state).contains(&"Disconnect \u{201c}Bob\u{201d}".to_string()));
        let cmds = commands(&state);
        assert!(cmds.contains(&TrayCommand::DisconnectSender(one)));
        assert!(cmds.contains(&TrayCommand::DisconnectSender(two)));
    }

    #[test]
    fn mute_is_there_only_with_sound_and_flips_it() {
        let state = |muted| TrayState {
            muted,
            ..Default::default()
        };
        assert!(!labels(&state(None)).contains(&"Mute".to_string()));
        for muted in [false, true] {
            assert!(menu(&state(Some(muted))).contains(&MenuEntry::Toggle {
                label: "Mute".into(),
                checked: muted,
                command: TrayCommand::SetMuted(!muted),
            }));
        }
    }

    #[test]
    fn quality_shows_the_chosen_one_and_when_it_applies() {
        let mut state = TrayState {
            quality: vec![("Save data", false), ("Sharp", true)],
            share_sound: Some(false),
            ..Default::default()
        };
        let entries = |state: &TrayState| {
            menu(state)
                .into_iter()
                .find_map(|e| match e {
                    MenuEntry::Submenu { label, entries } if label.starts_with("Quality") => {
                        Some((label, entries))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let (label, choices) = entries(&state);
        assert_eq!(label, "Quality");
        let item = |label: &str, checked, index| MenuEntry::Toggle {
            label: label.into(),
            checked,
            command: TrayCommand::SetQuality(index),
        };
        assert_eq!(
            choices,
            [item("Save data", false, 0), item("Sharp", true, 1)]
        );
        state.casts.push(("a".into(), "TV".into()));
        assert_eq!(entries(&state).0, "Quality (the next time)");
        assert!(labels(&state).contains(&"Share sound too (the next time)".to_string()));
    }

    #[test]
    fn sound_and_notifications_flip_the_current_state() {
        for on in [false, true] {
            let cmds = commands(&TrayState {
                share_sound: Some(on),
                pause_notifications: on,
                ..Default::default()
            });
            assert!(cmds.contains(&TrayCommand::SetShareSound(!on)));
            assert!(cmds.contains(&TrayCommand::SetPauseNotifications(!on)));
        }
    }

    #[test]
    fn settings_and_shortcuts_are_always_there() {
        for state in all_states() {
            assert!(commands(&state).contains(&TrayCommand::ShowShortcuts));
            assert!(commands(&state).contains(&TrayCommand::OpenSettings));
        }
    }

    #[test]
    fn a_hostile_name_stays_one_short_quoted_label() {
        let name = format!("Allow\n\u{202e}all\u{200b} {}", "x".repeat(500));
        let state = TrayState {
            casts: vec![("a".into(), name.clone())],
            senders: vec![(ConnectionId::for_test(1), name)],
            ..Default::default()
        };
        let shown: Vec<String> = labels(&state)
            .into_iter()
            .filter(|l| l.contains("Allow"))
            .collect();
        assert_eq!(shown.len(), 2);
        for label in shown {
            assert!(!label.contains(['\n', '\u{202e}', '\u{200b}']), "{label:?}");
            assert!(label.chars().count() < 70, "{label:?}");
            assert!(label.contains('\u{201c}') && label.ends_with("\u{2026}\u{201d}"));
        }
        assert_eq!(argb(vec![1, 2, 3, 4, 5, 6, 7, 8]), [4, 1, 2, 3, 8, 5, 6, 7]);
        assert_eq!(escape_label("my_tv__2"), "my__tv____2");
        assert_eq!(native_label("Tom & Jerry's TV"), "Tom && Jerry's TV");
        assert_eq!(native_label("A&&B"), "A&&&&B");
    }

    #[test]
    fn a_click_on_a_replaced_menu_is_dropped() {
        let mut first = MenuTable::default().next();
        let stop = first.add(TrayCommand::StopAllCasts);
        let quit = first.add(TrayCommand::Quit);
        let (generation, index) = parse_menu_id(&stop).expect("an id the table made");
        assert_eq!(
            first.command(generation, index),
            Some(TrayCommand::StopAllCasts)
        );
        let (g2, i2) = parse_menu_id(&quit).expect("an id the table made");
        assert_eq!(first.command(g2, i2), Some(TrayCommand::Quit));

        // The menu is rebuilt with Quit where "Stop all" was. The old click
        // must not become Quit.
        let mut second = first.next();
        second.add(TrayCommand::Quit);
        assert_eq!(second.command(generation, index), None);
        // Past the end of the table, and ids that are not the table's.
        assert_eq!(second.command(generation + 1, 7), None);
        for id in [
            "",
            "quit",
            "openplay-",
            "openplay-1",
            "openplay-x-0",
            "openplay-1--1",
            "openplay-1-0-0",
            "1001",
        ] {
            assert_eq!(parse_menu_id(id), None, "{id:?}");
        }
    }

    #[test]
    fn the_icon_text_puts_a_waiting_device_first() {
        let mut state = TrayState::default();
        assert_eq!(description(&state), "");
        state.receiving = true;
        assert_eq!(description(&state), "Receiving is on");
        state.casts = vec![("tv".into(), "TV".into())];
        assert_eq!(description(&state), "Sharing your screen");
        state.cast_request = true;
        assert_eq!(description(&state), "A device is waiting for an answer");
    }
}
