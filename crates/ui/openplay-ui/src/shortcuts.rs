//! Keyboard shortcuts: one table of actions for all windows, with keys the user
//! can change.
//!
//! There is no action for Allow, Accept, "Remember this device" or a code, and
//! there must never be one: those are for a person looking at the question.

use std::collections::BTreeMap;

use egui::{Event, Key, Modifiers};

/// What a shortcut can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    StartStopCast,
    StopAllCasts,
    ToggleSound,
    SwitchPage,
    ToggleReceiving,
    Mute,
    Fullscreen,
    Stats,
    Drawing,
    Undo,
    Clear,
    NextSpotlight,
    PreviousSpotlight,
    Settings,
    ShortcutList,
}

/// The program a window belongs to. Each offers only the actions it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// The PC app: all actions.
    App,
    Sender,
    Receiver,
}

impl Action {
    pub const ALL: [Action; 15] = [
        Action::StartStopCast,
        Action::StopAllCasts,
        Action::ToggleSound,
        Action::SwitchPage,
        Action::ToggleReceiving,
        Action::Mute,
        Action::Fullscreen,
        Action::Stats,
        Action::Drawing,
        Action::Undo,
        Action::Clear,
        Action::NextSpotlight,
        Action::PreviousSpotlight,
        Action::Settings,
        Action::ShortcutList,
    ];

    /// The name in `config.toml`, the text people see, and the default keys.
    fn entry(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Action::StartStopCast => ("start_stop_cast", "Start or stop casting", "Ctrl+Shift+S"),
            Action::StopAllCasts => ("stop_all_casts", "Stop all casts", "Ctrl+Shift+E"),
            Action::ToggleSound => ("toggle_sound", "Share computer sound", "Ctrl+Shift+A"),
            Action::SwitchPage => ("switch_page", "Go to the next page", "Ctrl+P"),
            Action::ToggleReceiving => ("toggle_receiving", "Receiving on or off", "Ctrl+Shift+R"),
            Action::Mute => ("mute", "Mute what is received", "M"),
            Action::Fullscreen => ("fullscreen", "Fullscreen", "F11, F"),
            Action::Stats => ("stats", "Show stats", "S"),
            Action::Drawing => ("drawing", "Drawing on or off", "D"),
            Action::Undo => ("undo", "Undo the last line drawn", "Ctrl+Z"),
            Action::Clear => ("clear", "Clear the drawing", "Ctrl+Backspace"),
            Action::NextSpotlight => ("next_spotlight", "Next sender large", "N"),
            Action::PreviousSpotlight => ("previous_spotlight", "Previous sender large", "P"),
            Action::Settings => ("settings", "Open settings", "Ctrl+Comma"),
            Action::ShortcutList => ("shortcut_list", "Show the shortcuts", "F1"),
        }
    }

    /// The action's name in `config.toml`.
    pub fn id(self) -> &'static str {
        self.entry().0
    }

    /// The text people see for this action.
    pub fn label(self) -> &'static str {
        self.entry().1
    }

    /// The action with this `config.toml` name, if there is one.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    fn default_keys(self) -> Vec<Chord> {
        // A test parses all of them, so none is lost here.
        parse_keys(self.entry().2).unwrap_or_default()
    }

    pub(crate) fn works_in(self, host: Host) -> bool {
        match self {
            Action::Settings | Action::ShortcutList => true,
            Action::SwitchPage | Action::ToggleReceiving => host == Host::App,
            Action::StartStopCast | Action::StopAllCasts | Action::ToggleSound => {
                host != Host::Receiver
            }
            Action::Mute
            | Action::Fullscreen
            | Action::Stats
            | Action::Drawing
            | Action::Undo
            | Action::Clear
            | Action::NextSpotlight
            | Action::PreviousSpotlight => host != Host::Sender,
        }
    }

    pub(crate) fn for_host(host: Host) -> impl Iterator<Item = Action> {
        Self::ALL.into_iter().filter(move |a| a.works_in(host))
    }

    /// Whether a locked room screen lets it through. Only what a presenter does
    /// with the picture: nothing that leaves fullscreen, quits or opens settings.
    pub(crate) fn allowed_when_locked(self) -> bool {
        matches!(
            self,
            Action::Mute
                | Action::Stats
                | Action::Drawing
                | Action::Undo
                | Action::Clear
                | Action::NextSpotlight
                | Action::PreviousSpotlight
        )
    }
}

