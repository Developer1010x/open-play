//! The opening animation: the play arrow moves into its place on the app icon.
//!
//! It is only a layer over a window that already works. Discovery, the server
//! and the prompts run behind it, and it is gone at once when somebody waits for
//! an answer or the user does anything.

use egui::{Align2, Event, FontId, Rect, Vec2};

use crate::icon::{self, IconColour};

/// How long it takes, in seconds.
const DURATION: f64 = 0.9;
const _: () = assert!(DURATION < 1.0, "about a second or less");
/// When the arrow has arrived and the whole starts to fade out.
const ARRIVED: f64 = 0.65;
/// How far left of its place the arrow starts, in units of the icon (512 wide).
const TRAVEL: f32 = 110.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    /// Starts with the first frame, not when the window is being made.
    Ready,
    Since(f64),
    Over,
}

pub(crate) struct Splash {
    state: State,
}

impl Splash {
    pub(crate) fn new(play: bool) -> Self {
        Self {
            state: if play { State::Ready } else { State::Over },
        }
    }

    /// Draws one frame of it over everything drawn so far. `waiting` is whether
    /// somebody waits for an answer in this window; it then ends for good.
    pub(crate) fn show(&mut self, ctx: &egui::Context, colour: IconColour, waiting: bool) {
        if self.state == State::Over {
            return;
        }
        let (now, touched) = ctx.input(|i| (i.time, i.events.iter().any(is_input)));
        let start = match self.state {
            State::Since(start) => start,
            _ => now,
        };
        self.state = State::Since(start);
        let time = now - start;
        if waiting || touched || time >= DURATION {
            self.state = State::Over;
            return;
        }

        // Takes the pointer, or a tap to skip it would press what is under it.
        let id = egui::Id::new("openplay-splash");
        egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(egui::Pos2::ZERO)
            .show(ctx, |ui| {
                ui.allocate_rect(ctx.screen_rect(), egui::Sense::click());
            });
        // Drawn straight on the layer: an area is not shown in its first frame,
        // which would flash the page under it.
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id));
        let screen = ctx.screen_rect();
        // Only ever fades over our own window, never to the desktop.
        let fade = ((DURATION - time) / (DURATION - ARRIVED)).clamp(0.0, 1.0) as f32;
        painter.rect_filled(screen, 0.0, crate::BACKGROUND.gamma_multiply(fade));
        painter.set_opacity(fade);

        let moved = (time / ARRIVED).clamp(0.0, 1.0) as f32;
        // Fast at first, then slower into its place.
        let eased = 1.0 - (1.0 - moved).powi(3);
        let side = (screen.width().min(screen.height()) * 0.3).clamp(96.0, 220.0);
        let centre = screen.center() - Vec2::new(0.0, side * 0.15);
        let rect = Rect::from_center_size(centre, Vec2::splat(side));
        icon::paint(
            &painter,
            rect,
            colour,
            TRAVEL * (1.0 - eased),
            (moved * 2.0).min(1.0),
        );
        painter.text(
            rect.center_bottom() + Vec2::new(0.0, side * 0.12),
            Align2::CENTER_TOP,
            "OpenPlay",
            FontId::proportional(side * 0.16),
            crate::TEXT,
        );
        ctx.request_repaint();
    }
}

