//! The running casts in the sender's window: the box for the receiver's code,
//! one card per cast, and the bar with the main button.
use std::time::Duration;

use egui::{RichText, Vec2};
use openplay_ui as theme;

use super::casts::why_not;
use super::{errors, Cast, SenderApp};
use crate::control::CastStats;
use crate::receiver_list::{DiscoveredReceiver, Protocol};

/// What the bar with the main button has: the code's buttons, Share, Stop.
type BarKind = (bool, bool, bool);

/// The kind of the bar, and since when it is so in the window's own time. When a
/// cast ends by itself, Share comes to where Stop was: for a moment a press there
/// does nothing, as with a new question.
#[derive(Default)]
pub(super) struct Bar(Option<(BarKind, f64)>);

impl Bar {
    /// Whether Share and Stop work yet, now that the bar is of this `kind`.
    fn armed(&mut self, ctx: &egui::Context, kind: BarKind) -> bool {
        let now = ctx.input(|i| i.time);
        let since = match self.0 {
            // Nothing was there before that a press could be meant for.
            None => f64::NEG_INFINITY,
            Some((before, since)) if before == kind => since,
            Some(_) => now,
        };
        self.0 = Some((kind, since));
        let armed = now - since >= theme::ARM_AFTER.as_secs_f64();
        if !armed {
            ctx.request_repaint_after(theme::ARM_AFTER);
        }
        armed
    }
}