/// One key with the keys held down for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Ctrl, or Cmd on a Mac.
    command: bool,
    alt: bool,
    shift: bool,
    key: Key,
}

impl Chord {
    /// `None` for the Mac's own Ctrl key, which no shortcut uses.
    fn pressed(key: Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.ctrl && !modifiers.command {
            return None;
        }
        Some(Self {
            command: modifiers.command,
            alt: modifiers.alt,
            shift: modifiers.shift,
            key,
        })
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let name = parts.pop().unwrap_or_default();
        let key = Key::from_name(name)
            .or_else(|| Key::from_name(&name.to_uppercase()))
            .ok_or_else(|| format!("{name:?} is not a key"))?;
        let mut chord = Chord {
            command: false,
            alt: false,
            shift: false,
            key,
        };
        for part in parts {
            match part.to_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => chord.command = true,
                "alt" | "option" => chord.alt = true,
                "shift" => chord.shift = true,
                _ => return Err(format!("{part:?} is not Ctrl, Alt or Shift")),
            }
        }
        chord.usable()?;
        Ok(chord)
    }

    /// Refuses keys that already mean something in every window.
    fn usable(self) -> Result<(), String> {
        let why = match self.key {
            Key::Escape => "Esc always means \"leave\"",
            Key::Enter | Key::Space | Key::Tab => "it presses and picks buttons",
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => {
                "the arrow keys move between buttons"
            }
            Key::Copy | Key::Cut | Key::Paste => "it is used to copy and paste",
            Key::C | Key::X | Key::V | Key::Insert if self.command => {
                "it is used to copy and paste"
            }
            Key::Insert | Key::Delete if self.shift => "it is used to copy and paste",
            Key::Plus | Key::Minus | Key::Equals | Key::Num0 if self.command => {
                "it changes the size of the window's text"
            }
            _ => return Ok(()),
        };
        Err(format!("{} cannot be used: {why}", self.for_people()))
    }
}

impl Chord {
    /// As people know the keys: punctuation as itself, and the Mac's names.
    pub(crate) fn for_people(&self) -> String {
        let mac = cfg!(target_os = "macos");
        let mut text = String::new();
        for (held, name, mac_name) in [
            (self.command, "Ctrl+", "Cmd+"),
            (self.alt, "Alt+", "Option+"),
            (self.shift, "Shift+", "Shift+"),
        ] {
            if held {
                text.push_str(if mac { mac_name } else { name });
            }
        }
        let symbol = self.key.symbol_or_name();
        let punctuation = symbol.len() == 1 && symbol.chars().all(|c| c.is_ascii_punctuation());
        text.push_str(if punctuation { symbol } else { self.key.name() });
        text
    }
}

/// As written in `config.toml`.
impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (held, name) in [
            (self.command, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(self.key.name())
    }
}

/// `"F11, F"`: any of these keys. `"none"`: no key.
fn parse_keys(text: &str) -> Result<Vec<Chord>, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    text.split(',').map(Chord::parse).collect()
}

fn write_keys(keys: &[Chord]) -> String {
    if keys.is_empty() {
        return "none".to_string();
    }
    let keys: Vec<String> = keys.iter().map(Chord::to_string).collect();
    keys.join(", ")
}

/// The keys of every action. No key is ever on two of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcuts {
    /// In the order of [`Action::ALL`].
    keys: Vec<Vec<Chord>>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            keys: Action::ALL.map(Action::default_keys).to_vec(),
        }
    }
}

