//! What every OpenPlay window has around its own pages: the shortcuts, the
//! settings, help and about pages, the text size and the opening animation.
//!
//! A window calls [`Shell::actions`] at the start of a frame and [`Shell::show`]
//! at its end.

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui::{Align, Layout, RichText, Vec2};
use openplay_common::{save_ui_settings, AppConfig, UiSettings};
use tracing::{info, warn};

use crate::icon::{self, IconColour, LauncherIcon};
use crate::remembered::Remembered;
use crate::shortcuts::{record, set_current, Action, Host, Recorded, Shortcuts};
use crate::size::{zoom_for, TextSize};
use crate::splash::Splash;
use crate::{about, help, Mark, ACCENT, DANGER, MUTED, OUTLINE, SURFACE, TEXT, WARNING};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Closed,
    Settings,
    Shortcuts,
    Help,
    About,
}

/// Told to the user on the settings page after a change.
struct Note {
    text: String,
    bad: bool,
}

/// The config keys the settings page can change.
const MOTION_KEY: &str = "reduce_motion";
const ICON_KEY: &str = "icon_colour";
const SHORTCUTS_KEY: &str = "shortcuts";
/// The text size among what the window remembers by itself.
const TEXT_SIZE: &str = "text_size";

/// The shortcuts, the settings page and the opening animation of one window.
pub struct Shell {
    host: Host,
    /// The config file that changes are written to.
    config_path: PathBuf,
    /// The launcher's icon file, where the system has one.
    launcher_path: Option<PathBuf>,
    shortcuts: Shortcuts,
    icon: IconColour,
    reduce_motion: bool,
    /// What the user changed in this session: only that is written, so that
    /// nothing else in the file is undone, also by another OpenPlay running.
    changed: BTreeSet<Action>,
    changed_motion: bool,
    changed_icon: bool,
    /// Config keys set by the administrator's file, which the user cannot change.
    locked: Vec<String>,
    splash: Splash,
    /// The page last open and the text size, kept beside the config file.
    remembered: Remembered,
    text_size: TextSize,
    panel: Panel,
    /// The open page has been drawn at least once.
    drawn: bool,
    /// The action that gets the next keys pressed.
    recording: Option<Action>,
    /// Esc ended the recording in this frame, so it does not close the page too.
    esc_used: bool,
    /// "Reset all" was pressed and waits for a yes.
    confirm_reset: bool,
    notes: Vec<Note>,
    /// What was wrong in the config file.
    problems: Vec<String>,
    /// Whether this build has live captions, for the About page.
    captions: bool,
}

/// The icon colour in `config`, the default one if its name is not known.
fn icon_from(config: &AppConfig) -> Result<IconColour, String> {
    IconColour::from_id(&config.icon_colour)
        .ok_or_else(|| format!("There is no icon colour called {:?}", config.icon_colour))
}

/// The window icon of the user's choice, for the window's first options.
pub fn window_icon(config: &AppConfig) -> std::sync::Arc<egui::IconData> {
    icon::window_icon(icon_from(config).unwrap_or_default())
}

impl Shell {
    /// `config_path` is the user's file that `config` came from.
    pub fn new(ctx: &egui::Context, host: Host, config: &AppConfig, config_path: PathBuf) -> Self {
        let (shortcuts, mut problems) = Shortcuts::from_config(&config.shortcuts);
        let icon = icon_from(config).unwrap_or_else(|why| {
            problems.push(why);
            IconColour::default()
        });
        for problem in &problems {
            warn!("Config: {problem}; the default is used");
        }
        icon::set_current(ctx, icon);
        set_current(ctx, &shortcuts);
        set_motion(ctx, config.reduce_motion);
        // Its keys change the text size here, see `Self::size_keys`.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let remembered = Remembered::beside(&config_path);
        let text_size = remembered
            .get(TEXT_SIZE)
            .and_then(TextSize::from_id)
            .unwrap_or_default();
        Self {
            host,
            config_path,
            launcher_path: openplay_common::launcher_icon_path(),
            shortcuts,
            icon,
            reduce_motion: config.reduce_motion,
            changed: BTreeSet::new(),
            changed_motion: false,
            changed_icon: false,
            locked: Vec::new(),
            splash: Splash::new(!config.reduce_motion),
            remembered,
            text_size,
            panel: Panel::Closed,
            drawn: false,
            recording: None,
            esc_used: false,
            confirm_reset: false,
            notes: Vec::new(),
            problems,
            captions: false,
        }
    }

    /// The config keys an administrator's file set (see
    /// `AppConfig::with_system_overlay`). They are shown and cannot be changed.
    pub fn with_locked(mut self, keys: Vec<String>) -> Self {
        self.locked = keys;
        self
    }

    /// Says on the About page that this build has live captions. Only a build
    /// with the speech engine calls it.
    pub fn with_live_captions(mut self) -> Self {
        self.captions = true;
        self
    }

    fn is_locked(&self, key: &str) -> bool {
        self.locked.iter().any(|k| k == key)
    }

    pub fn icon(&self) -> IconColour {
        self.icon
    }

    pub fn open_settings(&mut self) {
        self.panel = Panel::Settings;
        self.drawn = false;
        self.notes.clear();
    }

    pub fn open_shortcuts(&mut self) {
        self.panel = Panel::Shortcuts;
        self.drawn = false;
        self.recording = None;
    }

    pub fn open_help(&mut self) {
        self.panel = Panel::Help;
        self.drawn = false;
        self.recording = None;
    }

    pub fn open_about(&mut self) {
        self.panel = Panel::About;
        self.drawn = false;
        self.recording = None;
    }

    /// Whether one of the shell's pages lies over the window.
    pub fn is_open(&self) -> bool {
        self.panel != Panel::Closed
    }

    /// The lines a window's "More" menu has for the pages of the shell.
    pub fn menu_items(&mut self, ui: &mut egui::Ui) {
        for (label, open) in [
            ("Settings", Self::open_settings as fn(&mut Self)),
            ("Keyboard shortcuts", Self::open_shortcuts),
            ("Help", Self::open_help),
            (ABOUT, Self::open_about),
        ] {
            if ui.button(label).clicked() {
                open(self);
                ui.close_menu();
            }
        }
    }

