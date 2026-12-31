//! What shortcuts, and the PC app's tray, do on the receiver's window.
//!
//! None of it says yes to a question. While one that lets somebody in is on
//! screen, Enter and Space press only a refusal that has the keyboard, and Esc
//! says no; Allow, Accept and "Remember this device" take a tap or a click. A
//! screen reader's own "press" (egui's AccessKit default action) can still
//! reach them: that is the person at this computer using an assistive tool, and
//! is intended.

use openplay_signaling::ConnectionId;
use openplay_ui::{Action, Shell};

use super::question::Question;
use super::{toggle_fullscreen, ReceiverWindow};
use crate::net::{NetHandle, Tile};

impl ReceiverWindow {
    /// Gives this window its own shortcuts, settings page and opening animation.
    /// For the receive-only program: the PC app has one of its own around both
    /// of its halves, and passes the actions on with [`ReceiverWindow::act`].
    pub fn with_shell(mut self, shell: Shell) -> Self {
        self.shell = Some(shell);
        self
    }

    /// Does what a shortcut asks for. Actions of other windows do nothing.
    pub fn act(&mut self, ctx: &egui::Context, action: Action) {
        let tiles = self.net.as_ref().map(NetHandle::tiles).unwrap_or_default();
        self.act_on(ctx, action, &tiles);
    }

    pub(super) fn act_on(&mut self, ctx: &egui::Context, action: Action, tiles: &[Tile]) {
        match action {
            Action::Fullscreen => toggle_fullscreen(ctx),
            Action::Stats => self.show_stats = !self.show_stats,
            Action::Mute => set_muted(tiles, !all_muted(tiles).unwrap_or(false)),
            // There is nothing to draw on without a sender.
            Action::Drawing if !tiles.is_empty() => {
                self.board.set_drawing(!self.board.drawing);
            }
            Action::Undo => self.board.undo(),
            Action::Clear => self.board.clear(),
            Action::NextSpotlight => self.move_spotlight(tiles, 1),
            Action::PreviousSpotlight => self.move_spotlight(tiles, tiles.len()),
            _ => {}
        }
    }

    /// Moves the large tile `by` places along the senders. The even grid is one
    /// place too, after the last sender.
    fn move_spotlight(&mut self, tiles: &[Tile], by: usize) {
        if tiles.len() < 2 || self.second_screen.is_some() {
            return;
        }
        let grid = tiles.len();
        let now = tiles
            .iter()
            .position(|t| Some(t.id) == self.board.spotlight)
            .unwrap_or(grid);
        let next = (now + by) % (grid + 1);
        self.focused = None;
        self.board.spotlight = tiles.get(next).map(|t| t.id);
    }

    /// The senders on screen now, for the tray.
    pub fn senders(&self) -> Vec<(ConnectionId, String)> {
        let tiles = self.net.as_ref().map(NetHandle::tiles).unwrap_or_default();
        tiles.into_iter().map(|t| (t.id, t.sender_name)).collect()
    }

    /// Ends one sender's cast, like its Stop button.
    pub fn disconnect_sender(&self, connection: ConnectionId) {
        self.disconnect(connection);
    }

    /// Whether all sound is muted, or `None` if nobody sends any.
    pub fn muted(&self) -> Option<bool> {
        all_muted(&self.net.as_ref()?.tiles())
    }

    /// Mutes or unmutes every sender that is on screen now.
    pub fn set_muted(&self, muted: bool) {
        if let Some(net) = &self.net {
            set_muted(&net.tiles(), muted);
        }
    }

    /// The shortcuts of this window's own shell.
    pub(super) fn shell_actions(&mut self, ctx: &egui::Context, locked: bool) {
        let Some(shell) = &mut self.shell else { return };
        for action in shell.actions(ctx, false, locked) {
            self.act(ctx, action);
        }
    }

    /// The settings page and the opening animation, over everything else.
    pub(super) fn show_shell(&mut self, ctx: &egui::Context) {
        // Read again, not taken from the start of the frame: a sender may have
        // asked in the meantime.
        let waiting = self.wants_attention() || self.room.as_ref().is_some_and(|r| r.pad_is_open());
        if let Some(shell) = &mut self.shell {
            shell.show(ctx, waiting);
        }
    }

