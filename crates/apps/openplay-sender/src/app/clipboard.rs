//! Shared Clipboard in the sender's window: "Share clipboard" on a live
//! OpenPlay cast, then "Send clipboard", and text from the receiver being
//! put on the clipboard.
//!
//! The clipboard is read only in the moment after "Send clipboard" is
//! pressed, never in the background: at once on macOS and Windows, and on
//! Linux with the same request as Ctrl+V, whose text comes some frames later. That gives the text only; a mark a password manager may have put on
//! a copy is not visible here.

use std::time::{Duration, Instant};

use egui::RichText;
use openplay_ui as theme;

use super::{errors, SenderApp};
use crate::control::{CastControl, ClipboardShare};

/// How long the window waits for the system to hand over the clipboard.
const PASTE_WAIT: Duration = Duration::from_secs(2);

const NOT_READ: &str = "The clipboard could not be read, or has no text.";

impl SenderApp {
    /// Puts text that arrived from a receiver on the system clipboard, and
    /// remembers to say so. The combined app calls this on every page, so the
    /// text does not wait for the sharing page to be opened; it still waits
    /// for the window's next frame, and a hidden window may have none until
    /// it is shown. At most one text is written per frame, across both sides
    /// of the combined app; another waits for the next frame.
    pub fn take_arrived_clipboard(&mut self, ctx: &egui::Context) {
        let casts = self.casts.iter().map(|c| (c.name.as_str(), &c.control));
        if let Some(notice) = put_arrived(ctx, casts) {
            self.clipboard_arrived = Some(notice);
        }
    }

    /// Hands a paste that "Send clipboard" asked for to the cast that asked.
    /// Once a frame, on the sharing page.
    pub(super) fn send_pasted_clipboard(&mut self, ctx: &egui::Context) {
        // A paste that arrived this frame. It is ours to send only if a cast
        // asked for it by "Send clipboard".
        let pasted = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        hand_over_paste(self.casts.iter().map(|c| &c.control), pasted);
    }

    /// "Text from X was put on the clipboard", below the casts and not on the
    /// cast's own card, which goes away when the receiver ends the cast.
    pub(super) fn clipboard_arrived_line(&mut self, ui: &mut egui::Ui) {
        let now = Instant::now();
        self.clipboard_arrived.take_if(|notice| notice.is_over(now));
        if let Some(notice) = &mut self.clipboard_arrived {
            notice.show(ui, now);
        }
    }
}

/// Puts one waiting text on the system clipboard, if nothing was put there
/// in this frame yet. Texts of other casts wait for a later frame. Gives
/// what to tell the person. The system does not say whether the write
/// worked, so the notice says only that it was done.
fn put_arrived<'a>(
    ctx: &egui::Context,
    mut casts: impl Iterator<Item = (&'a str, &'a CastControl)>,
) -> Option<theme::Notice> {
    if !theme::clipboard_free(ctx) {
        return None;
    }
    let (name, text) =
        casts.find_map(|(name, control)| Some((name, control.take_clipboard_arrived()?)))?;
    theme::copy_text(ctx, text.clone());
    Some(theme::Notice::new(theme::clipboard_arrival_text(
        name, &text,
    )))
}

/// Gives `pasted` to the cast that waits for it, if its time is not up. A
/// paste that comes later is a Ctrl+V, not the answer to "Send clipboard".
fn hand_over_paste<'a>(
    controls: impl Iterator<Item = &'a CastControl>,
    mut pasted: Option<String>,
) {
    for control in controls {
        let Some(since) = control.clipboard_read_since() else {
            continue;
        };
        if since.elapsed() >= PASTE_WAIT {
            control.end_clipboard_read();
            control.set_clipboard_note(NOT_READ.to_string());
        } else if let Some(text) = pasted.take() {
            control.end_clipboard_read();
            control.send_clipboard(text);
        }
    }
}

/// Said when the cast goes through a relay: clipboard text then crosses the
/// internet, not only this network.
fn internet_warning(ui: &mut egui::Ui, control: &CastControl) {
    if control.via_internet() {
        ui.label(
            RichText::new(
                "This cast goes through a relay over the internet. Clipboard text \
                 crosses the internet.",
            )
            .small()
            .color(theme::WARNING),
        );
    }
}