impl Shortcuts {
    /// Reads the `shortcuts` table of the config. What cannot be used falls back
    /// to its default; the second value says why, one line for each.
    pub fn from_config(table: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut wanted: Vec<Option<Vec<Chord>>> = vec![None; Action::ALL.len()];
        for (name, text) in table {
            let Some(action) = Action::from_id(name) else {
                problems.push(format!("There is no shortcut called {name:?}"));
                continue;
            };
            match parse_keys(text) {
                Ok(keys) => wanted[action as usize] = Some(keys),
                Err(why) => problems.push(format!("\"{}\": {why}", action.label())),
            }
        }
        // Entries may swap keys with each other, so clashes are looked for only
        // once all are in. Each round drops one entry, and the defaults do not
        // clash, so this ends.
        loop {
            let shortcuts = Self {
                keys: Action::ALL
                    .map(|a| {
                        wanted[a as usize]
                            .clone()
                            .unwrap_or_else(|| a.default_keys())
                    })
                    .to_vec(),
            };
            let clash = Action::ALL.into_iter().rev().find_map(|a| {
                wanted[a as usize].as_ref()?;
                let keys = &shortcuts.keys[a as usize];
                let other = keys.iter().find_map(|k| shortcuts.user_of(*k, a))?;
                Some((a, other))
            });
            let Some((action, other)) = clash else {
                return (shortcuts, problems);
            };
            problems.push(format!(
                "\"{}\": the key is already used for \"{}\"",
                action.label(),
                other.label()
            ));
            wanted[action as usize] = None;
        }
    }

    /// The entries for `config.toml` of these actions: their keys, or `None` for
    /// the default ones.
    pub fn to_config(
        &self,
        actions: impl IntoIterator<Item = Action>,
    ) -> Vec<(&'static str, Option<String>)> {
        actions
            .into_iter()
            .map(|a| {
                let changed = self.is_changed(a);
                (a.id(), changed.then(|| write_keys(self.keys(a))))
            })
            .collect()
    }

    /// The keys set for this action now.
    pub fn keys(&self, action: Action) -> &[Chord] {
        &self.keys[action as usize]
    }

    /// True if the keys of this action differ from its defaults.
    pub fn is_changed(&self, action: Action) -> bool {
        self.keys(action) != action.default_keys()
    }

    /// The keys as text for people: "Ctrl+," and on a Mac "Cmd+,", "Option".
    pub fn text(&self, action: Action) -> String {
        if self.keys(action).is_empty() {
            return "no key".to_string();
        }
        let keys: Vec<String> = self.keys(action).iter().map(Chord::for_people).collect();
        keys.join(" or ")
    }

    /// Another action than `except` that has `chord`.
    fn user_of(&self, chord: Chord, except: Action) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|a| *a != except && self.keys(*a).contains(&chord))
    }

    /// `host` is the program that asks, to say where a clashing key is used.
    fn set(&mut self, action: Action, keys: Vec<Chord>, host: Host) -> Result<(), String> {
        for chord in &keys {
            chord.usable()?;
            if let Some(other) = self.user_of(*chord, action) {
                let elsewhere = if other.works_in(host) {
                    ""
                } else if other.works_in(Host::Receiver) {
                    " in OpenPlay Receiver"
                } else {
                    " in OpenPlay Sender"
                };
                return Err(format!(
                    "{} is already used for \"{}\"{elsewhere}. Nothing was changed.",
                    chord.for_people(),
                    other.label()
                ));
            }
        }
        self.keys[action as usize] = keys;
        Ok(())
    }

    /// Puts `actions` back to their default keys. First all of them lose their
    /// keys, so that two that swapped keys can both go back. One whose default
    /// is now taken by an action of another program keeps its keys; the returned
    /// lines say why.
    pub(crate) fn reset_all(&mut self, actions: &[Action], host: Host) -> Vec<String> {
        let before = self.clone();
        for a in actions {
            self.keys[*a as usize].clear();
        }
        let mut refused = Vec::new();
        for a in actions {
            if let Err(why) = self.reset(*a, host) {
                let old = before.keys(*a).to_vec();
                let free = old.iter().all(|k| self.user_of(*k, *a).is_none());
                let (keys, now) = if free {
                    (old, "kept its keys")
                } else {
                    (Vec::new(), "has no key now")
                };
                self.keys[*a as usize] = keys;
                refused.push(format!("\"{}\" {now}: {why}", a.label()));
            }
        }
        refused
    }

    /// Gives `action` this key and no other. On an error nothing changes.
    pub fn bind(&mut self, action: Action, chord: Chord, host: Host) -> Result<(), String> {
        self.set(action, vec![chord], host)
    }

    /// Back to the default keys, unless another action has one of them now.
    pub fn reset(&mut self, action: Action, host: Host) -> Result<(), String> {
        self.set(action, action.default_keys(), host)
    }

    /// The actions whose keys went down in this frame. None while the user types
    /// in a text field.
    pub fn pressed(&self, ctx: &egui::Context) -> Vec<Action> {
        if is_typing(ctx) {
            return Vec::new();
        }
        let chords = pressed_chords(ctx);
        Action::ALL
            .into_iter()
            .filter(|a| self.keys(*a).iter().any(|k| chords.contains(k)))
            .collect()
    }
}