    /// Settings, the list of shortcuts and the About page. The PC app has its own.
    pub(super) fn settings_buttons(&mut self, ui: &mut egui::Ui) {
        if let Some(shell) = &mut self.shell {
            if ui.button("Settings").clicked() {
                shell.open_settings();
            }
            if ui.button("Keyboard shortcuts").clicked() {
                shell.open_shortcuts();
            }
            if ui.button(openplay_ui::ABOUT).clicked() {
                shell.open_about();
            }
        }
    }

    /// Says no to `question`: Deny, Cancel or Decline.
    pub(super) fn refuse(&mut self, question: Question) {
        match question {
            Question::Cast(connection) | Question::Code(connection) => {
                self.decide(connection, false);
            }
            Question::FilesAsk(connection, prompt) => {
                if let Some(net) = &self.net {
                    net.decide_files(connection, prompt, false);
                }
            }
            Question::Offer(connection, offer) => {
                if let Some(net) = &self.net {
                    net.decide_transfer(connection, offer, false);
                }
            }
            Question::ClipboardAsk(connection, prompt) => {
                if let Some(net) = &self.net {
                    net.decide_clipboard(connection, prompt, false);
                }
            }
            Question::PhoneAsk(connection, prompt) => {
                if let Some(net) = &self.net {
                    let ask = net
                        .phone()
                        .ask
                        .filter(|a| a.connection == connection && a.prompt == prompt);
                    if let Some(ask) = ask {
                        net.decide_phone(&ask, false);
                    }
                }
            }
            Question::LinkOpen(connection, link) => {
                if let Some(net) = &self.net {
                    net.answer_link(connection, link, false);
                }
            }
            Question::AppleCast(id) | Question::AppleCode(id) => self.refuse_apple(id),
        }
    }

    /// Called when a question is on screen, before it is drawn: Enter and Space
    /// press nothing but a focused refusal. The PIN pad still gets its Enter.
    pub(super) fn block_answer_keys(&mut self, ctx: &egui::Context) {
        let enter = openplay_ui::block_button_keys(ctx);
        if let Some(room) = &mut self.room {
            room.keep_enter(enter);
        }
    }
}

fn all_muted(tiles: &[Tile]) -> Option<bool> {
    let mut sounds = tiles.iter().filter_map(|t| t.audio.as_ref()).peekable();
    sounds.peek()?;
    Some(sounds.all(|a| a.muted()))
}

