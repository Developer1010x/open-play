//! "Receive from iPhone, iPad or Mac (OpenPlay's own receiver, beta)": the
//! switch, the Allow prompt and code of an Apple device, and its picture.
//! See `crate::airplay_rx`. Off at every start; the UxPlay switch stays the
//! default until an iPhone has been tried with this one, and only one of the
//! two can be on.

use std::sync::Arc;
use std::time::Instant;

use egui::RichText;
use openplay_ui::{self as theme, Mark};
use tracing::{info, warn};

use super::page::{answer_size, answers, device_name, panel_width, sized};
use super::ReceiverWindow;
use crate::airplay_rx::{
    remembered_store, AppleAsk, AppleReceiver, AppleScreen, AppleView, OpenPlaySide, Options,
};
use crate::net::NetHandle;

/// Shown on the prompt: an iPhone sends its name only after pairing.
const NEW_DEVICE: &str = "An iPhone, iPad or Mac";
/// Shown when no decoder here takes the device's stream.
const UNDECODABLE: &str =
    "This device's picture can't be shown on this computer. Press Stop, then try another device.";

pub(super) struct AppleRxPanel {
    screen: AppleScreen,
    openplay: Option<OpenPlaySide>,
    running: Option<AppleReceiver>,
    error: Option<String>,
    /// Shown as on, with nothing listening: for tests and the picture example.
    #[cfg(any(test, feature = "probe"))]
    pub(super) shown_on: bool,
    texture: Option<egui::TextureHandle>,
    sequence: u64,
    image: Option<Arc<egui::ColorImage>>,
}

impl AppleRxPanel {
    pub(super) fn new(net: Option<&NetHandle>) -> Self {
        Self {
            screen: net.map(NetHandle::apple_screen).unwrap_or_default(),
            openplay: net.map(NetHandle::openplay_side),
            running: None,
            error: None,
            #[cfg(any(test, feature = "probe"))]
            shown_on: false,
            texture: None,
            sequence: 0,
            image: None,
        }
    }

    pub(super) fn is_on(&self) -> bool {
        #[cfg(any(test, feature = "probe"))]
        if self.shown_on {
            return true;
        }
        self.running.is_some()
    }

    /// Whether the last try to receive failed. What happened is in [`Self::ui`].
    pub(super) fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    /// For the waiting page while "More" is closed: this is on, and how an
    /// Apple device comes in.
    pub(super) fn state_ui(&self, ui: &mut egui::Ui, name: &str) {
        if self.is_on() {
            ui.label(format!(
                "iPhone, iPad and Mac: open Control Centre there, then Screen Mirroring, \
                 and pick \"{name}\"."
            ));
        }
    }

    #[cfg(any(test, feature = "probe"))]
    pub(super) fn screen(&self) -> &AppleScreen {
        &self.screen
    }

    #[cfg(any(test, feature = "probe"))]
    pub(super) fn fail_for_test(&mut self, error: &str) {
        self.error = Some(error.to_string());
    }

    pub(super) fn view(&self) -> AppleView {
        self.screen.view()
    }

    fn start(&mut self, name: &str) {
        let data_dir = openplay_common::data_dir();
        let started = AppleReceiver::start(
            Options {
                name,
                data_dir: &data_dir,
                bind: None,
                advertise: true,
            },
            self.screen.clone(),
            self.openplay.clone(),
        );
        match started {
            Ok(r) => {
                self.running = Some(r);
                self.error = None;
            }
            Err(e) => {
                warn!("Could not start the AirPlay receiver: {e:#}");
                self.error = Some(format!("Could not start: {e:#}"));
            }
        }
    }

    /// Ends the cast or the code on screen: the receiver starts again, so
    /// every connection of the device is closed.
    fn stop_cast(&mut self, name: &str) {
        info!("Stopping the Apple device's cast");
        self.running = None;
        self.start(name);
    }