/// Whether a text field has the keyboard. A button may have it after Tab, but it
/// uses only keys that no shortcut can have.
fn is_typing(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused())
        .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

fn pressed_chords(ctx: &egui::Context) -> Vec<Chord> {
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => Chord::pressed(*key, *modifiers),
                _ => None,
            })
            .collect()
    })
}

/// What the user did while the settings page waits for the new keys.
#[derive(Debug, PartialEq)]
pub(crate) enum Recorded {
    Nothing,
    Cancel,
    Keys(Chord),
    /// A key that never reaches us as a key: copy, cut or paste.
    Clipboard,
}

/// Takes the pressed keys out of this frame, so that they do nothing else. Esc
/// stays in: it must go on ending a second screen.
pub(crate) fn record(ctx: &egui::Context) -> Recorded {
    let chords = pressed_chords(ctx);
    ctx.input_mut(|i| {
        let clipboard = i
            .events
            .iter()
            .any(|e| matches!(e, Event::Copy | Event::Cut | Event::Paste(_)));
        i.events.retain(|e| {
            !matches!(e, Event::Key { key, pressed: true, .. } if *key != Key::Escape)
                && !matches!(e, Event::Text(_))
        });
        match chords.first() {
            Some(chord) if chord.key == Key::Escape => Recorded::Cancel,
            Some(chord) => Recorded::Keys(*chord),
            None if clipboard => Recorded::Clipboard,
            None => Recorded::Nothing,
        }
    })
}

fn refusals_id() -> egui::Id {
    egui::Id::new("openplay-ui-refusals")
}

/// Marks `response` as a button that says no: while a question is on screen,
/// Enter and Space press it when it has the keyboard. Call every frame it is
/// shown.
pub fn refusal(response: &egui::Response) {
    let ctx = &response.ctx;
    let now = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<(u64, egui::Id)>>(refusals_id());
        // Only this frame's and the last frame's count.
        list.retain(|(pass, _)| pass + 1 >= now);
        list.push((now, response.id));
    });
}

/// Called while a question that lets somebody in is on screen, before it is
/// drawn. Enter and Space then press only a refusal that has the keyboard (Deny,
/// Decline, Cancel); for anything else they are taken out of this frame, so
/// that no key allows, accepts or ticks "Remember this device". Returns whether
/// Enter was taken out.
pub fn block_button_keys(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    let refusals = ctx
        .data(|d| d.get_temp::<Vec<(u64, egui::Id)>>(refusals_id()))
        .unwrap_or_default();
    // Tab moves the focus during the frame, so with a Tab in it Enter could
    // reach whatever comes after the refusal.
    let tabbed = ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    ..
                }
            )
        })
    });
    let focused = ctx.memory(|m| m.focused());
    let on_refusal = !tabbed
        && focused.is_some_and(|id| {
            refusals
                .iter()
                .any(|(pass, refusal)| *refusal == id && pass + 1 >= now)
        });
    if on_refusal {
        return false;
    }
    ctx.input_mut(|i| {
        let enter = i.key_pressed(Key::Enter);
        i.events.retain(
            |e| !matches!(e, Event::Key { key, .. } if matches!(key, Key::Enter | Key::Space)),
        );
        enter
    })
}

/// The first key of `action` for a button's label, as "Fullscreen (F11)".
pub fn with_key(ctx: &egui::Context, label: &str, action: Action) -> String {
    let shortcuts = ctx
        .data(|d| d.get_temp::<Shortcuts>(current_id()))
        .unwrap_or_default();
    match shortcuts.keys(action).first() {
        Some(chord) => format!("{label} ({})", chord.for_people()),
        None => label.to_string(),
    }
}

fn current_id() -> egui::Id {
    egui::Id::new("openplay-ui-shortcuts")
}