    /// The word remembered for `key` in an earlier run or in this one. It may be
    /// anything: the file is on the person's disk.
    pub fn remembered(&self, key: &str) -> Option<&str> {
        self.remembered.get(key)
    }

    /// Remembers a word for the next start. Losing it is no reason to disturb
    /// anybody, so a failure is only logged.
    pub fn remember(&mut self, key: &'static str, word: &'static str) {
        if self.remembered(key) == Some(word) {
            return;
        }
        if let Err(e) = self.remembered.set(key, word) {
            warn!("Could not remember {key}: {e}");
        }
    }

    pub fn text_size(&self) -> TextSize {
        self.text_size
    }

    /// Changes the text size, now and for the next start.
    pub fn set_text_size(&mut self, size: TextSize) {
        self.text_size = size;
        self.remember(TEXT_SIZE, size.id());
    }

    /// Ctrl and plus, minus or 0, as in a browser.
    fn size_keys(&mut self, ctx: &egui::Context) {
        use egui::gui_zoom::kb_shortcuts::{ZOOM_IN, ZOOM_IN_SECONDARY, ZOOM_OUT, ZOOM_RESET};
        let pressed = |keys: &[egui::KeyboardShortcut]| {
            ctx.input_mut(|i| keys.iter().any(|k| i.consume_shortcut(k)))
        };
        if pressed(&[ZOOM_RESET]) {
            self.set_text_size(TextSize::Normal);
        } else if pressed(&[ZOOM_IN, ZOOM_IN_SECONDARY]) {
            self.set_text_size(self.text_size.step(true));
        } else if pressed(&[ZOOM_OUT]) {
            self.set_text_size(self.text_size.step(false));
        }
    }

    /// Draws everything as large as the text size asks for and the window allows.
    fn apply_size(&self, ctx: &egui::Context) {
        let window = ctx.screen_rect().size() * ctx.zoom_factor();
        // The receiving program sizes its own pages for a far away reader.
        let grow = self.host != Host::Receiver;
        ctx.set_zoom_factor(zoom_for(window, self.text_size, grow));
    }

    fn close(&mut self) {
        self.panel = Panel::Closed;
        self.recording = None;
        self.confirm_reset = false;
    }

    /// The shortcuts pressed in this frame that the window must act on. `typing`
    /// is whether a code or a PIN is being entered, and `locked` whether this is
    /// a locked room screen.
    pub fn actions(&mut self, ctx: &egui::Context, typing: bool, locked: bool) -> Vec<Action> {
        self.esc_used = false;
        if locked {
            self.close();
        }
        // First: a key meant for a code box that just came up is no shortcut.
        if typing {
            self.recording = None;
            return Vec::new();
        }
        if let Some(action) = self.recording {
            self.record(ctx, action);
            return Vec::new();
        }
        if !locked {
            self.size_keys(ctx);
        }
        let mut actions = self.shortcuts.pressed(ctx);
        actions.retain(|a| a.works_in(self.host) && (!locked || a.allowed_when_locked()));
        actions.retain(|a| {
            let panel = match a {
                Action::Settings => Panel::Settings,
                Action::ShortcutList => Panel::Shortcuts,
                _ => return true,
            };
            let open = self.panel == panel;
            self.close();
            if !open {
                self.notes.clear();
                self.panel = panel;
                self.drawn = false;
            }
            false
        });
        actions
    }

    fn record(&mut self, ctx: &egui::Context, action: Action) {
        let result = match record(ctx) {
            Recorded::Nothing => return,
            Recorded::Cancel => {
                self.recording = None;
                self.esc_used = true;
                self.notes.clear();
                return;
            }
            Recorded::Clipboard => {
                Err("That key is used to copy and paste. Nothing was changed.".to_string())
            }
            Recorded::Keys(chord) => self.shortcuts.bind(action, chord, self.host),
        };
        self.recording = None;
        self.changed_shortcut(ctx, action, result);
    }

    fn changed_shortcut(
        &mut self,
        ctx: &egui::Context,
        action: Action,
        result: Result<(), String>,
    ) {
        self.notes.clear();
        match result {
            Ok(()) => {
                self.changed.insert(action);
                set_current(ctx, &self.shortcuts);
                let keys = self.shortcuts.text(action);
                self.save(format!("\"{}\" is now {keys}", action.label()));
            }
            Err(text) => self.note(text, true),
        }
    }

    fn reset_all(&mut self, ctx: &egui::Context) {
        self.notes.clear();
        let actions: Vec<Action> = Action::for_host(self.host).collect();
        let refused = self.shortcuts.reset_all(&actions, self.host);
        self.changed.extend(actions);
        set_current(ctx, &self.shortcuts);
        self.save("The shortcuts of this program are the default ones again".to_string());
        for why in refused {
            self.note(why, true);
        }
    }

    fn note(&mut self, text: String, bad: bool) {
        self.notes.push(Note { text, bad });
    }

    /// Writes what was changed to the config file, and says `done` if that worked.
    fn save(&mut self, done: String) {
        let settings = UiSettings {
            reduce_motion: self.changed_motion.then_some(self.reduce_motion),
            icon_colour: self.changed_icon.then_some(self.icon.id()),
            shortcuts: self.shortcuts.to_config(self.changed.iter().copied()),
            ..Default::default()
        };
        match save_ui_settings(&self.config_path, &settings) {
            Ok(()) => self.note(done, false),
            Err(e) => {
                warn!("Could not save the settings: {e}");
                self.note(
                    "Changed until OpenPlay is closed, but not saved. Check that the settings \
                     file is not read only, then change it again."
                        .to_string(),
                    true,
                );
            }
        }
    }