    /// The switch, on the waiting page. `uxplay_on`: the other receiver is
    /// on, so this one cannot be.
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, name: &str, uxplay_on: bool) {
        let mut on = self.is_on();
        let switch = ui.add_enabled(
            !uxplay_on,
            egui::Checkbox::new(
                &mut on,
                "Receive from iPhone, iPad or Mac with OpenPlay's own receiver (beta)",
            ),
        );
        if switch.changed() {
            if on {
                self.start(name);
            } else {
                self.running = None;
            }
        }
        let small = |t: &str| RichText::new(t.to_string()).small().color(theme::MUTED);
        if uxplay_on {
            ui.label(small("Turn the UxPlay receiver off to use this one."));
        }
        if self.is_on() {
            // Without one only where nothing listens, in tests and pictures.
            let running = self.running.as_ref();
            let port = running.map_or(crate::airplay_rx::PORT, |r| r.addr.port());
            ui.label(small(&format!(
                "On the iPhone: Control Centre, Screen Mirroring, \"{name}\". You press Allow \
                 here, then type the 4-digit code shown here on the device. Never tried with \
                 a real iPhone yet. Anyone on this network can reach port {port} while this is on."
            )));
            let store = remembered_store(&openplay_common::data_dir());
            let count = store.count();
            if count > 0
                && ui
                    .button(format!("Forget remembered Apple devices ({count})"))
                    .clicked()
            {
                if let Err(e) = store.forget_all() {
                    warn!("Could not forget the remembered Apple devices: {e}");
                }
            }
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).small().color(theme::WARNING));
        }
    }

    /// Uploads the newest decoded frame, if it is new.
    fn refresh(&mut self, ctx: &egui::Context) {
        let frame = {
            let mut slot = self.screen.frame.lock().unwrap_or_else(|e| e.into_inner());
            if slot.sequence == self.sequence {
                None
            } else {
                self.sequence = slot.sequence;
                // `None` after a cast ended: the old picture goes.
                Some(slot.frame.take())
            }
        };
        match frame {
            Some(Some(f)) => {
                let image = super::video::fill_image(
                    &mut self.image,
                    [f.width as usize, f.height as usize],
                    &f.rgba,
                );
                match &mut self.texture {
                    Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        self.texture = Some(ctx.load_texture(
                            "apple-video",
                            image,
                            egui::TextureOptions::LINEAR,
                        ))
                    }
                }
            }
            Some(None) => self.texture = None,
            None => {}
        }
    }
}