fn set_muted(tiles: &[Tile], muted: bool) {
    for audio in tiles.iter().filter_map(|t| t.audio.as_ref()) {
        audio.set_muted(muted);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use egui::{Event, Key, Modifiers};
    use openplay_common::AppConfig;
    use openplay_ui::Host;

    use super::*;
    use crate::net::Status;

    fn tile(id: u64, sound: bool) -> Tile {
        Tile {
            id: ConnectionId::for_test(id),
            sender_name: format!("sender {id}"),
            connected: true,
            frame: Arc::new(Mutex::new(Default::default())),
            counters: None,
            audio_only: false,
            audio: sound.then(openplay_pipeline::AudioControl::default),
            files_only: false,
        }
    }

    fn window(ctx: &egui::Context, room: bool) -> ReceiverWindow {
        let config = AppConfig {
            room_mode: room,
            room_admin_pin: "2468".to_string(),
            ..AppConfig::default()
        };
        // No test here changes a setting; a fresh folder all the same.
        let dir = tempfile::tempdir().unwrap();
        let shell = Shell::new(ctx, Host::Receiver, &config, dir.path().join("config.toml"));
        ReceiverWindow::new(ctx, config, None, false)
            .with_room_mode(ctx)
            .with_shell(shell)
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// One frame of `run` with `keys` pressed; returns the window commands.
    fn frame(
        ctx: &egui::Context,
        keys: &[Key],
        mut run: impl FnMut(&egui::Context),
    ) -> Vec<egui::ViewportCommand> {
        let events = keys
            .iter()
            .flat_map(|k| [key(*k, true), key(*k, false)])
            .collect();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| run(ctx));
        out.viewport_output
            .into_values()
            .flat_map(|v| v.commands)
            .collect()
    }

    fn changes_fullscreen(commands: &[egui::ViewportCommand]) -> bool {
        commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::Fullscreen(_)))
    }

    #[test]
    fn the_old_keys_still_work() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, false);
        frame(&ctx, &[], |_| {});
        for k in [Key::F11, Key::F] {
            assert!(changes_fullscreen(
                &frame(&ctx, &[k], |ctx| w.handle_keys(ctx, None))
            ));
        }
        frame(&ctx, &[Key::S], |ctx| w.handle_keys(ctx, None));
        assert!(w.show_stats);
    }

    #[test]
    fn a_locked_room_opens_the_pin_pad_and_nothing_else() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, true);
        // The command from turning room mode on.
        frame(&ctx, &[], |_| {});
        for k in [Key::F11, Key::F, Key::Escape] {
            let commands = frame(&ctx, &[k], |ctx| w.handle_keys(ctx, None));
            assert!(commands.is_empty(), "{k:?}: {commands:?}");
            let room = w.room.as_mut().unwrap();
            assert!(room.is_locked() && room.pad_is_open(), "{k:?}");
            room.lock(); // closes the pad
        }
        // Stats do no harm, as before.
        frame(&ctx, &[Key::S], |ctx| w.handle_keys(ctx, None));
        assert!(w.show_stats);
        // With the pad open every key belongs to it.
        w.room.as_mut().unwrap().open_pad();
        frame(&ctx, &[Key::S], |ctx| w.handle_keys(ctx, None));
        assert!(w.show_stats, "S went past the PIN pad");
    }

    #[test]
    fn mute_acts_on_all_sound_and_says_none_without_any() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, false);
        let tiles = [tile(1, true), tile(2, false), tile(3, true)];
        assert_eq!(all_muted(&tiles[1..2]), None);
        assert_eq!(all_muted(&tiles), Some(false));
        tiles[0].audio.as_ref().unwrap().set_muted(true);
        // One of two is not muted: the key mutes the rest.
        w.act_on(&ctx, Action::Mute, &tiles);
        assert_eq!(all_muted(&tiles), Some(true));
        w.act_on(&ctx, Action::Mute, &tiles);
        assert!(!tiles[0].audio.as_ref().unwrap().muted());
        assert_eq!(all_muted(&tiles), Some(false));
    }

    #[test]
    fn the_spotlight_goes_round_with_the_even_grid_in_between() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, false);
        let tiles = [tile(1, false), tile(2, false)];
        let (one, two) = (Some(tiles[0].id), Some(tiles[1].id));
        for expected in [one, two, None, one] {
            w.act_on(&ctx, Action::NextSpotlight, &tiles);
            assert_eq!(w.board.spotlight, expected);
        }
        for expected in [None, two, one] {
            w.act_on(&ctx, Action::PreviousSpotlight, &tiles);
            assert_eq!(w.board.spotlight, expected);
        }
        // Nothing to choose from, and never over a second screen.
        w.board.spotlight = None;
        w.act_on(&ctx, Action::NextSpotlight, &tiles[..1]);
        assert_eq!(w.board.spotlight, None);
        w.second_screen = one;
        w.act_on(&ctx, Action::NextSpotlight, &tiles);
        assert_eq!(w.board.spotlight, None);
    }

    #[test]
    fn drawing_needs_a_sender() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, false);
        w.act_on(&ctx, Action::Drawing, &[]);
        assert!(!w.board.drawing);
        let tiles = [tile(1, false)];
        w.act_on(&ctx, Action::Drawing, &tiles);
        assert!(w.board.drawing);
        w.act_on(&ctx, Action::Drawing, &tiles);
        assert!(!w.board.drawing);
    }

    /// A window showing `status` as its question, with the buttons live.
    fn asking(ctx: &egui::Context, room: bool, status: Status) -> ReceiverWindow {
        let mut w = window(ctx, room);
        w.status = Some(Arc::new(Mutex::new(status)));
        frame(ctx, &[], |ctx| w.draw(ctx));
        std::thread::sleep(Duration::from_millis(850));
        frame(ctx, &[], |ctx| w.draw(ctx));
        assert!(w.questions.armed(Instant::now()), "the buttons are live");
        w
    }

    fn cast_prompt() -> Status {
        Status::PendingConsent {
            sender_name: "Ann".to_string(),
            connection: ConnectionId::for_test(1),
            via_relay: false,
            files_only: false,
        }
    }

    fn code_page() -> Status {
        Status::ShowingCode {
            sender_name: "Ann".to_string(),
            code: "123456".to_string(),
            connection: ConnectionId::for_test(1),
            via_relay: false,
        }
    }

    /// The whole window, a question on screen with its buttons live, and every
    /// key with Tab, Enter and Space. Some may say no; none may say yes or tick
    /// "Remember this device".
    #[test]
    fn no_key_says_yes() {
        for status in [cast_prompt(), code_page()] {
            let ctx = egui::Context::default();
            let mut w = asking(&ctx, false, status);
            for _ in 0..2 {
                for k in Key::ALL {
                    for keys in [[Key::Tab, *k], [*k, Key::Enter], [Key::Space, Key::Tab]] {
                        frame(&ctx, &keys, |ctx| w.draw(ctx));
                        assert!(!w.remember, "{k:?} ticked Remember this device");
                    }
                }
            }
            assert!(
                w.decisions.iter().all(|(_, yes)| !yes),
                "a key said yes: {:?}",
                w.decisions
            );
        }
    }

    #[test]
    fn esc_says_no_to_the_question_on_screen() {
        for status in [cast_prompt(), code_page()] {
            let ctx = egui::Context::default();
            let mut w = asking(&ctx, false, status);
            let commands = frame(&ctx, &[Key::Escape], |ctx| w.draw(ctx));
            assert_eq!(w.decisions, [(ConnectionId::for_test(1), false)]);
            assert!(!changes_fullscreen(&commands), "Esc also left fullscreen");
        }
    }

    #[test]
    fn esc_in_the_first_moment_of_a_question_does_nothing() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, false);
        w.status = Some(Arc::new(Mutex::new(cast_prompt())));
        frame(&ctx, &[], |ctx| w.draw(ctx));
        frame(&ctx, &[Key::Escape], |ctx| w.draw(ctx));
        assert!(w.decisions.is_empty());
    }

    #[test]
    fn a_locked_room_keeps_esc_for_the_pin_pad() {
        let ctx = egui::Context::default();
        let mut w = asking(&ctx, true, cast_prompt());
        frame(&ctx, &[Key::Escape], |ctx| w.draw(ctx));
        assert!(w.decisions.is_empty());
        assert!(w.room.as_ref().unwrap().pad_is_open());
    }

    /// Tab to the refusal, then Enter or Space presses it.
    #[test]
    fn a_focused_refusal_can_be_pressed() {
        for status in [cast_prompt(), code_page()] {
            for press in [Key::Enter, Key::Space] {
                let ctx = egui::Context::default();
                let mut w = asking(&ctx, false, status.clone());
                for _ in 0..6 {
                    if !w.decisions.is_empty() {
                        break;
                    }
                    frame(&ctx, &[Key::Tab], |ctx| w.draw(ctx));
                    frame(&ctx, &[press], |ctx| w.draw(ctx));
                }
                assert_eq!(
                    w.decisions,
                    [(ConnectionId::for_test(1), false)],
                    "{press:?}"
                );
            }
        }
    }

    #[test]
    fn answer_buttons_are_finger_sized() {
        let ctx = egui::Context::default();
        let mut w = asking(&ctx, false, cast_prompt());
        let out = ctx.run(egui::RawInput::default(), |ctx| w.draw(ctx));
        let mut heights = Vec::new();
        for clipped in &out.shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                if r.fill == openplay_ui::SUCCESS || r.fill == openplay_ui::DANGER {
                    heights.push(r.rect.height());
                }
            }
        }
        assert_eq!(heights.len(), 2, "{heights:?}");
        assert!(heights.iter().all(|h| *h >= openplay_ui::TOUCH_TARGET));
    }

    #[test]
    fn enter_still_reaches_the_pin_pad_during_a_question() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, true);
        let room = w.room.as_mut().unwrap();
        room.open_pad();
        let typed = Event::Text("2468".to_string());
        let input = egui::RawInput {
            events: vec![typed],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| w.room_pin_pad(ctx));
        frame(&ctx, &[Key::Enter], |ctx| {
            w.block_answer_keys(ctx);
            w.room_pin_pad(ctx);
        });
        assert!(!w.room.as_ref().unwrap().is_locked());
    }
}