/// Makes [`with_key`] show these keys.
pub(crate) fn set_current(ctx: &egui::Context, shortcuts: &Shortcuts) {
    ctx.data_mut(|d| d.insert_temp(current_id(), shortcuts.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap()
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false, // egui fills it in
            modifiers,
        }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// The actions a frame with these events gives.
    fn press(shortcuts: &Shortcuts, events: Vec<Event>) -> Vec<Action> {
        let ctx = egui::Context::default();
        let mut got = Vec::new();
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| got = shortcuts.pressed(ctx));
        got
    }

    #[test]
    fn the_table_is_complete_and_its_defaults_do_not_clash() {
        for (i, a) in Action::ALL.into_iter().enumerate() {
            assert_eq!(a as usize, i, "ALL must be in the order of the enum");
            assert_eq!(Action::from_id(a.id()), Some(a));
            let keys = parse_keys(a.entry().2).unwrap();
            assert!(!keys.is_empty());
            for k in keys {
                assert_eq!(Shortcuts::default().user_of(k, a), None, "{a:?}");
            }
        }
        let (shortcuts, problems) = Shortcuts::from_config(&BTreeMap::new());
        assert_eq!(shortcuts, Shortcuts::default());
        assert!(problems.is_empty());
        assert!(shortcuts
            .to_config(Action::ALL)
            .iter()
            .all(|(_, keys)| keys.is_none()));
    }

    #[test]
    fn the_keys_of_the_receiver_stay_as_they_were() {
        let none = Modifiers::NONE;
        for (k, action) in [
            (Key::F11, Action::Fullscreen),
            (Key::F, Action::Fullscreen),
            (Key::S, Action::Stats),
        ] {
            assert_eq!(press(&Shortcuts::default(), vec![key(k, none)]), [action]);
        }
    }

    #[test]
    fn no_shortcut_can_let_somebody_in() {
        for forbidden in [
            "allow",
            "accept",
            "remember",
            "remember_device",
            "code",
            "enter_code",
            "consent",
            "approve",
            "unlock",
            "admin_pin",
        ] {
            assert_eq!(Action::from_id(forbidden), None);
            let (shortcuts, problems) = Shortcuts::from_config(&table(&[(forbidden, "A")]));
            assert_eq!(shortcuts, Shortcuts::default());
            assert_eq!(problems.len(), 1);
        }
        for a in Action::ALL {
            let text = format!("{} {}", a.id(), a.label()).to_lowercase();
            for word in ["allow", "accept", "remember", "code", "approve", "pin"] {
                assert!(!text.split([' ', '_']).any(|w| w == word), "{a:?}");
            }
        }
    }

    #[test]
    fn keys_that_press_buttons_cannot_be_bound() {
        for bad in [
            "Enter",
            "Space",
            "Tab",
            "Escape",
            "Up",
            "Shift+Enter",
            "Ctrl+C",
            "Ctrl+Shift+V",
            "Shift+Delete",
            "Ctrl+Plus",
        ] {
            assert!(Chord::parse(bad).is_err(), "{bad}");
        }
        let mut s = Shortcuts::default();
        let space = Chord::pressed(Key::Space, Modifiers::NONE).unwrap();
        assert!(s.bind(Action::Mute, space, Host::App).is_err());
        assert_eq!(s, Shortcuts::default());
    }

    #[test]
    fn keys_are_read_and_written_the_same() {
        for text in [
            "F11",
            "Ctrl+Shift+S",
            "Alt+Comma",
            "Ctrl+Alt+Shift+F5",
            "Period",
        ] {
            assert_eq!(chord(text).to_string(), text);
        }
        assert_eq!(chord(" cmd + shift + s "), chord("Ctrl+Shift+S"));
        assert_eq!(chord("f11"), chord("F11"));
        for bad in ["", "Ctrl+", "Hyper+S", "Splat", "Ctrl"] {
            assert!(Chord::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse_keys("none"), Ok(vec![]));
        assert_eq!(write_keys(&[]), "none");
        // Every key egui knows survives, if it can be used at all.
        for k in Key::ALL {
            let c = Chord::pressed(*k, Modifiers::NONE).unwrap();
            if c.usable().is_ok() {
                assert_eq!(Chord::parse(&c.to_string()), Ok(c), "{k:?}");
            }
        }
    }

    #[test]
    fn changes_survive_the_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut shortcuts = Shortcuts::default();
        shortcuts
            .bind(Action::Fullscreen, chord("Alt+G"), Host::App)
            .unwrap();
        // Freed by the line above.
        shortcuts.bind(Action::Mute, chord("F"), Host::App).unwrap();
        openplay_common::save_ui_settings(
            &path,
            &openplay_common::UiSettings {
                reduce_motion: None,
                icon_colour: None,
                shortcuts: shortcuts.to_config(Action::ALL),
                ..Default::default()
            },
        )
        .unwrap();
        let config = openplay_common::AppConfig::load_from(&path).unwrap();
        let (read, problems) = Shortcuts::from_config(&config.shortcuts);
        assert_eq!(read, shortcuts);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn a_duplicate_is_refused_and_named() {
        let mut s = Shortcuts::default();
        let error = s.bind(Action::Mute, chord("S"), Host::App).unwrap_err();
        assert!(error.contains("Show stats"), "{error}");
        assert_eq!(s, Shortcuts::default());
        // The key of an action itself is no duplicate.
        s.bind(Action::Fullscreen, chord("F"), Host::App).unwrap();
        assert_eq!(s.text(Action::Fullscreen), "F");
        assert_eq!(
            chord("Ctrl+Alt+Comma").for_people(),
            if cfg!(target_os = "macos") {
                "Cmd+Option+,"
            } else {
                "Ctrl+Alt+,"
            }
        );
        s.reset(Action::Fullscreen, Host::App).unwrap();
        assert_eq!(s, Shortcuts::default());
    }

    #[test]
    fn a_clash_with_another_program_names_that_program() {
        let mut s = Shortcuts::default();
        let error = s
            .bind(Action::StopAllCasts, chord("S"), Host::Sender)
            .unwrap_err();
        assert!(
            error.contains("\"Show stats\" in OpenPlay Receiver"),
            "{error}"
        );
        let error = s
            .bind(Action::Mute, chord("Ctrl+Shift+E"), Host::Receiver)
            .unwrap_err();
        assert!(error.contains("in OpenPlay Sender"), "{error}");
        let error = s.bind(Action::Mute, chord("S"), Host::App).unwrap_err();
        assert!(!error.contains(" in OpenPlay"), "{error}");
    }

    #[test]
    fn button_labels_show_the_current_key() {
        let ctx = egui::Context::default();
        assert_eq!(with_key(&ctx, "Stats", Action::Stats), "Stats (S)");
        let mut s = Shortcuts::default();
        s.bind(Action::Stats, chord("F4"), Host::App).unwrap();
        set_current(&ctx, &s);
        assert_eq!(with_key(&ctx, "Stats", Action::Stats), "Stats (F4)");
        s.set(Action::Stats, vec![], Host::App).unwrap();
        set_current(&ctx, &s);
        assert_eq!(with_key(&ctx, "Stats", Action::Stats), "Stats");
    }

    #[test]
    fn a_reset_does_not_take_a_key_that_is_in_use() {
        let mut s = Shortcuts::default();
        s.bind(Action::Mute, chord("F9"), Host::App).unwrap();
        s.bind(Action::Stats, chord("M"), Host::App).unwrap();
        let before = s.clone();
        assert!(s
            .reset(Action::Mute, Host::App)
            .unwrap_err()
            .contains("Show stats"));
        assert_eq!(s, before);
    }

    #[test]
    fn bad_entries_in_the_file_fall_back_to_the_default() {
        let (s, problems) = Shortcuts::from_config(&table(&[
            ("mute", "Ctrl+Banana"),
            ("dance", "D"),
            ("stats", "Enter"),
            ("undo", "F7"),
        ]));
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(!s.is_changed(Action::Mute));
        assert!(!s.is_changed(Action::Stats));
        assert_eq!(s.text(Action::Undo), "F7");
    }

    #[test]
    fn duplicates_in_the_file_fall_back_and_a_swap_does_not() {
        // With the default key of another action, and with another entry.
        let (s, problems) = Shortcuts::from_config(&table(&[("mute", "S")]));
        assert_eq!((s, problems.len()), (Shortcuts::default(), 1));
        let (s, problems) = Shortcuts::from_config(&table(&[("mute", "F9"), ("undo", "F9")]));
        assert_eq!(problems.len(), 1);
        assert_eq!(s.text(Action::Mute), "F9");
        assert!(!s.is_changed(Action::Undo));
        let (s, problems) = Shortcuts::from_config(&table(&[("mute", "S"), ("stats", "M")]));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(s.text(Action::Mute), "S");
        assert_eq!(s.text(Action::Stats), "M");
    }

    #[test]
    fn a_shortcut_needs_exactly_its_keys_and_does_not_repeat() {
        let s = Shortcuts::default();
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let ctx = egui::Context::default();
        for expected in [vec![Action::Stats], vec![]] {
            // Held down: the second one is a repeat.
            let input = egui::RawInput {
                events: vec![key(Key::S, Modifiers::NONE)],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| assert_eq!(s.pressed(ctx), expected));
        }
        assert_eq!(press(&s, vec![key(Key::S, Modifiers::SHIFT)]), []);
        assert_eq!(press(&s, vec![key(Key::S, ctrl)]), []);
        assert_eq!(
            press(&s, vec![key(Key::S, ctrl | Modifiers::SHIFT)]),
            [Action::StartStopCast]
        );
        assert_eq!(press(&s, vec![key(Key::P, ctrl)]), [Action::SwitchPage]);
    }

    #[test]
    fn nothing_fires_while_a_text_field_has_the_keyboard() {
        let ctx = egui::Context::default();
        let s = Shortcuts::default();
        let mut text = String::new();
        let mut frame = |events: Vec<Event>, focus: bool| {
            let mut got = Vec::new();
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                got = s.pressed(ctx);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = ui.text_edit_singleline(&mut text);
                    if focus {
                        field.request_focus();
                    } else {
                        field.surrender_focus();
                    }
                });
            });
            got
        };
        let m = || vec![key(Key::M, Modifiers::NONE), release(Key::M)];
        frame(vec![], true);
        assert_eq!(frame(m(), true), []);
        frame(vec![], false);
        assert_eq!(frame(m(), false), [Action::Mute]);
    }

    #[test]
    fn a_locked_room_lets_through_only_what_acts_on_the_picture() {
        for a in [
            Action::Fullscreen,
            Action::Settings,
            Action::ShortcutList,
            Action::SwitchPage,
            Action::ToggleReceiving,
        ] {
            assert!(!a.allowed_when_locked(), "{a:?}");
        }
    }

    #[test]
    fn button_keys_are_blocked_and_others_are_not() {
        let ctx = egui::Context::default();
        let none = Modifiers::NONE;
        let input = egui::RawInput {
            events: vec![
                key(Key::Enter, none),
                key(Key::Space, none),
                key(Key::Escape, none),
            ],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            assert!(block_button_keys(ctx));
            ctx.input(|i| {
                assert!(!i.key_pressed(Key::Enter) && !i.key_pressed(Key::Space));
                assert!(i.key_pressed(Key::Escape));
            });
        });
    }

    /// Deny has the keyboard and one frame holds Tab and Enter: Tab moves the
    /// focus on during the frame, so Enter must not go with it.
    #[test]
    fn tab_and_enter_in_one_frame_press_nothing() {
        let ctx = egui::Context::default();
        let pressed = std::cell::RefCell::new(Vec::new());
        let frame = |events: Vec<Event>, focus_deny: bool| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                block_button_keys(ctx);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let deny = ui.button("Deny");
                    refusal(&deny);
                    if focus_deny {
                        deny.request_focus();
                    }
                    let next = ui.button("Next");
                    for (name, response) in [("Deny", deny), ("Next", next)] {
                        if response.clicked() {
                            pressed.borrow_mut().push(name);
                        }
                    }
                });
            });
        };
        frame(vec![], true);
        frame(vec![], false);
        let none = Modifiers::NONE;
        frame(vec![key(Key::Tab, none), key(Key::Enter, none)], false);
        frame(vec![key(Key::Space, none)], false);
        assert_eq!(*pressed.borrow(), Vec::<&str>::new());
        // Shift+Tab too.
        frame(vec![], true);
        frame(
            vec![key(Key::Tab, Modifiers::SHIFT), key(Key::Space, none)],
            false,
        );
        assert_eq!(*pressed.borrow(), Vec::<&str>::new());
    }
}