    fn set_icon(&mut self, ctx: &egui::Context, colour: IconColour) {
        if colour == self.icon {
            return;
        }
        self.notes.clear();
        self.icon = colour;
        self.changed_icon = true;
        icon::set_current(ctx, colour);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(icon::window_icon(colour))));
        self.save(format!("The icon is now {}", colour.label()));
        let Some(path) = &self.launcher_path else {
            return;
        };
        let why = match icon::set_launcher_icon(path, colour) {
            Ok(LauncherIcon::NotOurs) => {
                info!(path = %path.display(), "Launcher icon is not one of ours, left alone");
                "The launcher keeps its icon: you have your own file for it".to_string()
            }
            Ok(LauncherIcon::LinkedFolder) => {
                warn!(path = %path.display(), "A folder of the launcher icon is a link; not written");
                "The launcher keeps its icon: one of its folders is a link".to_string()
            }
            Ok(done) => {
                info!(?done, "Launcher icon");
                return;
            }
            Err(e) => {
                warn!(path = %path.display(), "Could not change the launcher icon: {e}");
                "The launcher keeps its old icon. Choose the colour again to try once more."
                    .to_string()
            }
        };
        self.note(why, true);
    }

    /// Draws the open page, if any, and the opening animation. `waiting` is
    /// whether somebody waits for an answer in this window: then neither is
    /// drawn, so that nothing lies over the question.
    pub fn show(&mut self, ctx: &egui::Context, waiting: bool) {
        self.show_with(ctx, waiting, |_| {});
    }

    /// [`Shell::show`], with settings of the window's own drawn by `more` on
    /// the settings page.
    pub fn show_with(
        &mut self,
        ctx: &egui::Context,
        waiting: bool,
        more: impl FnOnce(&mut egui::Ui),
    ) {
        self.apply_size(ctx);
        if waiting {
            self.recording = None;
            self.confirm_reset = false;
        } else {
            match self.panel {
                Panel::Closed => {}
                Panel::Settings => {
                    self.page(ctx, "Settings", |shell, ui| shell.settings(ui, more));
                }
                Panel::Shortcuts => self.page(ctx, "Keyboard shortcuts", Self::shortcut_list),
                Panel::Help => self.page(ctx, "Help", |_, ui| help_page(ui)),
                Panel::About => self.page(ctx, ABOUT, |shell, ui| {
                    about_page(ui, &shell.about_build());
                }),
            }
        }
        self.splash.show(ctx, self.icon, waiting);
    }

    /// What the About page says of this program and this computer.
    fn about_build(&self) -> about::Build {
        let shown = |path: &std::path::Path| crate::for_details(&path.display().to_string());
        about::Build {
            captions: self.captions,
            // The receive-only program has no line for Help under More.
            help: self.host != Host::Receiver,
            settings: shown(&self.config_path),
            data: shown(&openplay_common::data_dir()),
        }
    }

    fn page(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        contents: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        if !self.drawn {
            self.drawn = true;
            // Enter must not press a button that now lies under this page.
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        let mut open = true;
        let closed = crate::dialog(ctx, title, &mut open, "Close", |ui| {
            contents(self, ui);
            true
        });
        let esc_used = std::mem::take(&mut self.esc_used);
        if closed || (!open && !esc_used) {
            self.close();
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui, more: impl FnOnce(&mut egui::Ui)) {
        for problem in &self.problems {
            ui.label(
                RichText::new(format!(
                    "In the config file: {problem}. The default is used."
                ))
                .color(WARNING),
            );
        }
        let by_admin = |ui: &mut egui::Ui| {
            ui.label(
                RichText::new("Set by your administrator, so it cannot be changed here.")
                    .color(MUTED),
            );
        };

        ui.label(RichText::new("Text size").strong());
        ui.horizontal_wrapped(|ui| {
            for size in TextSize::ALL {
                if ui
                    .selectable_label(self.text_size == size, size.label())
                    .clicked()
                {
                    self.set_text_size(size);
                }
            }
        });
        ui.label(
            RichText::new("Text and buttons grow as far as the window has room for them.")
                .color(MUTED),
        );
        ui.separator();

        ui.label(RichText::new("App icon").strong());
        let icon_locked = self.is_locked(ICON_KEY);
        if icon_locked {
            by_admin(ui);
        }
        let picked = ui
            .add_enabled_ui(!icon_locked, |ui| icon_picker(ui, self.icon))
            .inner;
        if let Some(colour) = picked {
            self.set_icon(ui.ctx(), colour);
        }
        ui.separator();

        let motion_locked = self.is_locked(MOTION_KEY);
        let toggled = if motion_locked {
            ui.label("Less motion");
            false
        } else {
            ui.checkbox(&mut self.reduce_motion, "Less motion")
                .changed()
        };
        ui.label(RichText::new("No opening animation, and buttons change at once.").color(MUTED));
        if motion_locked {
            by_admin(ui);
        }
        if toggled {
            self.notes.clear();
            self.changed_motion = true;
            set_motion(ui.ctx(), self.reduce_motion);
            self.save("Saved".to_string());
        }
        ui.separator();
        more(ui);

        let keys_locked = self.is_locked(SHORTCUTS_KEY);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Keyboard shortcuts").strong());
            if keys_locked || self.confirm_reset {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Reset all").clicked() {
                    self.recording = None;
                    self.confirm_reset = true;
                }
            });
        });
        if self.confirm_reset {
            ui.label("Put every shortcut of this program back to its default key?");
            ui.horizontal(|ui| {
                if ui.button("Yes, reset all").clicked() {
                    self.confirm_reset = false;
                    self.reset_all(ui.ctx());
                }
                if ui.button("No, keep them").clicked() {
                    self.confirm_reset = false;
                }
            });
        }
        ui.label(
            RichText::new("They work while this window is in front. None of them can press Allow.")
                .color(MUTED),
        );
        if keys_locked {
            by_admin(ui);
        }
        for note in &self.notes {
            let colour = if note.bad { DANGER } else { TEXT };
            ui.label(RichText::new(&note.text).color(colour));
        }
        for action in Action::for_host(self.host) {
            self.shortcut_row(ui, action, !keys_locked);
        }
    }

    fn shortcut_row(&mut self, ui: &mut egui::Ui, action: Action, editable: bool) {
        let recording = self.recording == Some(action);
        // Room for the two buttons at finger size.
        const BUTTONS: f32 = 190.0;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - BUTTONS).max(80.0));
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(action.label());
                let keys = if recording {
                    RichText::new("Press the new keys (Esc: cancel)").color(WARNING)
                } else {
                    RichText::new(self.shortcuts.text(action)).color(MUTED)
                };
                ui.label(keys);
            });
            if !editable {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let changed = self.shortcuts.is_changed(action);
                if crate::small_button(ui, "Reset", changed).clicked() {
                    self.recording = None;
                    let result = self.shortcuts.reset(action, self.host);
                    self.changed_shortcut(ui.ctx(), action, result);
                }
                let text = if recording { "Cancel" } else { "Change" };
                if ui.button(text).clicked() {
                    self.recording = (!recording).then_some(action);
                    self.notes.clear();
                }
            });
        });
    }

    fn shortcut_list(&mut self, ui: &mut egui::Ui) {
        for action in Action::for_host(self.host) {
            ui.horizontal(|ui| {
                ui.label(action.label());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(self.shortcuts.text(action)).strong());
                });
            });
        }
        if ui.button("Change them").clicked() {
            self.open_settings();
        }
    }
}