impl SenderApp {
    /// Input box for the code shown on the receiver of cast `index`. The `first` one
    /// has its Connect button in the bar below, always in sight.
    pub(super) fn code_entry(&mut self, ui: &mut egui::Ui, index: usize, first: bool) {
        let cast = &mut self.casts[index];
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                let title = format!("Type the code shown on {}", cast.name);
                let title = ui.label(RichText::new(title).size(18.0).strong());
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut cast.code_input)
                            .id_salt(&cast.key)
                            .font(egui::FontId::monospace(30.0))
                            .char_limit(CODE_DIGITS)
                            .desired_width(150.0)
                            .min_size(Vec2::new(0.0, theme::TOUCH_TARGET))
                            .horizontal_align(egui::Align::Center),
                    )
                    .labelled_by(title.id);
                cast.code_input.retain(|c| c.is_ascii_digit());
                // Enter takes the focus away, so check for that and not for focus.
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // No keyboard on a tablet: a number pad types the same digits.
                if theme::touch_mode(ui.ctx()) {
                    // The pad does not centre itself, being a grid.
                    let side = (ui.available_width() - PAD_WIDTH).max(0.0) / 2.0;
                    ui.horizontal(|ui| {
                        ui.add_space(side);
                        ui.vertical(|ui| {
                            theme::digit_pad(ui, &mut cast.code_input, CODE_DIGITS);
                        });
                    });
                }
                let clicked = !first && {
                    let connect = theme::touch_size(ui, Vec2::new(150.0, 36.0));
                    connect_button(ui, &cast.code_input, connect)
                };
                if clicked || entered {
                    cast.send_code();
                } else if first && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
            });
        });
    }

    /// The running casts. With several, each has its own Stop button; a single one
    /// is stopped by the large button in the bar below.
    pub(super) fn active_casts(&mut self, ui: &mut egui::Ui) {
        let mut stop = None;
        let several = self.casts.len() > 1;
        let reading = self
            .casts
            .iter()
            .any(|cast| cast.control.clipboard_read_since().is_some());
        // Said already by its box for the code, with Cancel in the bar below.
        let asking = self.casts.iter().position(|c| c.control.wants_code());
        for (index, cast) in self.casts.iter().enumerate() {
            if Some(index) == asking {
                continue;
            }
            theme::card(ui, |ui| {
                let (heading, state) = errors::live(&cast.control, cast.files_only, &cast.status);
                let heading = format!("{heading} {}", cast.name);
                ui.label(RichText::new(heading).size(18.0).strong());
                ui.label(state);
                if let Some(left) = cast.control.time_left() {
                    let left = format!("Stops by itself in {}", clock(left));
                    ui.label(RichText::new(left).color(theme::WARNING));
                }
                if several {
                    let size = Vec2::new(110.0, theme::TOUCH_TARGET);
                    let stops = theme::marked_button(
                        ui,
                        theme::Mark::Stop,
                        "Stop",
                        theme::DANGER,
                        size,
                        true,
                    );
                    theme::say_as(&stops, &format!("Stop sharing to {}", cast.name));
                    if stops.clicked() {
                        stop = Some(index);
                    }
                }
                if !cast.files_only {
                    super::files::files_row(ui, &cast.control, self.tokio_rt.handle());
                    super::clipboard::clipboard_row(ui, &cast.control, reading);
                    ui.push_id(("pick-up", &cast.key), |ui| {
                        super::link::link_row(ui, &cast.control, self.controlled);
                    });
                } else if cast.control.files_possible() && !cast.control.files_queued() {
                    // Till the receiver has let us in, the line above says
                    // what is waited for. Nothing but files in this session.
                    super::files::files_row(ui, &cast.control, self.tokio_rt.handle());
                }
                egui::CollapsingHeader::new("Details")
                    .id_salt(("details", &cast.key))
                    .show(ui, |ui| {
                        let raw = theme::for_details(&cast.status);
                        ui.label(RichText::new(raw).small().color(theme::MUTED));
                        if let Some(stats) = cast.control.stats() {
                            stats_rows(ui, &cast.key, &stats);
                        }
                    });
            });
        }
        if let Some(index) = stop {
            self.stop_cast(index);
        }
    }

    /// Bottom bar with the main button: Connect while a code is wanted, else Share,
    /// and Stop while something is shared.
    pub(super) fn footer(&mut self, ui: &mut egui::Ui) {
        let full_width = Vec2::new(ui.available_width(), theme::TOUCH_TARGET);
        self.clipboard_arrived_line(ui);
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        let code = self.casts.iter().position(|c| c.control.wants_code());
        let selected = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key))
            .cloned();
        let already = selected
            .as_ref()
            .is_some_and(|r| self.casts.iter().any(|c| c.key == r.key()));
        // While sharing, Stop is the main thing unless another screen was chosen.
        let share = self.casts.is_empty() || (selected.is_some() && !already);
        let kind = (code.is_some(), share, !self.casts.is_empty());
        let armed = self.bar.armed(ui.ctx(), kind);
        if let Some(index) = code {
            self.code_buttons(ui, index, full_width);
            return;
        }
        if share {
            self.share_button(ui, selected, full_width, armed);
        }
        // A session for files only is not a cast.
        let casting = self.casts.iter().filter(|c| !c.files_only).count();
        let stop_all = match (self.casts.len(), casting) {
            (0, _) => return,
            (_, 0) => "Stop sending files",
            (1, _) => "Stop sharing",
            _ => "Stop all",
        };
        if theme::marked_button(
            ui,
            theme::Mark::Stop,
            stop_all,
            theme::DANGER,
            full_width,
            armed,
        )
        .clicked()
        {
            self.stop_all_casts();
        }
    }

    fn share_button(
        &mut self,
        ui: &mut egui::Ui,
        selected: Option<DiscoveredReceiver>,
        size: Vec2,
        armed: bool,
    ) {
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        // Why it cannot start is said in a line of its own, readable, and not
        // in the greyed out button.
        let why = selected
            .as_ref()
            .and_then(|r| why_not(&active, &r.key(), r.protocol()));
        if let Some(why) = why {
            ui.label(why);
        }
        let text = match &selected {
            None => "Choose a screen above".to_string(),
            Some(receiver) => {
                let key = receiver.key();
                // The name as the list shows it, with its number if it has one.
                let choices = self.receiver_choices();
                let name = choices.iter().find(|(k, _)| *k == key);
                let name = name.map_or(receiver.display_name(), |(_, label)| label);
                theme::button_text(ui, "Share to ", name, size.x)
            }
        };
        let ready = armed && selected.is_some() && why.is_none();
        let button =
            theme::marked_button(ui, theme::Mark::Play, &text, theme::SUCCESS, size, ready);
        if armed && std::mem::take(&mut self.focus_main) && ready {
            button.request_focus();
        }
        if button.clicked() {
            if let Some(receiver) = selected {
                self.start_cast(receiver);
            }
        }
    }

    /// Connect and Cancel for the code of cast `index`.
    fn code_buttons(&mut self, ui: &mut egui::Ui, index: usize, size: Vec2) {
        let cancel = Vec2::new(110.0, size.y);
        let connect = Vec2::new(size.x - cancel.x - ui.spacing().item_spacing.x, size.y);
        ui.horizontal(|ui| {
            if connect_button(ui, &self.casts[index].code_input, connect) {
                self.casts[index].send_code();
            }
            let filled = theme::OUTLINE;
            if theme::primary_button(ui, "Cancel", filled, cancel, true).clicked() {
                self.stop_cast(index);
            }
        });
    }
}

impl Cast {
    /// Hands the typed code over, if all of it is there.
    fn send_code(&mut self) {
        if self.code_input.len() == CODE_DIGITS {
            self.control
                .submit_code(std::mem::take(&mut self.code_input));
        }
    }
}

/// "Connect", which can be pressed once all digits are typed.
fn connect_button(ui: &mut egui::Ui, code: &str, size: Vec2) -> bool {
    let complete = code.len() == CODE_DIGITS;
    theme::primary_button(ui, "Connect", theme::ACCENT, size, complete).clicked()
}

