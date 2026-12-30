//! Shared Clipboard on the receiver's screen: the question, the "Send
//! clipboard" button, and text from the other device being put on the
//! clipboard.
//!
//! The clipboard is read only in the moment after "Send clipboard" is
//! pressed, never in the background: at once on macOS and Windows, and on
//! Linux with the same request as Ctrl+V, whose text comes some frames later.
//! That gives the text only: a mark a password manager may have put on a
//! copy is not visible here.

use std::time::{Duration, Instant};

use egui::{RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::files::two_buttons;
use super::page::{question_window, sized};
use super::question::Question;
use super::ReceiverWindow;
use crate::net::{ClipboardAsk, ClipboardPeer, ClipboardView};

/// How long the window waits for the system to hand over the clipboard after
/// "Send clipboard" was pressed.
const PASTE_WAIT: Duration = Duration::from_secs(2);

const NOT_READ: &str = "The clipboard could not be read, or has no text.";

/// How long the other sentences stay on screen.
const TOAST_TIME: Duration = Duration::from_secs(6);

/// What the window itself remembers about the clipboard.
#[derive(Default)]
pub(super) struct ClipboardPanel {
    /// "Send clipboard" was pressed for this device, and the clipboard's
    /// text has been asked for.
    waiting: Option<(ConnectionId, Instant)>,
    /// A sentence to show for a while.
    toast: Option<(String, Instant)>,
    /// "Text from X was put on the clipboard." In its own field, so that no
    /// other sentence takes its place before a person could read it.
    arrived: Option<theme::Notice>,
}

impl ReceiverWindow {
    /// Puts text that arrived from another device on the system clipboard,
    /// and remembers to say so. The combined app calls this on every page,
    /// so the text does not wait for the receiving page to be opened; it
    /// still waits for the window's next frame, and a hidden window may have
    /// none until it is shown. At most one text is written per frame (see
    /// [`theme::clipboard_free`]); another waits for the next frame.
    pub fn take_arrived_clipboard(&mut self, ctx: &egui::Context) {
        if !theme::clipboard_free(ctx) {
            return;
        }
        let Some(arrived) = self
            .net
            .as_ref()
            .and_then(|net| net.take_arrived_clipboard())
        else {
            return;
        };
        if arrived.at.elapsed() >= theme::CLIPBOARD_MAX_WAIT {
            // Not written: it would replace what was copied since.
            self.clipboard.toast = Some((
                format!(
                    "Text from {} waited too long and was not put on the clipboard.",
                    arrived.sender_name
                ),
                Instant::now(),
            ));
            return;
        }
        theme::copy_text(ctx, arrived.text.clone());
        // Where the system needs it, only a focused window writes (see
        // `theme::clipboard_free`); the system does not say whether the write
        // worked.
        self.clipboard.arrived = Some(theme::Notice::new(theme::clipboard_arrival_text(
            &arrived.sender_name,
            &arrived.text,
        )));
    }

    /// What to show about the clipboard, if the network side is running.
    pub(super) fn clipboard_view(&self) -> ClipboardView {
        self.net.as_ref().map(|n| n.clipboard()).unwrap_or_default()
    }

    /// Draws the clipboard question, if it is the one on screen, and the
    /// controls, and moves text between the network side and the system
    /// clipboard.
    pub(super) fn clipboard_overlay(
        &mut self,
        ctx: &egui::Context,
        view: &ClipboardView,
        question: Option<Question>,
        controlled: bool,
    ) {
        self.take_arrived_clipboard(ctx);
        let Some(net) = &self.net else {
            return;
        };

        // The clipboard's text, handed over because "Send clipboard" was
        // pressed. A paste nobody asked for is not ours to send.
        // A device with touch control could have pressed "Send clipboard"
        // itself: nothing is sent while one has it.
        if controlled {
            self.clipboard.waiting = None;
        }
        if let Some((connection, asked)) = self.clipboard.waiting {
            let pasted = ctx.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
            });
            // The time limit first: a paste that comes after it is a later
            // Ctrl+V, not the answer to "Send clipboard".
            if asked.elapsed() < PASTE_WAIT {
                if let Some(text) = pasted {
                    self.clipboard.waiting = None;
                    net.send_clipboard(connection, text);
                }
            } else {
                self.clipboard.waiting = None;
                self.clipboard.toast = Some((NOT_READ.to_string(), Instant::now()));
            }
        }

        if let Some(note) = view.note.clone() {
            net.dismiss_clipboard_note();
            self.clipboard.toast = Some((note, Instant::now()));
        }
        if self
            .clipboard
            .toast
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= TOAST_TIME)
        {
            self.clipboard.toast = None;
        }
        let now = Instant::now();
        self.clipboard.arrived.take_if(|notice| notice.is_over(now));

        if let (Some(Question::ClipboardAsk(..)), Some(ask)) = (question, &view.ask) {
            let room = self.room.is_some();
            question_window(ctx, "clipboard-ask", room, |ui| self.clipboard_ask(ui, ask));
        }
        if view.shared.is_empty()
            && self.clipboard.toast.is_none()
            && self.clipboard.arrived.is_none()
        {
            return;
        }
        egui::Window::new("clipboard-shared")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::LEFT_BOTTOM, Vec2::new(16.0, -16.0))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                for peer in &view.shared {
                    self.clipboard_peer(ui, ctx, peer, controlled);
                }
                if let Some(notice) = &mut self.clipboard.arrived {
                    notice.show(ui, now);
                }
                if let Some((text, _)) = &self.clipboard.toast {
                    ui.label(RichText::new(text).small().color(theme::MUTED));
                }
            });
    }

    fn clipboard_ask(&mut self, ui: &mut egui::Ui, ask: &ClipboardAsk) {
        ui.label(
            RichText::new("Share clipboards with this device?")
                .size(sized(ui, 22.0))
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(&ask.sender_name)
                        .size(sized(ui, 24.0))
                        .strong()
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(
                        "For this cast only, text only. Text it sends is put on this \
                         clipboard and stays there after the cast. Your text goes \
                         to it only when you press \"Send clipboard\" here.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
                if ask.via_internet {
                    ui.label(
                        RichText::new(
                            "This cast comes over the internet, through a relay. Text \
                             sent in either direction crosses the internet.",
                        )
                        .small()
                        .color(theme::WARNING),
                    );
                }
            });
        });
        ui.add_space(4.0);
        let (allow, deny) = two_buttons(ui, "Allow", "Deny", self.questions.armed(Instant::now()));
        if let Some(net) = &self.net {
            if allow {
                net.decide_clipboard(ask.connection, ask.prompt, true);
            } else if deny {
                net.decide_clipboard(ask.connection, ask.prompt, false);
            }
        }
    }

    fn clipboard_peer(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        peer: &ClipboardPeer,
        controlled: bool,
    ) {
        if !peer.connected {
            // Allow was pressed; the sender has not opened its channel yet.
            ui.label(
                RichText::new(format!(
                    "Clipboard allowed for {}. Waiting for it to connect.",
                    peer.sender_name
                ))
                .strong(),
            );
            if ui.button("Stop").clicked() {
                if let Some(net) = &self.net {
                    net.stop_clipboard(peer.connection);
                }
            }
            return;
        }
        ui.label(RichText::new(format!("Clipboard shared with {}", peer.sender_name)).strong());
        ui.horizontal(|ui| {
            let waiting = self.clipboard.waiting.is_some();
            if ui
                .add_enabled(!waiting && !controlled, egui::Button::new("Send clipboard"))
                .clicked()
            {
                match theme::request_copied_text(ctx) {
                    theme::CopiedText::Text(text) => {
                        if let Some(net) = &self.net {
                            net.send_clipboard(peer.connection, text);
                        }
                    }
                    theme::CopiedText::Nothing => {
                        self.clipboard.toast = Some((NOT_READ.to_string(), Instant::now()));
                    }
                    theme::CopiedText::Later => {
                        self.clipboard.waiting = Some((peer.connection, Instant::now()));
                    }
                }
            }
            if ui.button("Stop").clicked() {
                if let Some(net) = &self.net {
                    net.stop_clipboard(peer.connection);
                }
            }
        });
        ui.label(
            RichText::new("Sends whatever is copied now, including passwords.")
                .small()
                .color(theme::WARNING),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{ArrivedText, NetHandle, SharedClipboardView};
    use openplay_common::AppConfig;

    fn id(n: u64) -> ConnectionId {
        ConnectionId::for_test(n)
    }

    /// Draws one frame of the overlay and gives the texts on it.
    fn frame(
        window: &mut ReceiverWindow,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        question: Option<Question>,
    ) -> String {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            let view = window.clipboard_view();
            window.clipboard_overlay(ctx, &view, question, false);
        });
        let mut texts = String::new();
        for clipped in &output.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                texts.push_str(t.galley.text());
                texts.push('\n');
            }
        }
        texts
    }

    fn peer() -> ClipboardPeer {
        ClipboardPeer {
            connected: true,
            connection: id(1),
            sender_name: "Guest".into(),
        }
    }

    /// A device sends one item and closes at once. "No longer shared" must
    /// not take the place of the sentence that says what it did.
    #[test]
    fn the_arrival_notice_is_not_replaced_by_the_end_of_sharing() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        let (net, _sent) = NetHandle::for_test(view.clone());
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        {
            let mut view = view.lock().unwrap();
            view.arrived = Some(ArrivedText {
                at: std::time::Instant::now(),
                connection: id(1),
                sender_name: "Guest".into(),
                text: "http://example.invalid".into(),
            });
            view.note = Some("Clipboards are no longer shared with Guest.".into());
        }
        // The first frame of a new egui window is not visible.
        frame(&mut window, &ctx, vec![], None);
        let texts = frame(&mut window, &ctx, vec![], None);
        assert!(
            texts.contains("Text from Guest was put on the clipboard."),
            "{texts}"
        );
        assert!(texts.contains("no longer shared"), "{texts}");
    }

    #[test]
    fn a_paste_is_sent_only_within_the_time_limit() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        view.lock().unwrap().shared = vec![peer()];
        let (net, mut sent) = NetHandle::for_test(view);
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let paste = || vec![egui::Event::Paste("copied".into())];

        window.clipboard.waiting = Some((id(1), Instant::now() - PASTE_WAIT));
        frame(&mut window, &ctx, paste(), None);
        assert_eq!(sent(), None, "a late paste is not ours to send");
        assert!(window.clipboard.waiting.is_none());

        window.clipboard.waiting = Some((id(1), Instant::now()));
        frame(&mut window, &ctx, paste(), None);
        assert_eq!(sent(), Some((id(1), "copied".to_string())));
        frame(&mut window, &ctx, paste(), None);
        assert_eq!(sent(), None, "nobody asked for this one");
    }

    /// Esc, shortcuts and the tray say no through `refuse`. For the clipboard
    /// question that must reach the network as a refusal of that prompt.
    #[test]
    fn refusing_the_clipboard_question_says_no() {
        let dir = tempfile::tempdir().unwrap();
        let store = openplay_crypto::pairing::PairedStore::new(dir.path().join("paired.json"));
        let prompt = openplay_abilities::clipboard::request_clipboard(
            &mut openplay_abilities::Abilities::new(store),
            "1",
            "Guest",
        )
        .unwrap()
        .id();
        let ctx = egui::Context::default();
        let (net, mut sent) = NetHandle::for_test(SharedClipboardView::default());
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        window.refuse(Question::ClipboardAsk(id(1), prompt));
        assert_eq!(sent(), Some((id(1), "decide false".to_string())));
        assert_eq!(sent(), None);
    }

    #[test]
    fn the_person_is_told_what_send_sends_and_that_text_stays() {
        let dir = tempfile::tempdir().unwrap();
        let store = openplay_crypto::pairing::PairedStore::new(dir.path().join("paired.json"));
        let prompt = openplay_abilities::clipboard::request_clipboard(
            &mut openplay_abilities::Abilities::new(store),
            "1",
            "Guest",
        )
        .unwrap()
        .id();
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        *view.lock().unwrap() = ClipboardView {
            shared: vec![peer()],
            ask: Some(ClipboardAsk {
                via_internet: false,
                connection: id(1),
                sender_name: "Guest".into(),
                prompt,
            }),
            ..Default::default()
        };
        let (net, _sent) = NetHandle::for_test(view);
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let question = Some(Question::ClipboardAsk(id(1), prompt));
        frame(&mut window, &ctx, vec![], question);
        let texts = frame(&mut window, &ctx, vec![], question);
        assert!(texts.contains("including passwords"), "{texts}");
        assert!(texts.contains("stays there after the cast"), "{texts}");
    }

    /// A device with touch control must not take this computer's clipboard
    /// by clicking "Send clipboard" itself: the button does nothing then.
    #[test]
    fn send_clipboard_is_locked_while_a_device_controls() {
        fn click_send(controlled: bool, at_once: bool) -> (bool, Option<String>) {
            let ctx = egui::Context::default();
            if at_once {
                theme::set_clipboard_reader(&ctx, || Some("copied".into()));
            }
            let view = SharedClipboardView::default();
            view.lock().unwrap().shared = vec![peer()];
            let (net, mut sent) = NetHandle::for_test(view);
            let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let screen = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            ));
            let run = |window: &mut ReceiverWindow, events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    screen_rect: screen,
                    events,
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    let view = window.clipboard_view();
                    window.clipboard_overlay(ctx, &view, None, controlled);
                });
                out.shapes.iter().find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Send clipboard" => {
                        Some(t.pos + egui::vec2(4.0, 4.0))
                    }
                    _ => None,
                })
            };
            // A new egui window is laid out before it is drawn.
            let at = (0..3)
                .find_map(|_| run(&mut window, vec![]))
                .expect("the button is drawn");
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            run(
                &mut window,
                vec![egui::Event::PointerMoved(at), button(true)],
            );
            run(&mut window, vec![button(false)]);
            let sent = sent().map(|(_, text)| text);
            (window.clipboard.waiting.is_some(), sent)
        }
        assert_eq!(click_send(false, false), (true, None), "asks for it");
        assert_eq!(click_send(false, true), (false, Some("copied".into())));
        for at_once in [false, true] {
            let did = click_send(true, at_once);
            assert_eq!(did, (false, None), "with control the click does nothing");
        }
    }

    /// Allow was pressed but the channel is not open: Stop is there, and
    /// "Send clipboard" is not (nothing could cross yet).
    #[test]
    fn an_unconnected_peer_has_stop_but_no_send() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        view.lock().unwrap().shared = vec![ClipboardPeer {
            connected: false,
            ..peer()
        }];
        let (net, _sent) = NetHandle::for_test(view);
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        frame(&mut window, &ctx, vec![], None);
        let texts = frame(&mut window, &ctx, vec![], None);
        assert!(texts.contains("Waiting for it to connect"), "{texts}");
        assert!(texts.contains("Stop"), "{texts}");
        assert!(!texts.contains("Send clipboard"), "{texts}");
    }

    /// A cast that comes through the relay says that text crosses the internet.
    #[test]
    fn the_question_says_so_when_the_cast_comes_over_the_internet() {
        let dir = tempfile::tempdir().unwrap();
        let store = openplay_crypto::pairing::PairedStore::new(dir.path().join("paired.json"));
        let prompt = openplay_abilities::clipboard::request_clipboard(
            &mut openplay_abilities::Abilities::new(store),
            "1",
            "Guest",
        )
        .unwrap()
        .id();
        for via_internet in [false, true] {
            let ctx = egui::Context::default();
            let view = SharedClipboardView::default();
            view.lock().unwrap().ask = Some(ClipboardAsk {
                connection: id(1),
                sender_name: "Guest".into(),
                prompt,
                via_internet,
            });
            let (net, _sent) = NetHandle::for_test(view);
            let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let question = Some(Question::ClipboardAsk(id(1), prompt));
            frame(&mut window, &ctx, vec![], question);
            let texts = frame(&mut window, &ctx, vec![], question);
            assert_eq!(texts.contains("over the internet"), via_internet, "{texts}");
        }
    }

    /// Text the sender side put on the clipboard this frame is not
    /// overwritten unseen: this side's text waits for the next frame.
    #[test]
    fn one_text_per_frame_and_the_rest_waits() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        let arrived = |text: &str| ArrivedText {
            at: std::time::Instant::now(),
            connection: id(1),
            sender_name: "Guest".into(),
            text: text.into(),
        };
        view.lock().unwrap().arrived = Some(arrived("from the guest"));
        let (net, _sent) = NetHandle::for_test(view.clone());
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            theme::copy_text(ctx, "from the other side".into());
            window.take_arrived_clipboard(ctx);
        });
        assert_eq!(output.platform_output.copied_text, "from the other side");
        assert!(view.lock().unwrap().arrived.is_some(), "still waiting");
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            window.take_arrived_clipboard(ctx);
        });
        assert_eq!(output.platform_output.copied_text, "from the guest");
    }

    /// A window without focus is not written to: some systems drop the write
    /// and say nothing. The text waits and no notice claims it was copied.
    #[test]
    fn text_waits_for_focus_only_where_the_system_needs_it() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        view.lock().unwrap().arrived = Some(ArrivedText {
            connection: id(1),
            sender_name: "Guest".into(),
            text: "from the guest".into(),
            at: Instant::now(),
        });
        let (net, _sent) = NetHandle::for_test(view.clone());
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let run = |window: &mut ReceiverWindow, focused: bool| {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            ctx.run(input, |ctx| window.take_arrived_clipboard(ctx))
                .platform_output
                .copied_text
        };
        if theme::CLIPBOARD_WRITE_NEEDS_FOCUS {
            assert_eq!(run(&mut window, false), "");
            assert!(view.lock().unwrap().arrived.is_some(), "still waiting");
            assert!(window.clipboard.arrived.is_none(), "no claim it was copied");
            assert_eq!(run(&mut window, true), "from the guest");
        } else {
            // macOS takes the write from a window without focus (#239).
            assert_eq!(run(&mut window, false), "from the guest");
        }
        assert!(window.clipboard.arrived.is_some());
    }

    /// Text that waited longer than the limit would replace what the person
    /// copied since. It is dropped, and they are told.
    #[test]
    fn text_that_waited_too_long_is_not_written() {
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        view.lock().unwrap().arrived = Some(ArrivedText {
            connection: id(1),
            sender_name: "Guest".into(),
            text: "old text".into(),
            at: Instant::now() - theme::CLIPBOARD_MAX_WAIT,
        });
        let (net, _sent) = NetHandle::for_test(view.clone());
        let mut window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            window.take_arrived_clipboard(ctx)
        });
        assert_eq!(output.platform_output.copied_text, "");
        assert!(view.lock().unwrap().arrived.is_none(), "and not kept");
        assert!(window.clipboard.arrived.is_none());
        assert!(window
            .clipboard
            .toast
            .as_ref()
            .is_some_and(|(text, _)| text.contains("waited too long")));
    }

    /// The clipboard and files questions are drawn only over video, so with
    /// no tile they must not make the app call anyone over.
    #[test]
    fn a_question_that_is_not_drawn_wants_no_attention() {
        let dir = tempfile::tempdir().unwrap();
        let store = openplay_crypto::pairing::PairedStore::new(dir.path().join("paired.json"));
        let prompt = openplay_abilities::clipboard::request_clipboard(
            &mut openplay_abilities::Abilities::new(store),
            "1",
            "Guest",
        )
        .unwrap()
        .id();
        let ctx = egui::Context::default();
        let view = SharedClipboardView::default();
        view.lock().unwrap().ask = Some(ClipboardAsk {
            via_internet: false,
            connection: id(1),
            sender_name: "Guest".into(),
            prompt,
        });
        let (net, _sent) = NetHandle::for_test(view);
        let window = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        assert!(!window.wants_attention());
    }
}