fn help_page(ui: &mut egui::Ui) {
    let heading = |ui: &mut egui::Ui, text: &str| {
        ui.label(RichText::new(text).size(18.0).strong());
    };
    for (title, steps) in [
        ("Share this screen", help::SHARE),
        ("Show another screen here", help::RECEIVE),
    ] {
        heading(ui, title);
        for (n, step) in steps.iter().enumerate() {
            ui.label(format!("{}. {step}", n + 1));
        }
        ui.separator();
    }
    heading(ui, "If something goes wrong");
    for (problem, fix) in help::PROBLEMS {
        ui.label(RichText::new(problem).strong());
        ui.label(RichText::new(fix).color(MUTED));
    }
}

/// The title of the About page, and its line in a menu.
pub const ABOUT: &str = "About OpenPlay";

fn about_page(ui: &mut egui::Ui, build: &about::Build) {
    // The page is text only, so Tab has nothing on it to move to: these keys
    // move it instead.
    let page = ui.clip_rect().height() * 0.8;
    let moved = ui.input(|i| {
        [
            (egui::Key::ArrowDown, -40.0),
            (egui::Key::ArrowUp, 40.0),
            (egui::Key::PageDown, -page),
            (egui::Key::PageUp, page),
            (egui::Key::End, f32::NEG_INFINITY),
            (egui::Key::Home, f32::INFINITY),
        ]
        .into_iter()
        .filter(|(key, _)| i.key_pressed(*key))
        .map(|(_, by)| by)
        .sum::<f32>()
    });
    if moved != 0.0 && !moved.is_nan() {
        ui.scroll_with_delta(Vec2::new(0.0, moved));
    }
    let mut first = true;
    for block in about::page(build, std::env::consts::OS) {
        match block {
            about::Block::Heading(title) => {
                if !std::mem::take(&mut first) {
                    ui.separator();
                }
                ui.label(RichText::new(title).size(18.0).strong());
            }
            about::Block::Text(words) => {
                first = false;
                ui.label(words);
            }
            about::Block::Step(n, step) => {
                ui.label(format!("{n}. {step}"));
            }
            about::Block::Row { name, what, note } => {
                ui.add_space(4.0);
                ui.label(RichText::new(name).strong());
                ui.label(what);
                ui.label(RichText::new(note).color(MUTED));
            }
        }
    }
}

/// egui's own small movements: a checkbox filling, a page sliding open. For the
/// dark and the light style both, so a theme chosen later keeps it.
fn set_motion(ctx: &egui::Context, reduce: bool) {
    let normal = egui::Style::default().animation_time;
    ctx.all_styles_mut(|s| s.animation_time = if reduce { 0.0 } else { normal });
}