/// The figures of one cast, a line for each.
fn stats_rows(ui: &mut egui::Ui, key: &str, stats: &CastStats) {
    let mut rows = vec![
        ("Pictures a second", format!("{:.0}", stats.fps)),
        (
            "Picture data",
            format!("{:.1} Mbit/s", stats.video_kbps / 1000.0),
        ),
    ];
    if stats.audio_kbps > 0.0 {
        rows.push(("Sound data", format!("{:.0} kbit/s", stats.audio_kbps)));
    }
    let round_trip = stats
        .round_trip_ms
        .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"));
    rows.push(("Delay", round_trip));
    egui::Grid::new(("stats", key))
        .num_columns(2)
        .show(ui, |ui| {
            for (caption, value) in rows {
                ui.label(RichText::new(caption).small().color(theme::MUTED));
                ui.label(value);
                ui.end_row();
            }
        });
    ui.label(
        RichText::new(encoder_words(stats.encoder))
            .small()
            .color(theme::MUTED),
    )
    .on_hover_text(stats.encoder);
}

/// What makes the picture, in plain words; the technical name is the hover text.
fn encoder_words(label: &str) -> &str {
    if label.ends_with("(Hardware)") {
        "Picture made by the graphics chip"
    } else if label.ends_with("(Software)") {
        "Picture made by the processor"
    } else {
        label
    }
}

/// `1:05:09` or `4:30`.
fn clock(left: Duration) -> String {
    let seconds = left.as_secs();
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
/// Number of digits in the approval code.
const CODE_DIGITS: usize = openplay_crypto::pairing::CODE_DIGITS;
/// Width of [`theme::digit_pad`]: three keys and the gaps between them.
const PAD_WIDTH: f32 = 3.0 * theme::TOUCH_TARGET * 1.4 + 2.0 * 8.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encoder_is_named_in_plain_words() {
        assert_eq!(
            encoder_words("VA-API H.264 (Hardware)"),
            "Picture made by the graphics chip"
        );
        assert_eq!(
            encoder_words("x264 (Software)"),
            "Picture made by the processor"
        );
        assert_eq!(encoder_words("Sound only"), "Sound only");
    }

    /// The bar drawn once at `time`, with a press of the mouse at `at`. Gives the
    /// texts with their places.
    fn bar(
        ctx: &egui::Context,
        app: &mut SenderApp,
        time: f64,
        at: Option<egui::Pos2>,
    ) -> Vec<(String, egui::Pos2)> {
        let mut texts = Vec::new();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let steps = at.map_or(vec![vec![]], |at| {
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![button(at, false)],
            ]
        });
        for events in steps {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(480.0, 760.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::TopBottomPanel::bottom("footer").show(ctx, |ui| app.footer(ui));
            });
            texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_string(),
                        t.visual_bounding_rect().center(),
                    )),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    /// The cast ends by itself just as somebody presses Stop: the press must not
    /// share again.
    #[test]
    fn a_press_meant_for_stop_does_not_start_a_cast() {
        let made_up = crate::app::MadeUp {
            screens: 1,
            casts: 1,
            ..Default::default()
        };
        let config = openplay_common::AppConfig::default();
        let mut app = SenderApp::made_up(config, &made_up);
        app.selected_key = Some("made-up-0".into());
        // With no address, so that a start is refused and connects to nothing.
        let Some(DiscoveredReceiver::OpenPlay(info)) = app.receivers.get_mut("made-up-0") else {
            panic!("the made-up screen is there");
        };
        info.addresses.clear();
        let ctx = egui::Context::default();
        bar(&ctx, &mut app, 10.0, None);
        let texts = bar(&ctx, &mut app, 20.0, None);
        let place = |texts: &[(String, egui::Pos2)], start: &str| {
            texts.iter().find(|(t, _)| t.starts_with(start)).unwrap().1
        };
        let stop = place(&texts, "Stop sharing");

        app.casts.clear();
        let texts = bar(&ctx, &mut app, 20.1, None);
        assert!((place(&texts, "Share to").y - stop.y).abs() < 1.0);
        for time in [20.2, 20.8] {
            bar(&ctx, &mut app, time, Some(stop));
            assert!(app.problem.is_none(), "a cast was started at {time}");
        }
        // And later it works.
        bar(&ctx, &mut app, 21.0, None);
        bar(&ctx, &mut app, 21.0, Some(stop));
        assert!(app.problem.is_some(), "the button stays dead");
    }

    #[test]
    fn time_left_reads_like_a_clock() {
        assert_eq!(clock(Duration::from_secs(270)), "4:30");
        assert_eq!(clock(Duration::from_secs(3909)), "1:05:09");
    }
}