/// The clipboard line of one cast card. `reading` says that a cast, this one
/// or another, waits for the clipboard's text: only one may at a time, since a
/// paste does not say which button asked for it.
pub(super) fn clipboard_row(ui: &mut egui::Ui, control: &CastControl, reading: bool) {
    let status = control.clipboard();
    if !control.files_possible() && status == ClipboardShare::Off {
        return;
    }
    match &status {
        ClipboardShare::Off | ClipboardShare::NotShared(_) => {
            ui.horizontal_wrapped(|ui| {
                if control.files_possible() && ui.button("Share clipboard").clicked() {
                    control.start_clipboard();
                }
                if let ClipboardShare::NotShared(why) = &status {
                    ui.label(
                        RichText::new(errors::line(why))
                            .small()
                            .color(theme::WARNING),
                    );
                }
            });
            if control.files_possible() {
                ui.label(
                    RichText::new("Text the other screen sends will replace what is copied here.")
                        .small()
                        .color(theme::MUTED),
                );
                internet_warning(ui, control);
            }
        }
        ClipboardShare::Asking => {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Press Allow on the other screen, for the clipboard...")
                        .small()
                        .color(theme::MUTED),
                );
                if ui.button("Cancel").clicked() {
                    control.stop_clipboard();
                }
            });
        }
        ClipboardShare::On => {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Clipboard shared")
                        .small()
                        .color(theme::SUCCESS),
                );
                if ui
                    .scope(|ui| theme::small_button(ui, "Send clipboard", !reading))
                    .inner
                    .clicked()
                {
                    match theme::request_copied_text(ui.ctx()) {
                        theme::CopiedText::Text(text) => control.send_clipboard(text),
                        theme::CopiedText::Nothing => {
                            control.set_clipboard_note(NOT_READ.to_string());
                        }
                        theme::CopiedText::Later => control.begin_clipboard_read(),
                    }
                }
                let stop = ui.button("Stop");
                theme::say_as(&stop, "Stop sharing the clipboard");
                if stop.clicked() {
                    control.stop_clipboard();
                }
            });
            ui.label(
                RichText::new("Sends whatever is copied now, including passwords.")
                    .small()
                    .color(theme::WARNING),
            );
            internet_warning(ui, control);
        }
    }
    if let Some(note) = control.clipboard_note() {
        let text = if note.starts_with("Sending") {
            "Sending the clipboard to the other screen.".to_string()
        } else {
            errors::line(&note)
        };
        ui.label(RichText::new(text).small().color(theme::MUTED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> CastControl {
        let control = CastControl::new(None);
        control.set_files_possible(true);
        control.set_clipboard(ClipboardShare::On);
        control
    }

    /// Draws the row once and gives its texts with their places.
    fn row(
        ctx: &egui::Context,
        control: &CastControl,
        reading: bool,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| clipboard_row(ui, control, reading));
        });
        let texts = output.shapes.iter().filter_map(|clipped| {
            let egui::Shape::Text(t) = &clipped.shape else {
                return None;
            };
            Some((t.galley.text().to_string(), t.pos))
        });
        texts.collect()
    }

    fn click_send(ctx: &egui::Context, control: &CastControl, reading: bool) {
        let texts = row(ctx, control, reading, vec![]);
        let (_, at) = texts.iter().find(|(t, _)| t == "Send clipboard").unwrap();
        let at = *at + egui::vec2(4.0, 4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        row(ctx, control, reading, vec![egui::Event::PointerMoved(at)]);
        row(ctx, control, reading, vec![button(true)]);
        row(ctx, control, reading, vec![button(false)]);
    }

    #[test]
    fn only_one_cast_waits_for_the_clipboard_at_a_time() {
        let ctx = egui::Context::default();
        let control = shared();
        click_send(&ctx, &control, true);
        assert_eq!(control.clipboard_read_since(), None, "another cast waits");
        click_send(&ctx, &control, false);
        assert!(control.clipboard_read_since().is_some());
    }

    /// Where the system can be read at once, nothing waits for a later frame:
    /// a hidden window on macOS may have none for seconds (#240).
    #[test]
    fn a_clipboard_that_can_be_read_at_once_is_sent_by_the_click() {
        let (ctx, control) = (egui::Context::default(), shared());
        theme::set_clipboard_reader(&ctx, || Some("copied".into()));
        click_send(&ctx, &control, false);
        assert_eq!(control.take_clipboard_to_send().as_deref(), Some("copied"));
        assert_eq!(control.clipboard_read_since(), None);

        theme::set_clipboard_reader(&ctx, || None);
        click_send(&ctx, &control, false);
        assert_eq!(control.take_clipboard_to_send(), None);
        assert_eq!(control.clipboard_note().as_deref(), Some(NOT_READ));
    }

    #[test]
    fn a_paste_goes_to_the_cast_that_asked_and_not_after_the_time_limit() {
        let (first, second) = (shared(), shared());
        let casts = || [&first, &second].into_iter();

        second.begin_clipboard_read();
        hand_over_paste(casts(), Some("copied".into()));
        assert_eq!(first.take_clipboard_to_send(), None);
        assert_eq!(second.take_clipboard_to_send().as_deref(), Some("copied"));
        hand_over_paste(casts(), Some("a plain Ctrl+V".into()));
        assert_eq!(second.take_clipboard_to_send(), None);

        // The first one's time is up, unseen (another page was open).
        first.begin_clipboard_read();
        std::thread::sleep(PASTE_WAIT + Duration::from_millis(50));
        hand_over_paste(casts(), Some("later".into()));
        assert_eq!(first.take_clipboard_to_send(), None);
        assert_eq!(first.clipboard_read_since(), None);
        assert!(first.clipboard_note().is_some());
    }

    /// The notice is not one of the card's sentences, which replace each other.
    #[test]
    fn text_that_arrives_is_copied_and_has_a_notice_of_its_own() {
        let control = shared();
        control.set_clipboard_note("Sending the clipboard to the receiver.".into());
        control.set_clipboard_arrived("from the board".into());
        let mut notice = None;
        let output = egui::Context::default().run(egui::RawInput::default(), |ctx| {
            notice = put_arrived(ctx, [("Board", &control)].into_iter()).or(notice.take());
        });
        assert_eq!(output.platform_output.copied_text, "from the board");
        assert!(notice.is_some());
        assert_eq!(
            control.clipboard_note().as_deref(),
            Some("Sending the clipboard to the receiver.")
        );
    }

    /// A window without focus is not written to where the system drops such
    /// a write and says nothing: the text waits, and no notice claims it was
    /// copied. On macOS the write is taken, so the text does not wait (#239).
    #[test]
    fn text_waits_for_focus_only_where_the_system_needs_it() {
        let control = shared();
        control.set_clipboard_arrived("from the board".into());
        let ctx = egui::Context::default();
        let frame = |focused: bool| {
            let mut notice = None;
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                notice = put_arrived(ctx, [("Board", &control)].into_iter());
            });
            (output.platform_output.copied_text, notice.is_some())
        };
        if theme::CLIPBOARD_WRITE_NEEDS_FOCUS {
            assert_eq!(frame(false), (String::new(), false));
            assert_eq!(frame(true), ("from the board".to_string(), true));
        } else {
            assert_eq!(frame(false), ("from the board".to_string(), true));
        }
    }

    /// Two receivers' texts in one frame, or one written by the receiving
    /// side of the combined app: one write per frame, nothing is dropped.
    #[test]
    fn one_text_per_frame_and_the_others_wait() {
        let (board, tv) = (shared(), shared());
        board.set_clipboard_arrived("from the board".into());
        tv.set_clipboard_arrived("from the tv".into());
        let ctx = egui::Context::default();
        let frame = |other_side: bool| {
            let mut notice = None;
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                if other_side {
                    theme::copy_text(ctx, "from the other side".into());
                }
                notice = put_arrived(ctx, [("Board", &board), ("TV", &tv)].into_iter());
            });
            (output.platform_output.copied_text, notice.is_some())
        };
        assert_eq!(frame(true), ("from the other side".to_string(), false));
        assert_eq!(frame(false), ("from the board".to_string(), true));
        assert_eq!(frame(false), ("from the tv".to_string(), true));
        assert_eq!(frame(false), (String::new(), false));
    }

    #[test]
    fn the_person_is_told_what_send_sends_and_what_arriving_text_does() {
        let has = |control: &CastControl, words: &str| {
            row(&egui::Context::default(), control, false, vec![])
                .iter()
                .any(|(text, _)| text.contains(words))
        };
        let control = shared();
        assert!(has(&control, "including passwords"));
        control.set_clipboard(ClipboardShare::Off);
        assert!(has(&control, "will replace what is copied here"));
    }
}