fn is_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::PointerButton { pressed: true, .. }
            | Event::Touch {
                phase: egui::TouchPhase::Start,
                ..
            }
            | Event::MouseWheel { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        min: egui::Pos2::ZERO,
        max: egui::pos2(400.0, 300.0),
    };

    /// One frame at `time` over a button. Returns the shapes drawn, and whether
    /// the button was clicked.
    fn frame(
        ctx: &egui::Context,
        splash: &mut Splash,
        time: f64,
        events: Vec<Event>,
        waiting: bool,
    ) -> (Vec<egui::Shape>, bool) {
        let mut clicked = false;
        let input = egui::RawInput {
            screen_rect: Some(SCREEN),
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                clicked = ui
                    .put(SCREEN.shrink(20.0), egui::Button::new("Allow"))
                    .clicked();
            });
            splash.show(ctx, IconColour::Indigo, waiting);
        });
        (out.shapes.into_iter().map(|s| s.shape).collect(), clicked)
    }

    fn click(pressed: bool) -> Event {
        Event::PointerButton {
            pos: SCREEN.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    fn key() -> Event {
        Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    /// How opaque the animation's background is; the panel below it is grey.
    fn cover(shapes: &[egui::Shape]) -> Option<u8> {
        shapes.iter().rev().find_map(|s| match s {
            egui::Shape::Rect(r)
                if r.rect == SCREEN
                    && r.fill.a() > 0
                    && (r.fill.a() < 255 || r.fill.b() > r.fill.r()) =>
            {
                Some(r.fill.a())
            }
            _ => None,
        })
    }

    #[test]
    fn it_runs_for_less_than_a_second_from_the_first_frame() {
        let ctx = egui::Context::default();
        let mut splash = Splash::new(true);
        // The first frame may come late; the animation still starts there.
        let start = 40.0;
        frame(&ctx, &mut splash, start, vec![], false);
        assert_eq!(splash.state, State::Since(start));
        frame(&ctx, &mut splash, start + DURATION - 0.01, vec![], false);
        assert_ne!(splash.state, State::Over);
        frame(&ctx, &mut splash, start + DURATION + 0.01, vec![], false);
        assert_eq!(splash.state, State::Over);
    }

    #[test]
    fn it_covers_the_window_with_its_own_colour_until_it_fades() {
        let ctx = egui::Context::default();
        let mut splash = Splash::new(true);
        for time in [0.0, 0.3, ARRIVED] {
            let (shapes, _) = frame(&ctx, &mut splash, time, vec![], false);
            // From the very first frame: the page under it never shows.
            assert_eq!(cover(&shapes), Some(255), "at {time}");
        }
        // It only gets weaker after that: no flash.
        let mut last = 255;
        for step in 1..10 {
            let time = ARRIVED + f64::from(step) * 0.025;
            let (shapes, _) = frame(&ctx, &mut splash, time, vec![], false);
            let now = cover(&shapes).unwrap_or(0);
            assert!(now <= last, "{now} after {last}");
            last = now;
        }
    }

    #[test]
    fn any_input_ends_it() {
        let touch = Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase: egui::TouchPhase::Start,
            pos: SCREEN.center(),
            force: None,
        };
        for event in [key(), click(true), touch] {
            let ctx = egui::Context::default();
            let mut splash = Splash::new(true);
            frame(&ctx, &mut splash, 0.0, vec![], false);
            frame(&ctx, &mut splash, 0.1, vec![event.clone()], false);
            assert_eq!(splash.state, State::Over, "{event:?}");
        }
        // Moving the mouse is not asking for anything.
        let ctx = egui::Context::default();
        let mut splash = Splash::new(true);
        let moved = Event::PointerMoved(SCREEN.center());
        frame(&ctx, &mut splash, 0.0, vec![moved], false);
        assert_ne!(splash.state, State::Over);
    }

    #[test]
    fn the_tap_that_skips_it_presses_nothing_under_it() {
        let ctx = egui::Context::default();
        let mut splash = Splash::new(true);
        let moved = Event::PointerMoved(SCREEN.center());
        frame(&ctx, &mut splash, 0.0, vec![moved], false);
        frame(&ctx, &mut splash, 0.05, vec![], false);
        let mut clicked = frame(&ctx, &mut splash, 0.1, vec![click(true)], false).1;
        clicked |= frame(&ctx, &mut splash, 0.2, vec![click(false)], false).1;
        assert!(!clicked);
        // The next one works.
        frame(&ctx, &mut splash, 0.3, vec![click(true)], false);
        assert!(frame(&ctx, &mut splash, 0.4, vec![click(false)], false).1);
    }

    #[test]
    fn it_yields_to_a_question_and_does_not_come_back() {
        let ctx = egui::Context::default();
        let mut splash = Splash::new(true);
        let moved = Event::PointerMoved(SCREEN.center());
        frame(&ctx, &mut splash, 0.0, vec![moved], false);
        frame(&ctx, &mut splash, 0.1, vec![], false);
        let (shapes, _) = frame(&ctx, &mut splash, 0.2, vec![], true);
        assert_eq!(cover(&shapes), None, "drawn over the question");
        assert_eq!(splash.state, State::Over);
        // A tap in the very next frame reaches the question's button.
        frame(&ctx, &mut splash, 0.21, vec![click(true)], true);
        assert!(frame(&ctx, &mut splash, 0.22, vec![click(false)], true).1);
        assert_eq!(
            cover(&frame(&ctx, &mut splash, 0.3, vec![], false).0),
            None,
            "it came back"
        );
    }

    #[test]
    fn it_can_be_off() {
        let ctx = egui::Context::default();
        let mut splash = Splash::new(false);
        let (shapes, _) = frame(&ctx, &mut splash, 0.0, vec![], false);
        assert_eq!(cover(&shapes), None);
    }
}
