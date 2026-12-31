//! The question "send these files?" for a helper program's send
//! (`local_send.rs`), and when its buttons can be pressed.
//!
//! Only a click on Send says yes. No key does, and no time, and not while
//! another device controls this computer: the click may be that device's.

use std::time::{Duration, Instant};

use egui::{RichText, Vec2};
use openplay_local_send::{Question, Ticket, ANSWER_AFTER};
use openplay_sender::DiscoveredReceiver;
use openplay_ui as theme;

/// The question on screen, and what the person has seen of it.
#[derive(Default)]
pub(crate) struct QuestionWindow {
    ticket: Option<Ticket>,
    /// Since when it is shown in a window that has the focus.
    since: Option<Instant>,
    /// The last file's name was on screen.
    end_seen: bool,
    /// "Do not send" was given the keyboard.
    focused: bool,
}

impl QuestionWindow {
    /// Forgets what was seen: the question went, or something covers it. If it
    /// comes back it starts from the beginning.
    pub(crate) fn hide(&mut self) {
        *self = Self::default();
    }

    fn armed(&self, now: Instant) -> bool {
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) >= ANSWER_AFTER)
    }

    /// Draws `question`. `Some(true)` when Send was clicked, `Some(false)` for
    /// "Do not send". While this computer is `controlled` by another device,
    /// only "Do not send" works.
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        question: &Question<DiscoveredReceiver>,
        controlled: bool,
        now: Instant,
    ) -> Option<bool> {
        if self.ticket != Some(question.ticket) {
            self.hide();
            self.ticket = Some(question.ticket);
        }
        if !ctx.input(|i| i.focused) {
            // The click that brings the window forward must not answer.
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(now);
        }
        let mut answer = None;
        egui::Window::new("local-send-question")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let screen = ctx.screen_rect().size();
                ui.set_width((screen.x - 60.0).clamp(300.0, 460.0));
                ui.vertical_centered(|ui| {
                    self.what(ui, question, (screen.y - 400.0).clamp(80.0, 260.0));
                    answer = self.buttons(ui, controlled, now);
                });
            });
        // The buttons come alive without a move of the mouse.
        ctx.request_repaint_after(Duration::from_millis(100));
        answer
    }

    /// Who gets which files.
    fn what(
        &mut self,
        ui: &mut egui::Ui,
        question: &Question<DiscoveredReceiver>,
        list_height: f32,
    ) {
        ui.label(
            RichText::new("A program on this computer wants to send files")
                .size(20.0)
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(question.target.display_name())
                        .size(22.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                let addresses: Vec<String> = question
                    .target
                    .addrs()
                    .iter()
                    .map(|a| a.to_string())
                    .collect();
                ui.label(
                    RichText::new(format!("at {}", addresses.join(", ")))
                        .small()
                        .color(theme::MUTED),
                );
            });
        });
        let count = question.files.len();
        ui.label(format!(
            "{count} file{}, {}",
            if count == 1 { "" } else { "s" },
            theme::bytes_text(question.total)
        ));
        egui::ScrollArea::vertical()
            .id_salt(question.ticket)
            .max_height(list_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut last = egui::Rect::NOTHING;
                    for file in question.files.iter() {
                        // Wrapped and never cut: the end of a name says what
                        // kind of file it is.
                        ui.add(egui::Label::new(RichText::new(&file.name).monospace()).wrap());
                        let size = ui.label(
                            RichText::new(theme::bytes_text(file.size))
                                .small()
                                .color(theme::MUTED),
                        );
                        last = size.rect;
                        ui.add_space(4.0);
                    }
                    if self.since.is_some()
                        && ui.is_rect_visible(last)
                        && last.bottom() <= ui.clip_rect().bottom() + 1.0
                    {
                        self.end_seen = true;
                    }
                });
            });
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        if !ui.fonts(|f| question.files.iter().all(|i| f.has_glyphs(&font, &i.name))) {
            ui.label(
                RichText::new("Boxes in a name are characters that cannot be shown here.")
                    .color(theme::WARNING),
            );
        }
        ui.label(
            RichText::new(
                "The program chose the files and their names. The other screen asks its own \
                 user before anything is saved there.",
            )
            .small()
            .color(theme::MUTED),
        );
    }

    fn buttons(&mut self, ui: &mut egui::Ui, controlled: bool, now: Instant) -> Option<bool> {
        let armed = self.armed(now);
        if !self.end_seen {
            ui.label(RichText::new("Scroll to the end of the list to send.").color(theme::WARNING));
        }
        let mut answer = None;
        ui.horizontal(|ui| {
            let size = Vec2::new(150.0, theme::TOUCH_TARGET);
            ui.add_space(((ui.available_width() - 2.0 * size.x - 16.0) / 2.0).max(0.0));
            let send = theme::marked_button(
                ui,
                theme::Mark::Check,
                "Send",
                theme::SUCCESS,
                size,
                armed && self.end_seen && !controlled,
            );
            ui.add_space(8.0);
            let refuse = theme::marked_button(
                ui,
                theme::Mark::Cross,
                "Do not send",
                theme::DANGER,
                size,
                armed,
            );
            if armed && !self.focused {
                self.focused = true;
                refuse.request_focus();
            }
            // Both in one frame is no yes.
            if refuse.clicked() {
                answer = Some(false);
            } else if send.clicked() {
                answer = Some(true);
            }
        });
        if controlled {
            ui.label(
                RichText::new("Locked while another device controls this computer.")
                    .small()
                    .color(theme::MUTED),
            );
        }
        answer
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use egui::{Event, Key, Pos2};
    use openplay_local_send::FileItem;

    fn receiver() -> DiscoveredReceiver {
        let ip = "192.168.1.5".parse().unwrap();
        DiscoveredReceiver::manual_ip(
            openplay_sender::Protocol::OpenPlay,
            "Board".into(),
            ip,
            7290,
        )
    }

    pub(crate) fn question(ticket: Ticket, files: usize) -> Question<DiscoveredReceiver> {
        let files: Vec<FileItem> = (0..files)
            .map(|n| FileItem {
                name: format!("file-{n}.txt"),
                size: 10,
            })
            .collect();
        Question {
            ticket,
            target: receiver(),
            total: 10 * files.len() as u64,
            files: files.into(),
        }
    }

    /// A window of the size the app starts with, and a clock.
    struct Screen {
        ctx: egui::Context,
        window: QuestionWindow,
        now: Instant,
        focused: bool,
        controlled: bool,
        /// What the last frame drew: each text and where.
        texts: Vec<(String, egui::Rect)>,
    }

    impl Screen {
        fn new() -> Self {
            let ctx = egui::Context::default();
            theme::apply_theme(&ctx);
            theme::apply_touch_sizes(&ctx);
            Self {
                ctx,
                window: QuestionWindow::default(),
                now: Instant::now(),
                focused: true,
                controlled: false,
                texts: Vec::new(),
            }
        }

        fn frame(&mut self, q: &Question<DiscoveredReceiver>, events: Vec<Event>) -> Option<bool> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(560.0, 800.0),
                )),
                focused: self.focused,
                events,
                ..Default::default()
            };
            let mut answer = None;
            let output = self.ctx.run(input, |ctx| {
                theme::block_button_keys(ctx);
                let shown = self.window.show(ctx, q, self.controlled, self.now);
                answer = answer.or(shown);
            });
            self.texts.clear();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut self.texts);
            }
            answer
        }

        fn wait(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
        }

        fn at(&self, text: &str) -> Pos2 {
            self.texts
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("{text} is not shown"))
                .1
                .center()
        }

        fn click(&mut self, q: &Question<DiscoveredReceiver>, text: &str) -> Option<bool> {
            let pos = self.at(text);
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let moved = self.frame(q, vec![Event::PointerMoved(pos)]);
            let down = self.frame(q, vec![button(true)]);
            let up = self.frame(q, vec![button(false)]);
            moved.or(down).or(up)
        }

        fn press(&mut self, q: &Question<DiscoveredReceiver>, key: Key) -> Option<bool> {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            let down = self.frame(q, vec![event(true)]);
            let up = self.frame(q, vec![event(false)]);
            down.or(up)
        }
    }

    /// Every text in `shape`, and where it is.
    pub(crate) fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.text().to_string(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }

    #[test]
    fn the_buttons_are_dead_for_800_ms_and_then_a_click_answers() {
        for (button, expected) in [("Send", true), ("Do not send", false)] {
            let mut screen = Screen::new();
            let q = question(1, 2);
            for _ in 0..3 {
                assert_eq!(screen.frame(&q, vec![]), None);
            }
            screen.wait(799);
            assert_eq!(screen.click(&q, button), None, "{button} worked too early");
            screen.wait(1);
            screen.frame(&q, vec![]);
            assert_eq!(screen.click(&q, button), Some(expected), "{button}");
        }
    }

    /// A device that controls this computer could press Send itself.
    #[test]
    fn send_is_locked_while_another_device_controls() {
        const NOTE: &str = "Locked while another device controls this computer.";
        for (button, controlled, expected) in [
            ("Send", true, None),
            ("Do not send", true, Some(false)),
            ("Send", false, Some(true)),
        ] {
            let mut screen = Screen::new();
            screen.controlled = controlled;
            let q = question(1, 1);
            screen.frame(&q, vec![]);
            screen.frame(&q, vec![]);
            screen.wait(1000);
            screen.frame(&q, vec![]);
            assert_eq!(screen.click(&q, button), expected, "{button}, {controlled}");
            assert_eq!(screen.texts.iter().any(|(t, _)| t == NOTE), controlled);
        }
    }

    #[test]
    fn a_press_begun_too_early_does_not_count_when_let_go() {
        let mut screen = Screen::new();
        let q = question(1, 1);
        screen.frame(&q, vec![]);
        screen.frame(&q, vec![]);
        let pos = screen.at("Send");
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        screen.frame(&q, vec![Event::PointerMoved(pos), button(true)]);
        screen.wait(1000);
        screen.frame(&q, vec![]);
        assert_eq!(screen.frame(&q, vec![button(false)]), None);
    }

    #[test]
    fn another_question_and_a_hidden_one_start_again() {
        let mut screen = Screen::new();
        screen.frame(&question(1, 1), vec![]);
        screen.frame(&question(1, 1), vec![]);
        screen.wait(1000);
        let second = question(2, 1);
        screen.frame(&second, vec![]);
        assert_eq!(screen.click(&second, "Send"), None);
        screen.wait(1000);
        screen.window.hide();
        screen.frame(&second, vec![]);
        assert_eq!(screen.click(&second, "Send"), None);
    }

    /// The click that brings a window forward is not an answer.
    #[test]
    fn time_counts_only_while_the_window_has_the_focus() {
        let mut screen = Screen::new();
        let q = question(1, 1);
        screen.focused = false;
        screen.frame(&q, vec![]);
        screen.wait(60_000);
        screen.frame(&q, vec![]);
        assert_eq!(screen.click(&q, "Send"), None);
        screen.focused = true;
        assert_eq!(screen.click(&q, "Send"), None);
        screen.wait(800);
        screen.frame(&q, vec![]);
        assert_eq!(screen.click(&q, "Send"), Some(true));
    }

    #[test]
    fn a_long_list_must_be_seen_to_its_end_before_send_works() {
        let mut screen = Screen::new();
        let q = question(1, 100);
        for _ in 0..3 {
            screen.frame(&q, vec![]);
        }
        screen.wait(5000);
        screen.frame(&q, vec![]);
        assert_eq!(screen.click(&q, "Send"), None, "the end was not seen");
        let list = screen.at("file-0.txt");
        screen.frame(&q, vec![Event::PointerMoved(list)]);
        for _ in 0..200 {
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, -200.0),
                modifiers: Default::default(),
            };
            screen.frame(&q, vec![wheel]);
        }
        assert!(screen.window.end_seen);
        assert_eq!(screen.click(&q, "Send"), Some(true));

        // Saying no needs no reading.
        let mut screen = Screen::new();
        screen.frame(&q, vec![]);
        screen.frame(&q, vec![]);
        screen.wait(800);
        screen.frame(&q, vec![]);
        assert_eq!(screen.click(&q, "Do not send"), Some(false));
    }

    #[test]
    fn no_key_sends_and_enter_says_no() {
        for key in [Key::Enter, Key::Space] {
            let mut screen = Screen::new();
            let q = question(1, 1);
            screen.frame(&q, vec![]);
            screen.frame(&q, vec![]);
            assert_eq!(screen.press(&q, key), None, "too early");
            screen.wait(800);
            screen.frame(&q, vec![]);
            screen.frame(&q, vec![]);
            assert_eq!(screen.press(&q, key), Some(false));
        }
        // However the focus is moved, no key reaches Send.
        let mut screen = Screen::new();
        let q = question(1, 1);
        screen.frame(&q, vec![]);
        screen.wait(1000);
        for _ in 0..6 {
            screen.press(&q, Key::Tab);
            for key in [Key::Enter, Key::Space] {
                assert_ne!(screen.press(&q, key), Some(true));
            }
        }
    }

    #[test]
    fn a_name_the_font_cannot_draw_gets_a_warning() {
        const WARNING: &str = "Boxes in a name are characters that cannot be shown here.";
        for (name, expected) in [("caf\u{e9}.txt", false), ("\u{6587}.txt", true)] {
            let mut screen = Screen::new();
            let mut q = question(1, 1);
            q.files = vec![FileItem {
                name: name.into(),
                size: 10,
            }]
            .into();
            for _ in 0..3 {
                screen.frame(&q, vec![]);
            }
            let shown = screen.texts.iter().any(|(t, _)| t == WARNING);
            assert_eq!(shown, expected, "{name}");
        }
    }

    #[test]
    fn it_shows_the_receiver_its_address_the_total_and_every_name() {
        let mut screen = Screen::new();
        let q = question(1, 3);
        for _ in 0..3 {
            screen.frame(&q, vec![]);
        }
        for text in [
            "Board",
            "at 192.168.1.5:7290",
            "3 files, 30 bytes",
            "file-0.txt",
            "file-1.txt",
            "file-2.txt",
        ] {
            screen.at(text);
        }
    }
}