impl ReceiverWindow {
    /// Allow or Deny for an Apple device. As for OpenPlay senders, nothing
    /// happens by default and no timeout accepts.
    pub(super) fn apple_consent(&mut self, ui: &mut egui::Ui, ask: &AppleAsk) {
        ui.label(
            RichText::new("Allow this device to cast?")
                .size(sized(ui, 24.0))
                .strong(),
        );
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                let name = ask.remembered_name.as_deref().unwrap_or(NEW_DEVICE);
                device_name(ui, name, 26.0);
                let note = if ask.remembered_name.is_some() {
                    "Remembered from an earlier code. The name was chosen by the device."
                } else {
                    "A new device: a code follows. Allow only if someone here is casting."
                };
                ui.label(RichText::new(note).small().color(theme::MUTED));
                ui.label(
                    RichText::new(format!("From {}", ask.peer))
                        .small()
                        .color(theme::MUTED),
                );
            });
        });
        let armed = self.questions.armed(Instant::now());
        answers(ui, |ui| {
            ui.horizontal_top(|ui| {
                let button = answer_size(ui);
                ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
                if theme::marked_button(ui, Mark::Check, "Allow", theme::SUCCESS, button, armed)
                    .clicked()
                {
                    self.apple_rx.screen.decide(ask.id, true);
                }
                ui.add_space(8.0);
                if theme::marked_button(ui, Mark::Cross, "Deny", theme::DANGER, button, armed)
                    .clicked()
                {
                    self.apple_rx.screen.decide(ask.id, false);
                }
            })
        });
    }

    pub(super) fn apple_code(&mut self, ui: &mut egui::Ui, id: u64, code: &str) {
        ui.label(RichText::new("Type this code on the iPhone, iPad or Mac").size(sized(ui, 20.0)));
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                let size = sized(ui, 68.0);
                ui.label(RichText::new(code).monospace().size(size).strong());
            });
        });
        let cancel = answers(ui, |ui| {
            ui.add_sized(answer_size(ui), egui::Button::new("Cancel"))
        });
        theme::refusal(&cancel);
        if cancel.clicked() {
            self.refuse_apple(id);
        }
    }

    /// Deny, Esc or Cancel on an Apple question. Deny on the prompt ends the
    /// attempt in the crate. The crate has no call to end an attempt once
    /// the code is shown, so Cancel starts the receiver again: that closes
    /// the device's connections and the code with them.
    pub(super) fn refuse_apple(&mut self, id: u64) {
        let view = self.apple_rx.view();
        if view.ask.is_some_and(|a| a.id == id) {
            self.apple_rx.screen.decide(id, false);
        } else if view.code.is_some_and(|(c, _)| c == id) {
            let name = self.config.display_name.clone();
            self.apple_rx.stop_cast(&name);
        }
    }

    /// The Apple device's picture, fitted to the window, with Stop.
    pub(super) fn apple_video_page(&mut self, ui: &mut egui::Ui, name: &str) {
        let ctx = ui.ctx().clone();
        self.apple_rx.refresh(&ctx);
        let rect = ui.max_rect();
        match &self.apple_rx.texture {
            Some(t) => {
                let size = t.size_vec2();
                let scale = (rect.width() / size.x).min(rect.height() / size.y);
                let shown = egui::Rect::from_center_size(rect.center(), size * scale);
                ui.painter().image(
                    t.id(),
                    shown,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
            None => {
                let text = if self.apple_rx.view().undecodable {
                    RichText::new(UNDECODABLE).color(theme::WARNING)
                } else {
                    RichText::new(format!("Waiting for the picture from {name}..."))
                        .color(theme::MUTED)
                };
                let inner = egui::UiBuilder::new().max_rect(rect.shrink(16.0));
                ui.allocate_new_ui(inner, |ui| {
                    ui.centered_and_justified(|ui| ui.label(text));
                });
            }
        }
        let mut stop = false;
        super::overlay(
            &ctx,
            "apple-video-bar",
            egui::Align2::RIGHT_TOP,
            [-12.0, 12.0],
            |ui| {
                // Stop first and the name in what is left, so that a long name
                // cannot push either out of the window.
                ui.set_max_width(panel_width(&ctx, 600.0));
                ui.horizontal(|ui| {
                    stop = ui.button("Stop").clicked();
                    let name = RichText::new(name).color(egui::Color32::WHITE);
                    ui.add(egui::Label::new(name).truncate());
                });
            },
        );
        if stop {
            let display_name = self.config.display_name.clone();
            self.apple_rx.stop_cast(&display_name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::question::Question;
    use openplay_common::AppConfig;

    fn texts(ctx: &egui::Context, w: &mut ReceiverWindow) -> Vec<String> {
        let out = ctx.run(egui::RawInput::default(), |ctx| w.draw(ctx));
        let mut found = Vec::new();
        for shape in out.shapes {
            if let egui::epaint::Shape::Text(t) = shape.shape {
                found.push(t.galley.text().to_string());
            }
        }
        found
    }

    #[test]
    fn an_apple_prompt_is_drawn_asks_for_attention_and_esc_is_deny() {
        let ctx = egui::Context::default();
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), None, false);
        assert!(!w.wants_attention());
        let mut reply = w.apple_rx.screen.ask_for_test(5);
        assert!(w.wants_attention());
        let shown = texts(&ctx, &mut w);
        assert!(shown.iter().any(|t| t == NEW_DEVICE), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Allow this device to cast?"));
        // Another prompt's refusal goes nowhere; its own is Deny.
        w.refuse(Question::AppleCast(4));
        assert!(reply.try_recv().is_err());
        assert!(w.wants_attention());
        w.refuse(Question::AppleCast(5));
        assert_eq!(reply.try_recv(), Ok(false));
        assert!(!w.wants_attention());
    }

    /// A stream no decoder takes says so, instead of waiting for ever.
    #[test]
    fn an_undecodable_picture_says_so() {
        let ctx = egui::Context::default();
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), None, false);
        w.apple_rx.screen.set_casting_for_test(Some("Phone"));
        let shown = texts(&ctx, &mut w);
        assert!(!shown.iter().any(|t| t == UNDECODABLE), "{shown:?}");
        w.apple_rx.screen.set_undecodable_for_test();
        let shown = texts(&ctx, &mut w);
        assert!(shown.iter().any(|t| t == UNDECODABLE), "{shown:?}");
    }
}