/// All colours as pictures with their names. Returns the one clicked.
fn icon_picker(ui: &mut egui::Ui, chosen: IconColour) -> Option<IconColour> {
    const CELL: Vec2 = Vec2::new(100.0, 112.0);
    const PICTURE: f32 = 56.0;
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        for colour in IconColour::ALL {
            let (rect, response) = ui.allocate_exact_size(CELL, egui::Sense::click());
            let selected = colour == chosen;
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::RadioButton,
                    true,
                    selected,
                    colour.label(),
                )
            });
            let edge = if selected {
                egui::Stroke::new(3.0_f32, TEXT)
            } else if response.hovered() {
                egui::Stroke::new(1.0_f32, OUTLINE)
            } else {
                egui::Stroke::NONE
            };
            ui.painter().rect(rect.shrink(4.0), 10.0, SURFACE, edge);
            // Its own ring, outside the cell's edge, so it shows on the chosen
            // one too.
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect.shrink(0.5),
                    12.0,
                    egui::Stroke::new(2.0_f32, ACCENT),
                );
            }
            let picture = egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.top() + 12.0 + PICTURE / 2.0),
                Vec2::splat(PICTURE),
            );
            icon::paint(ui.painter(), picture, colour, 0.0, 1.0);
            let name = ui.painter().layout(
                colour.label().to_owned(),
                egui::FontId::proportional(12.0),
                TEXT,
                CELL.x - 14.0,
            );
            let at = egui::pos2(
                rect.center().x - name.size().x / 2.0,
                picture.bottom() + 6.0,
            );
            ui.painter().galley(at, name, TEXT);
            if selected {
                let tick = egui::Rect::from_center_size(
                    rect.right_top() + Vec2::new(-16.0, 16.0),
                    Vec2::splat(12.0),
                );
                ui.painter().circle_filled(tick.center(), 10.0, ACCENT);
                crate::paint_mark(ui.painter(), tick, Mark::Check, crate::text_on(ACCENT));
            }
            if response.clicked() {
                clicked = Some(colour);
            }
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers};

    use super::*;

    struct Window {
        ctx: egui::Context,
        shell: Shell,
        time: f64,
        _dir: tempfile::TempDir,
    }

    impl Window {
        fn new(host: Host) -> Self {
            Self::with(host, AppConfig::default())
        }

        fn with(host: Host, config: AppConfig) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            crate::apply_theme(&ctx);
            let mut shell = Shell::new(&ctx, host, &config, dir.path().join("config.toml"));
            // Never the real one of the person who runs the tests.
            shell.launcher_path = Some(dir.path().join("launcher.svg"));
            shell.splash = Splash::new(false);
            Self {
                ctx,
                shell,
                time: 0.0,
                _dir: dir,
            }
        }

        /// One frame; returns the actions and the text drawn, with its place.
        fn frame(
            &mut self,
            events: Vec<Event>,
            [typing, locked, waiting]: [bool; 3],
        ) -> (Vec<Action>, Vec<(String, egui::Rect)>) {
            fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        out.push((t.galley.text().to_string(), t.visual_bounding_rect()));
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                    _ => {}
                }
            }
            self.time += 0.1;
            // Every key goes up again, or the next press would be a repeat.
            let mut events = events;
            for i in 0..events.len() {
                if let Event::Key { key, .. } = events[i] {
                    events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(900.0, 1600.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let shell = &mut self.shell;
            let out = self.ctx.run(input, |ctx| {
                actions = shell.actions(ctx, typing, locked);
                shell.show(ctx, waiting);
            });
            let mut texts = Vec::new();
            for s in &out.shapes {
                collect(&s.shape, &mut texts);
            }
            (actions, texts)
        }

        fn press(&mut self, key: Key, modifiers: Modifiers) -> Vec<Action> {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event], [false; 3]).0
        }

        fn texts(&mut self) -> Vec<(String, egui::Rect)> {
            // A window is measured in its first frame.
            self.frame(vec![], [false; 3]);
            self.frame(vec![], [false; 3]);
            self.frame(vec![], [false; 3]).1
        }

        fn click(&mut self, at: egui::Pos2) {
            for pressed in [true, false] {
                let button = Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                self.frame(vec![Event::PointerMoved(at), button], [false; 3]);
            }
        }

        /// Clicks `button` in the row of `row`.
        fn click_in_row(&mut self, row: &str, button: &str) {
            let texts = self.texts();
            let y = texts.iter().find(|(t, _)| t == row).unwrap().1.center().y;
            let at = texts
                .iter()
                .filter(|(t, _)| t == button)
                .map(|(_, r)| r.center())
                .min_by(|a, b| (a.y - y).abs().total_cmp(&(b.y - y).abs()))
                .unwrap();
            self.click(at);
        }

        fn saved(&self) -> AppConfig {
            AppConfig::load_validated_from(&self.shell.config_path).unwrap()
        }
    }

    const CTRL: Modifiers = Modifiers {
        alt: false,
        ctrl: true,
        shift: false,
        mac_cmd: false,
        command: true,
    };

    #[test]
    fn a_new_key_is_recorded_saved_and_used() {
        let mut w = Window::new(Host::App);
        assert_eq!(w.press(Key::Comma, CTRL), [], "the shell does this itself");
        assert_eq!(w.shell.panel, Panel::Settings);
        w.click_in_row("Mute what is received", "Change");
        assert_eq!(w.shell.recording, Some(Action::Mute));
        // Recording takes the key; it does not also show the stats.
        assert_eq!(w.press(Key::S, Modifiers::NONE), []);
        assert!(w.shell.notes[0].bad, "S is taken");
        assert_eq!(w.press(Key::M, Modifiers::NONE), [Action::Mute]);

        w.click_in_row("Mute what is received", "Change");
        assert_eq!(w.press(Key::F9, Modifiers::NONE), []);
        assert_eq!(w.press(Key::F9, Modifiers::NONE), [Action::Mute]);
        assert_eq!(w.press(Key::M, Modifiers::NONE), []);
        assert_eq!(w.saved().shortcuts["mute"], "F9");

        w.click_in_row("Mute what is received", "Reset");
        assert_eq!(w.press(Key::M, Modifiers::NONE), [Action::Mute]);
        assert!(w.saved().shortcuts.is_empty());
    }

    #[test]
    fn reset_all_brings_every_default_back() {
        let mut config = AppConfig::default();
        config.shortcuts.insert("mute".into(), "F9".into());
        config.shortcuts.insert("undo".into(), "F8".into());
        let mut w = Window::with(Host::Receiver, config);
        assert!(w.shell.shortcuts.is_changed(Action::Undo));
        w.shell.open_settings();
        w.click_in_row("Keyboard shortcuts", "Reset all");
        // Nothing yet: it asks first.
        assert!(w.shell.shortcuts.is_changed(Action::Undo));
        w.click_in_row("Keyboard shortcuts", "No, keep them");
        assert!(w.shell.shortcuts.is_changed(Action::Undo));
        w.click_in_row("Keyboard shortcuts", "Reset all");
        let texts = w.texts();
        let yes = texts.iter().find(|(t, _)| t == "Yes, reset all").unwrap().1;
        w.click(yes.center());
        assert_eq!(w.shell.shortcuts, Shortcuts::default());
        assert!(w.saved().shortcuts.is_empty());
    }

    #[test]
    fn esc_cancels_recording_and_still_reaches_the_window() {
        let mut w = Window::new(Host::Receiver);
        w.shell.open_settings();
        w.shell.recording = Some(Action::Stats);
        let esc = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut seen = false;
        let shell = &mut w.shell;
        let input = egui::RawInput {
            events: vec![esc],
            ..Default::default()
        };
        let _ = w.ctx.run(input, |ctx| {
            assert_eq!(shell.actions(ctx, false, false), []);
            seen = ctx.input(|i| i.key_pressed(Key::Escape));
        });
        assert!(seen);
        assert_eq!(w.shell.recording, None);
        assert_eq!(w.shell.shortcuts, Shortcuts::default());
    }

    /// One press leaves one thing: the recording first, the settings page next.
    #[test]
    fn esc_closes_the_page_but_not_while_a_key_is_recorded() {
        let mut w = Window::new(Host::App);
        w.shell.open_settings();
        w.texts();
        w.shell.recording = Some(Action::Mute);
        w.press(Key::Escape, Modifiers::NONE);
        assert!(w.shell.is_open() && w.shell.recording.is_none());
        w.press(Key::Escape, Modifiers::NONE);
        assert!(!w.shell.is_open());
    }

    #[test]
    fn copy_paste_keys_are_refused_with_a_reason() {
        let mut w = Window::new(Host::App);
        w.shell.open_settings();
        w.shell.recording = Some(Action::Mute);
        w.frame(vec![Event::Copy], [false; 3]);
        assert!(w.shell.notes[0].text.contains("copy"));
        assert_eq!(w.shell.shortcuts, Shortcuts::default());
    }

    #[test]
    fn nothing_fires_while_a_code_is_entered() {
        let mut w = Window::new(Host::App);
        let m = Event::Key {
            key: Key::M,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(w.frame(vec![m.clone()], [true, false, false]).0, []);
        assert_eq!(w.frame(vec![m], [false; 3]).0, [Action::Mute]);
    }

    #[test]
    fn a_locked_room_closes_the_settings_and_keeps_them_closed() {
        let mut w = Window::new(Host::Receiver);
        // Even with the keys moved, nothing that leaves the screen gets through.
        w.shell
            .shortcuts
            .bind(Action::Fullscreen, chord(Key::G), Host::Receiver)
            .unwrap();
        w.shell.open_settings();
        w.shell.recording = Some(Action::Mute);
        let event = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let events = vec![
            event(Key::Comma, CTRL),
            event(Key::F1, Modifiers::NONE),
            event(Key::G, Modifiers::NONE),
            event(Key::S, Modifiers::NONE),
        ];
        let (actions, texts) = w.frame(events, [false, true, false]);
        assert_eq!(actions, [Action::Stats]);
        assert_eq!(w.shell.panel, Panel::Closed);
        assert_eq!(w.shell.recording, None);
        assert!(texts.is_empty(), "{texts:?}");
    }

    fn chord(key: Key) -> crate::shortcuts::Chord {
        let ctx = egui::Context::default();
        let mut got = Recorded::Nothing;
        let input = egui::RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| got = record(ctx));
        match got {
            Recorded::Keys(chord) => chord,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_windows_own_settings_are_on_the_page_and_step_aside_too() {
        let mut w = Window::new(Host::App);
        let mut drawn = |open: bool, waiting: bool| {
            if open {
                w.shell.open_settings();
            } else {
                w.shell.close();
            }
            let mut drawn = false;
            let shell = &mut w.shell;
            let _ = w.ctx.run(egui::RawInput::default(), |ctx| {
                shell.show_with(ctx, waiting, |_| drawn = true);
            });
            drawn
        };
        assert!(drawn(true, false));
        assert!(!drawn(true, true) && !drawn(false, false));
    }

    #[test]
    fn the_settings_page_steps_aside_for_a_question() {
        let mut w = Window::new(Host::Receiver);
        w.shell.open_settings();
        assert!(!w.texts().is_empty());
        w.shell.recording = Some(Action::Mute);
        let (_, texts) = w.frame(vec![], [false, false, true]);
        assert!(texts.is_empty(), "{texts:?}");
        assert_eq!(w.shell.recording, None);
        assert!(!w.texts().is_empty(), "it comes back after the answer");
    }

    #[test]
    fn each_window_lists_its_own_actions_with_their_keys() {
        for (host, has, has_not) in [
            (Host::App, "Go to the next page", "-"),
            (Host::Sender, "Stop all sharing", "Fullscreen"),
            (Host::Receiver, "Fullscreen", "Stop all sharing"),
        ] {
            for page in [Panel::Settings, Panel::Shortcuts] {
                let mut w = Window::new(host);
                w.shell.panel = page;
                let texts: Vec<String> = w.texts().into_iter().map(|(t, _)| t).collect();
                assert!(
                    texts.iter().any(|t| t == has),
                    "{host:?} {page:?}: {texts:?}"
                );
                assert!(!texts.iter().any(|t| t == has_not), "{host:?} {page:?}");
                for a in Action::for_host(host) {
                    assert!(texts.contains(&w.shell.shortcuts.text(a)), "{a:?}");
                }
            }
        }
    }

    #[test]
    fn the_picker_shows_every_name_and_saves_the_choice() {
        let mut w = Window::new(Host::App);
        w.shell.open_settings();
        let texts = w.texts();
        let place = |c: IconColour| texts.iter().find(|(t, _)| t == c.label()).unwrap().1;
        for c in IconColour::ALL {
            place(c);
        }
        // On the picture, above the name.
        w.click(place(IconColour::Violet).center() - Vec2::new(0.0, 40.0));
        assert_eq!(w.shell.icon(), IconColour::Violet);
        assert_eq!(w.saved().icon_colour, "violet");
        let launcher = w.shell.launcher_path.clone().unwrap();
        assert_eq!(
            std::fs::read_to_string(&launcher).unwrap(),
            IconColour::Violet.svg()
        );
        w.click(place(IconColour::Indigo).center());
        assert_eq!(w.saved().icon_colour, "indigo");
        assert!(!launcher.exists());
    }

    #[test]
    fn the_chosen_icon_has_an_outline_and_a_tick() {
        let shapes = |chosen| {
            let ctx = egui::Context::default();
            crate::apply_theme(&ctx);
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    icon_picker(ui, chosen);
                });
            });
            let outlines = out
                .shapes
                .iter()
                .filter(
                    |s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.width == 3.0 && r.stroke.color == TEXT),
                )
                .count();
            let ticks = out
                .shapes
                .iter()
                .filter(
                    |s| matches!(&s.shape, egui::Shape::Path(p) if p.points.len() == 3 && !p.closed),
                )
                .count();
            (outlines, ticks)
        };
        for c in IconColour::ALL {
            assert_eq!(shapes(c), (1, 1), "{c:?}");
        }
    }

    #[test]
    fn a_bad_icon_colour_is_the_default_and_is_told() {
        let config = AppConfig {
            icon_colour: "mauve".to_string(),
            ..AppConfig::default()
        };
        let w = Window::with(Host::App, config.clone());
        assert_eq!(w.shell.icon(), IconColour::Indigo);
        assert!(w.shell.problems[0].contains("mauve"));
        assert_eq!(window_icon(&config), window_icon(&AppConfig::default()));
        assert!(Window::new(Host::App).shell.problems.is_empty());
    }

    #[test]
    fn less_motion_stops_the_opening_animation() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        for reduce_motion in [true, false] {
            let config = AppConfig {
                reduce_motion,
                ..AppConfig::default()
            };
            let mut shell = Shell::new(&ctx, Host::App, &config, dir.path().join("c.toml"));
            let mut frame = || {
                ctx.run(egui::RawInput::default(), |ctx| shell.show(ctx, false))
                    .shapes
                    .len()
            };
            frame();
            assert_eq!(frame() == 0, reduce_motion);
            assert_eq!(ctx.style().animation_time == 0.0, reduce_motion);
        }
    }

    #[test]
    fn a_file_that_cannot_be_saved_is_told_and_the_change_still_works() {
        let mut w = Window::new(Host::App);
        std::fs::write(&w.shell.config_path, "broken = = =").unwrap();
        w.shell.recording = Some(Action::Mute);
        w.press(Key::F9, Modifiers::NONE);
        let note = &w.shell.notes[0];
        assert!(note.bad && note.text.contains("not saved"), "{}", note.text);
        assert_eq!(w.press(Key::F9, Modifiers::NONE), [Action::Mute]);
    }

    fn write(w: &Window, text: &str) {
        std::fs::write(&w.shell.config_path, text).unwrap();
    }

    #[test]
    fn reset_all_touches_only_this_programs_keys() {
        let mut config = AppConfig::default();
        config.shortcuts.insert("mute".into(), "F9".into());
        config.shortcuts.insert("toggle_sound".into(), "F8".into());
        let mut w = Window::with(Host::Sender, config);
        write(&w, "[shortcuts]\nmute = \"F9\"\ntoggle_sound = \"F8\"\n");
        w.shell.reset_all(&w.ctx.clone());
        assert!(!w.shell.shortcuts.is_changed(Action::ToggleSound));
        assert_eq!(w.shell.shortcuts.text(Action::Mute), "F9");
        let saved = w.saved();
        assert_eq!(saved.shortcuts.get("mute").map(String::as_str), Some("F9"));
        assert!(!saved.shortcuts.contains_key("toggle_sound"));
    }

    #[test]
    fn a_save_writes_only_what_was_changed_here() {
        // In the file: an entry that does not parse, one that clashes, and a
        // look another OpenPlay chose while this one was running.
        let mut w = Window::new(Host::App);
        write(
            &w,
            "icon_colour = \"coral\"\nreduce_motion = true\n[shortcuts]\n\
             stats = \"Hyper+S\"\nundo = \"M\"\n",
        );
        w.shell.recording = Some(Action::Drawing);
        w.press(Key::F2, Modifiers::NONE);
        let saved = w.saved();
        assert_eq!(saved.shortcuts["drawing"], "F2");
        assert_eq!(saved.shortcuts["stats"], "Hyper+S");
        assert_eq!(saved.shortcuts["undo"], "M");
        assert_eq!(saved.icon_colour, "coral");
        assert!(saved.reduce_motion);
    }

    #[test]
    fn two_programs_do_not_undo_each_other() {
        let mut a = Window::new(Host::Receiver);
        let mut b = Window::new(Host::Sender);
        b.shell.config_path = a.shell.config_path.clone();
        a.shell.recording = Some(Action::Mute);
        a.press(Key::F9, Modifiers::NONE);
        b.shell.recording = Some(Action::ToggleSound);
        b.press(Key::F8, Modifiers::NONE);
        let saved = a.saved();
        assert_eq!(saved.shortcuts["mute"], "F9");
        assert_eq!(saved.shortcuts["toggle_sound"], "F8");
    }

    #[test]
    fn keys_set_by_the_administrator_cannot_be_changed() {
        let mut w = Window::new(Host::Receiver);
        w.shell = std::mem::replace(
            &mut w.shell,
            Shell::new(
                &egui::Context::default(),
                Host::Receiver,
                &AppConfig::default(),
                "x".into(),
            ),
        )
        .with_locked(vec!["shortcuts".into(), "reduce_motion".into()]);
        w.shell.open_settings();
        let texts: Vec<String> = w.texts().into_iter().map(|(t, _)| t).collect();
        for gone in ["Change", "Reset", "Reset all"] {
            assert!(!texts.iter().any(|t| t == gone), "{gone} in {texts:?}");
        }
        assert!(texts.iter().any(|t| t.contains("administrator")));
        // The keys are still listed.
        assert!(texts.contains(&w.shell.shortcuts.text(Action::Stats)));
        let before = w.shell.reduce_motion;
        let texts = w.texts();
        let at = texts
            .iter()
            .find(|(t, _)| t == "Less motion")
            .unwrap()
            .1
            .center();
        w.click(at);
        assert_eq!(w.shell.reduce_motion, before);
    }

    #[test]
    fn a_code_box_that_comes_up_cancels_recording() {
        let mut w = Window::new(Host::App);
        w.shell.recording = Some(Action::Mute);
        let five = Event::Key {
            key: Key::Num5,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(w.frame(vec![five], [true, false, false]).0, []);
        assert_eq!(w.shell.recording, None);
        assert_eq!(w.shell.shortcuts, Shortcuts::default());
    }

    #[test]
    fn a_save_failure_and_a_launcher_problem_are_both_shown() {
        let mut w = Window::new(Host::App);
        write(&w, "broken = = =");
        let launcher = w.shell.launcher_path.clone().unwrap();
        std::fs::write(&launcher, "theirs").unwrap();
        w.shell.set_icon(&w.ctx.clone(), IconColour::Teal);
        let texts: Vec<&str> = w.shell.notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts[0].contains("not saved") && texts[1].contains("launcher"));
    }

    #[test]
    fn less_motion_survives_the_theme() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let config = AppConfig {
            reduce_motion: true,
            ..AppConfig::default()
        };
        let _shell = Shell::new(&ctx, Host::App, &config, dir.path().join("c.toml"));
        crate::apply_theme(&ctx);
        assert_eq!(ctx.style().animation_time, 0.0);
        ctx.set_theme(egui::Theme::Light);
        assert_eq!(ctx.style().animation_time, 0.0);
    }

    #[test]
    fn the_text_size_is_chosen_applied_and_there_after_a_restart() {
        let mut w = Window::new(Host::App);
        assert_eq!(w.shell.text_size(), TextSize::Normal);
        w.shell.open_settings();
        let at = |w: &mut Window, label: &str| {
            let texts = w.texts();
            texts.iter().find(|(t, _)| t == label).unwrap().1.center()
        };
        let extra = at(&mut w, "Extra large");
        w.click(extra);
        assert_eq!(w.shell.text_size(), TextSize::ExtraLarge);
        w.texts();
        assert_eq!(w.ctx.zoom_factor(), 1.5);
        let config = AppConfig::default();
        let path = w.shell.config_path.clone();
        assert!(!path.exists(), "the person's own file is not touched");
        let ctx = egui::Context::default();
        let again = Shell::new(&ctx, Host::Receiver, &config, path.clone());
        assert_eq!(again.text_size(), TextSize::ExtraLarge);

        // The keys of a browser do the same.
        w.shell.close();
        w.press(Key::Num0, CTRL);
        assert_eq!(w.shell.text_size(), TextSize::Normal);
        w.press(Key::Plus, CTRL);
        assert_eq!(w.shell.text_size(), TextSize::Large);
        w.press(Key::Minus, CTRL);
        assert_eq!(w.shell.text_size(), TextSize::Normal);

        std::fs::write(path.with_extension("window.toml"), "text_size = \"huge\"").unwrap();
        let odd = Shell::new(&ctx, Host::App, &config, path);
        assert_eq!(odd.text_size(), TextSize::Normal);
    }

    /// A page over the window must not leave the keyboard on what is under it.
    #[test]
    fn opening_a_page_takes_the_keyboard_away_from_what_is_under_it() {
        for open in [
            Shell::open_settings,
            Shell::open_shortcuts,
            Shell::open_help,
            Shell::open_about,
        ] {
            let mut w = Window::new(Host::App);
            let under = egui::Id::new("under");
            w.ctx.memory_mut(|m| m.request_focus(under));
            open(&mut w.shell);
            w.texts();
            assert_eq!(w.ctx.memory(|m| m.focused()), None);
        }
    }

    #[test]
    fn help_has_steps_for_both_sides_and_four_problems() {
        let mut w = Window::new(Host::App);
        w.shell.open_help();
        let texts: Vec<String> = w.texts().into_iter().map(|(t, _)| t).collect();
        for wanted in ["Share this screen", "Show another screen here"] {
            assert!(texts.iter().any(|t| t == wanted), "{texts:?}");
        }
        for (problem, fix) in help::PROBLEMS {
            assert!(texts.iter().any(|t| t == problem));
            assert!(texts.iter().any(|t| t == fix));
        }
    }

    /// Every word of the page is drawn, and no line is wider than the page of
    /// the smallest window. Larger text is a zoom that never leaves a window
    /// fewer points than that (`LEAST_PAGE`), so this holds for every text size.
    #[test]
    fn about_draws_its_whole_text_inside_the_smallest_page() {
        // What `dialog` gives its contents in a window of the least width.
        let width = crate::LEAST_PAGE.x - 60.0;
        let mut w = Window::new(Host::App);
        w.shell.captions = true;
        let build = w.shell.about_build();
        assert!(build.help && !build.settings.is_empty() && !build.data.is_empty());
        assert!(!Window::new(Host::Receiver).shell.about_build().help);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(width, 20_000.0),
            )),
            ..Default::default()
        };
        let out = w.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| about_page(ui, &build));
        });
        let mut drawn = Vec::new();
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                drawn.push((t.galley.text().to_string(), t.visual_bounding_rect()));
            }
        }
        for block in about::page(&build, std::env::consts::OS) {
            let wanted = match block {
                about::Block::Heading(title) => vec![title.to_string()],
                about::Block::Text(words) => vec![words],
                about::Block::Step(n, step) => vec![format!("{n}. {step}")],
                about::Block::Row { name, what, note } => vec![name, what.to_string(), note],
            };
            for text in wanted {
                assert!(
                    drawn.iter().any(|(t, _)| *t == text),
                    "{text:?} is not drawn"
                );
            }
        }
        for (text, rect) in &drawn {
            assert!(
                // A letter may lean a point over the edge of its own box.
                rect.left() >= -1.5 && rect.right() <= width + 1.5,
                "{text:?} at {rect:?} leaves the page of {width} points"
            );
        }
    }

    #[test]
    fn the_about_page_opens_with_its_title_and_first_part() {
        let mut w = Window::new(Host::Receiver);
        w.shell.open_about();
        let texts: Vec<String> = w.texts().into_iter().map(|(t, _)| t).collect();
        for wanted in [ABOUT, "What OpenPlay is", "How it works", "Close"] {
            assert!(texts.iter().any(|t| t == wanted), "{wanted}: {texts:?}");
        }
        assert!(texts.contains(&about::version_line()));
    }

    /// The page has nothing for Tab to stop at, so the keys must move it.
    #[test]
    fn the_keyboard_moves_the_about_page_to_its_end_and_back() {
        let mut w = Window::new(Host::App);
        w.shell.open_about();
        let shown = |w: &mut Window, text: &str| w.texts().iter().any(|(t, _)| t == text);
        assert!(shown(&mut w, "What OpenPlay is") && !shown(&mut w, "Report a problem"));
        for _ in 0..40 {
            w.press(Key::PageDown, Modifiers::NONE);
        }
        assert!(shown(&mut w, "Report a problem") && !shown(&mut w, "What OpenPlay is"));
        w.press(Key::Home, Modifiers::NONE);
        assert!(shown(&mut w, "What OpenPlay is"));
        w.press(Key::End, Modifiers::NONE);
        assert!(shown(&mut w, "Report a problem"));
        for _ in 0..200 {
            w.press(Key::ArrowUp, Modifiers::NONE);
        }
        assert!(shown(&mut w, "What OpenPlay is"));
    }

    #[test]
    fn the_menu_has_a_line_for_each_page() {
        let mut w = Window::new(Host::Sender);
        let shell = &mut w.shell;
        let out = w.ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| shell.menu_items(ui));
        });
        let mut labels = Vec::new();
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                labels.push(t.galley.text().to_string());
            }
        }
        assert_eq!(labels, ["Settings", "Keyboard shortcuts", "Help", ABOUT]);
    }

    #[test]
    fn the_close_button_closes_each_page() {
        for open in [
            Shell::open_settings,
            Shell::open_shortcuts,
            Shell::open_help,
            Shell::open_about,
        ] {
            let mut w = Window::new(Host::App);
            open(&mut w.shell);
            let texts = w.texts();
            let (_, rect) = texts.iter().find(|(t, _)| t == "Close").unwrap();
            assert!(rect.width() > 0.0);
            w.click(rect.center());
            assert_eq!(w.shell.panel, Panel::Closed);
        }
    }

    #[test]
    fn the_chosen_icon_shows_a_focus_ring_of_its_own() {
        let ctx = egui::Context::default();
        crate::apply_theme(&ctx);
        let rings = || {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    icon_picker(ui, IconColour::Indigo);
                });
            });
            out.shapes
                .iter()
                .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == ACCENT && r.stroke.width == 2.0))
                .count()
        };
        assert_eq!(rings(), 0);
        // Focus the first cell, the chosen one, as Tab would.
        let tab = Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![tab],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                icon_picker(ui, IconColour::Indigo);
            });
        });
        assert_eq!(rings(), 1);
    }
}
