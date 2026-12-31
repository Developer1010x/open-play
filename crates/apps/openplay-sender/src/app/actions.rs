//! What shortcuts, and the PC app's tray, do on the sharing side.
//!
//! None of it types or sends a code: a new device still needs the code box.

use openplay_ui::{Action, Shell};

use super::options::{self, Quality};
use super::SenderApp;

/// What "Start or stop casting" does now.
#[derive(Debug, PartialEq)]
enum StartStop {
    Start,
    /// Stop the cast at this place in the list.
    Stop(usize),
    /// It is not clear what is meant; this is why.
    Ask(&'static str),
}

/// `selected` is the receiver chosen in the list, `running` those cast to.
fn start_or_stop(selected: Option<&str>, running: &[&str]) -> StartStop {
    match (selected, running) {
        (Some(key), _) => match running.iter().position(|k| *k == key) {
            Some(index) => StartStop::Stop(index),
            None => StartStop::Start,
        },
        (None, []) => StartStop::Ask("Choose a screen first."),
        (None, [_]) => StartStop::Stop(0),
        (None, _) => StartStop::Ask("Choose the screen you want to stop sharing to."),
    }
}

impl SenderApp {
    /// Gives this window its own shortcuts, settings page and opening animation.
    /// For the sending-only program: the PC app has one of its own around both of
    /// its halves, and passes the actions on with [`SenderApp::act`].
    pub fn with_shell(mut self, shell: Shell) -> Self {
        self.shell = Some(shell);
        self
    }

    /// Does what a shortcut asks for. Actions of other windows do nothing.
    pub fn act(&mut self, action: Action) {
        match action {
            Action::StartStopCast => {
                let selected = self
                    .selected_key
                    .as_ref()
                    .and_then(|key| self.receivers.get(key));
                let running: Vec<&str> = self.casts.iter().map(|c| c.key.as_str()).collect();
                let key = selected.map(|r| r.key());
                match start_or_stop(key.as_deref(), &running) {
                    StartStop::Start => {
                        if let Some(receiver) = selected.cloned() {
                            self.start_cast(receiver);
                        }
                    }
                    StartStop::Stop(index) => self.stop_cast(index),
                    StartStop::Ask(why) => self.status = why.to_string(),
                }
            }
            Action::StopAllCasts => self.stop_all_casts(),
            Action::ToggleSound => {
                self.set_shares_sound(!self.share_audio);
                self.status = if !openplay_pipeline::system_audio_supported() {
                    options::NO_SOUND_HERE
                } else if self.share_audio {
                    "The next time you share, the sound goes too."
                } else {
                    "The next time you share, the sound stays here."
                }
                .to_string();
            }
            _ => {}
        }
    }

    /// The running casts as `(key, name)`, for the tray. A session for
    /// files only is not one: nothing of the screen is shared in it.
    pub fn running_casts(&self) -> Vec<(String, String)> {
        self.casts
            .iter()
            .filter(|c| !c.files_only)
            .map(|c| (c.key.clone(), c.name.clone()))
            .collect()
    }

    /// Stops the cast to the receiver `key`. Nothing happens if it is over.
    pub fn stop_cast_to(&mut self, key: &str) {
        if let Some(index) = self.casts.iter().position(|c| c.key == key) {
            self.stop_cast(index);
        }
    }

    pub fn stop_all_casts(&mut self) {
        for index in 0..self.casts.len() {
            self.stop_cast(index);
        }
    }

    /// Whether a receiver's code must be typed here now.
    pub fn wants_code(&self) -> bool {
        self.casts.iter().any(|c| c.control.wants_code())
    }

    /// The quality presets by name, and which one the next cast uses. A running
    /// cast keeps the one it was started with.
    pub fn quality_choices(&self) -> Vec<(&'static str, bool)> {
        Quality::ALL
            .iter()
            .map(|q| (q.label(), *q == self.quality))
            .collect()
    }

    /// Chooses the preset at `index` of [`SenderApp::quality_choices`].
    pub fn choose_quality(&mut self, index: usize) {
        if let Some(quality) = Quality::ALL.get(index) {
            self.quality = *quality;
        }
    }

    /// Whether the next cast shares the computer's sound.
    pub fn shares_sound(&self) -> bool {
        self.share_audio
    }

    /// Sets whether the next cast shares the computer's sound. Stays off
    /// where the sound cannot be captured, whoever asks (the window, a
    /// keyboard shortcut or the status icon's menu).
    pub fn set_shares_sound(&mut self, share: bool) {
        self.share_audio = share && openplay_pipeline::system_audio_supported();
    }

    /// Whether notifications are paused while casting.
    pub fn pauses_notifications(&self) -> bool {
        self.config.do_not_disturb_while_casting
    }

    /// Takes effect at once, also during a cast.
    pub fn set_pauses_notifications(&mut self, pause: bool) {
        self.config.do_not_disturb_while_casting = pause;
    }

    /// Whether "Not listed?" is open.
    pub fn dialog_is_open(&self) -> bool {
        self.show_add || self.reach.is_open()
    }

    /// The shortcuts of this window's own shell.
    pub(super) fn shell_actions(&mut self, ctx: &egui::Context) {
        let typing = self.wants_code();
        let Some(shell) = &mut self.shell else { return };
        for action in shell.actions(ctx, typing, false) {
            self.act(action);
        }
    }

    /// The settings page and the opening animation, over everything else.
    pub(super) fn show_shell(&mut self, ctx: &egui::Context) {
        let waiting = self.wants_code() || self.link_waits();
        if let Some(shell) = &mut self.shell {
            shell.show(ctx, waiting);
        }
    }

    /// The "More" menu of the sending-only program.
    pub(super) fn more_menu(&mut self, ui: &mut egui::Ui) {
        if let Some(shell) = &mut self.shell {
            ui.menu_button("More", |ui| shell.menu_items(ui));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_or_stop_does_only_what_is_clear() {
        assert_eq!(start_or_stop(Some("a"), &[]), StartStop::Start);
        assert_eq!(start_or_stop(Some("a"), &["b"]), StartStop::Start);
        assert_eq!(start_or_stop(Some("a"), &["b", "a"]), StartStop::Stop(1));
        assert_eq!(start_or_stop(None, &["b"]), StartStop::Stop(0));
        assert!(matches!(start_or_stop(None, &[]), StartStop::Ask(_)));
        assert!(matches!(
            start_or_stop(None, &["a", "b"]),
            StartStop::Ask(_)
        ));
    }
}
