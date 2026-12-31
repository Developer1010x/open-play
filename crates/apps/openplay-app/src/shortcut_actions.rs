//! The PC app's part of the shortcuts: which half of the window acts on each.
//!
//! None of them answers a cast request. On the Receive page the receiver itself
//! keeps every key away from an open question.

use openplay_ui::Action;

use super::{App, Page};

/// The page after `page`, in the order of the tabs.
fn next_page(page: Page) -> Page {
    match page {
        Page::Welcome => Page::Share,
        Page::Share => Page::Receive,
        Page::Receive => Page::RemoteView,
        Page::RemoteView => Page::Share,
    }
}

/// Who acts on an action.
#[derive(Debug, PartialEq, Eq)]
enum Part {
    Sender,
    /// The receiver, but only while its page is shown.
    ReceivePage,
    Window,
}

fn part(action: Action) -> Part {
    match action {
        Action::StartStopCast | Action::StopAllCasts | Action::ToggleSound => Part::Sender,
        // Only where the picture is: a plain letter key must not act on the
        // other pages.
        Action::Mute
        | Action::Fullscreen
        | Action::Stats
        | Action::Drawing
        | Action::Undo
        | Action::Clear
        | Action::NextSpotlight
        | Action::PreviousSpotlight => Part::ReceivePage,
        Action::SwitchPage
        | Action::ToggleReceiving
        // The shell does these two itself.
        | Action::Settings
        | Action::ShortcutList => Part::Window,
    }
}

impl App {
    /// Acts on the shortcuts pressed in this frame.
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // The receiver's own Esc works only on its page; elsewhere Esc still
        // leaves a fullscreen window, if there is no dialog for it to close.
        let (esc, fullscreen) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.viewport().fullscreen.unwrap_or(false),
            )
        });
        let dialog =
            self.shell.is_open() || (self.page == Page::Share && self.sender.dialog_is_open());
        if esc && fullscreen && !dialog && self.page != Page::Receive {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        // No shortcut acts on what lies under a program's question.
        let typing =
            (self.page == Page::Share && self.sender.wants_code()) || self.asks_local_send();
        for action in self.shell.actions(ctx, typing, false) {
            match part(action) {
                Part::Sender => {
                    // So that the person sees what they started.
                    self.page = Page::Share;
                    self.sender.act(action);
                }
                Part::ReceivePage if self.page == Page::Receive => {
                    self.act_on_receiver(ctx, action);
                }
                Part::ReceivePage => {}
                Part::Window => self.act_on_window(ctx, action),
            }
        }
    }

    fn act_on_receiver(&mut self, ctx: &egui::Context, action: Action) {
        if let Some(receiver) = &mut self.receiver {
            receiver.act(ctx, action);
        }
    }

    fn act_on_window(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::SwitchPage => self.page = next_page(self.page),
            Action::ToggleReceiving => {
                self.page = Page::Receive;
                if self.receiver.is_some() {
                    // Dropping it ends all sessions and removes the mDNS entry.
                    self.receiver = None;
                } else {
                    self.start_receiving(ctx);
                }
            }
            _ => {}
        }
    }

    /// The settings page and the opening animation, over the pages.
    pub(crate) fn show_shell(&mut self, ctx: &egui::Context) {
        let waiting = self.asks_something_else() || self.asks_local_send();
        let casting = self.sender.is_casting();
        let local_send = &mut self.local_send;
        self.shell
            .show_with(ctx, waiting, |ui| local_send.settings(ui, casting));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_goes_through_every_page_and_back() {
        let mut page = Page::Share;
        let mut seen = Vec::new();
        for _ in 0..3 {
            page = next_page(page);
            seen.push(page);
        }
        assert!(seen == [Page::Receive, Page::RemoteView, Page::Share]);
    }

    #[test]
    fn the_keys_for_the_picture_work_only_where_it_is_shown() {
        for action in [Action::Drawing, Action::Clear, Action::NextSpotlight] {
            assert_eq!(part(action), Part::ReceivePage);
        }
        assert_eq!(part(Action::Mute), Part::ReceivePage);
        assert_eq!(part(Action::Fullscreen), Part::ReceivePage);
        assert_eq!(part(Action::SwitchPage), Part::Window);
        assert_eq!(part(Action::StopAllCasts), Part::Sender);
    }
}
