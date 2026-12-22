//! Common look for both OpenPlay windows.

use std::time::{Duration, Instant};

use egui::{Color32, Margin, Response, RichText, Rounding, Stroke, Ui, Vec2};

pub const BACKGROUND: Color32 = Color32::from_rgb(15, 17, 23);
pub const SURFACE: Color32 = Color32::from_rgb(25, 28, 37);
pub const BORDER: Color32 = Color32::from_rgb(45, 50, 64);
pub const TEXT: Color32 = Color32::from_rgb(232, 234, 240);
pub const MUTED: Color32 = Color32::from_rgb(143, 150, 168);
pub const ACCENT: Color32 = Color32::from_rgb(88, 140, 255);
pub const SUCCESS: Color32 = Color32::from_rgb(52, 168, 110);
pub const WARNING: Color32 = Color32::from_rgb(240, 175, 70);
pub const DANGER: Color32 = Color32::from_rgb(214, 74, 82);

/// Applies the dark theme. Both apps are always dark as video looks best that way.
pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 28.0;

        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = SURFACE;
        visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
        visuals.window_rounding = Rounding::same(12.0);
        visuals.extreme_bg_color = Color32::from_rgb(11, 12, 17);
        visuals.selection.bg_fill = ACCENT.gamma_multiply(0.55);
        visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);
        visuals.override_text_color = Some(TEXT);
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.rounding = Rounding::same(8.0);
        }
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(38, 43, 56);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(38, 43, 56);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 59, 77);
    });
}

/// Smallest height of anything which is to be tapped.
pub const TOUCH_TARGET: f32 = 48.0;

/// Makes buttons, checkboxes and sliders big enough for a finger, for screens
/// which may be touch screens. Call after [`apply_theme`].
pub fn apply_touch_sizes(ctx: &egui::Context) {
    ctx.style_mut(|style| {
        style.spacing.interact_size = Vec2::new(TOUCH_TARGET, TOUCH_TARGET);
        style.spacing.button_padding = Vec2::new(18.0, 12.0);
        style.spacing.item_spacing = Vec2::new(12.0, 12.0);
        style.spacing.icon_width = 26.0;
        style.spacing.icon_width_inner = 16.0;
        // A thin rail with a small knob cannot be caught with a fingertip.
        style.spacing.slider_rail_height = 16.0;
    });
}

fn touch_seen_id() -> egui::Id {
    egui::Id::new("openplay-ui-touch-seen")
}

/// Whether this frame's input holds a touch event.
fn has_touch_event(events: &[egui::Event]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, egui::Event::Touch { .. }))
}

/// For a window which is used by mouse first (the sender): call once per
/// frame. The first touch ever seen switches on [`apply_touch_sizes`], so a
/// tablet or a touch laptop gets finger sized controls and a mouse-only
/// computer keeps the compact look. Returns whether touch sizes are on.
pub fn adapt_to_touch(ctx: &egui::Context) -> bool {
    let seen = ctx.data(|d| d.get_temp::<bool>(touch_seen_id()).unwrap_or(false));
    if seen {
        return true;
    }
    if ctx.input(|i| has_touch_event(&i.events)) {
        ctx.data_mut(|d| d.insert_temp(touch_seen_id(), true));
        apply_touch_sizes(ctx);
        return true;
    }
    false
}

/// Whether touch sizes are on, by [`adapt_to_touch`] or [`apply_touch_sizes`].
pub fn touch_mode(ctx: &egui::Context) -> bool {
    ctx.style().spacing.interact_size.y >= TOUCH_TARGET
}

/// `size` with its height raised to what this `ui` needs to be tapped. The
/// width is as asked. Not used by the Allow and Deny buttons, whose size is
/// part of the consent prompt.
pub fn touch_size(ui: &Ui, size: Vec2) -> Vec2 {
    Vec2::new(size.x, size.y.max(ui.spacing().interact_size.y))
}

/// Rounded box using the full width.
pub fn card<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::none()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(12.0)
        .inner_margin(Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

/// Big filled button for the main action.
pub fn primary_button(
    ui: &mut Ui,
    text: &str,
    fill: Color32,
    size: Vec2,
    enabled: bool,
) -> Response {
    let button = egui::Button::new(
        RichText::new(text)
            .size(16.0)
            .strong()
            .color(Color32::WHITE),
    )
    .fill(if enabled { fill } else { BORDER })
    .rounding(10.0);
    // `add_sized` keeps the text centred, `min_size` does not.
    ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
        .inner
}

/// What one key of a [`digit_pad`] does to `text`, which holds at most `max`
/// digits. `key` is a digit, or `'<'` for backspace; anything else is ignored.
pub fn pad_key_press(text: &mut String, key: char, max: usize) {
    match key {
        '<' => {
            text.pop();
        }
        d if d.is_ascii_digit() && text.chars().count() < max => text.push(d),
        _ => {}
    }
}

/// A 0-9 pad with backspace, for typing a short number on a screen with no
/// keyboard. It only edits `text`; whatever sends it is the caller's. Returns
/// where each key is.
pub fn digit_pad(ui: &mut Ui, text: &mut String, max: usize) -> Vec<(char, egui::Rect)> {
    let mut rects = Vec::new();
    let key = Vec2::new(TOUCH_TARGET * 1.4, TOUCH_TARGET);
    egui::Grid::new("openplay-digit-pad")
        .spacing([8.0, 8.0])
        .show(ui, |ui| {
            let keys = [
                ('1', "1"),
                ('2', "2"),
                ('3', "3"),
                ('4', "4"),
                ('5', "5"),
                ('6', "6"),
                ('7', "7"),
                ('8', "8"),
                ('9', "9"),
                (' ', ""),
                ('0', "0"),
                ('<', "\u{232b}"),
            ];
            for (n, (value, label)) in keys.into_iter().enumerate() {
                if label.is_empty() {
                    ui.label("");
                } else {
                    let response = ui.add_sized(key, egui::Button::new(label));
                    rects.push((value, response.rect));
                    if response.clicked() {
                        pad_key_press(text, value, max);
                    }
                }
                if n % 3 == 2 {
                    ui.end_row();
                }
            }
        });
    rects
}

/// Small coloured label.
pub fn badge(ui: &mut Ui, text: &str, colour: Color32) {
    egui::Frame::none()
        .fill(colour.gamma_multiply(0.18))
        .rounding(6.0)
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(colour));
        });
}

/// A number with a caption below it.
pub fn stat(ui: &mut Ui, value: &str, caption: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(RichText::new(value).size(17.0).strong());
        ui.label(RichText::new(caption).size(11.0).color(MUTED));
    });
}

fn clipboard_write_id() -> egui::Id {
    egui::Id::new("openplay-clipboard-written")
}

/// Whether nothing was put on the system clipboard yet in this frame. A
/// second write in one frame would replace the first unseen, so text that
/// arrives while one was written waits for the next frame.
pub fn clipboard_free(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(clipboard_write_id())) != Some(pass)
}

/// Puts `text` on the system clipboard. Check [`clipboard_free`] first.
pub fn copy_text(ctx: &egui::Context, text: String) {
    let pass = ctx.cumulative_pass_nr();
    ctx.copy_text(text);
    ctx.data_mut(|d| d.insert_temp(clipboard_write_id(), pass));
}

/// How long a [`Notice`] stays once it has been seen.
const NOTICE_TIME: Duration = Duration::from_secs(6);

/// A sentence the person must get to see. Its time starts only when it was
/// drawn in a focused window, so it cannot run out on a page or in a window
/// nobody looks at.
pub struct Notice {
    text: String,
    seen: Option<Instant>,
}

impl Notice {
    pub fn new(text: String) -> Self {
        Self { text, seen: None }
    }

    /// Whether it has been on screen long enough and can go.
    pub fn is_over(&self, now: Instant) -> bool {
        self.seen
            .is_some_and(|seen| now.duration_since(seen) >= NOTICE_TIME)
    }

    pub fn show(&mut self, ui: &mut Ui, now: Instant) {
        let label = ui.label(RichText::new(&self.text).small().color(TEXT));
        // A new egui window draws its first frame invisibly.
        if self.seen.is_none() && ui.is_rect_visible(label.rect) && ui.input(|input| input.focused)
        {
            self.seen = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Vec2 = Vec2::new(800.0, 600.0);

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        }
    }

    /// Runs one headless frame of `add_contents` inside a central panel.
    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        add_contents: impl FnOnce(&mut Ui),
    ) -> egui::FullOutput {
        let mut add_contents = Some(add_contents);
        ctx.run(input(events), |ctx| {
            if let Some(add_contents) = add_contents.take() {
                egui::CentralPanel::default().show(ctx, add_contents);
            }
        })
    }

    fn themed() -> egui::Context {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        ctx
    }

    /// WCAG relative luminance of an sRGB colour.
    fn luminance(c: Color32) -> f64 {
        let lin = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// Lays out a primary button, then presses and releases on its centre.
    /// Returns whether any frame reported a click.
    fn press_primary_button(enabled: bool) -> bool {
        let ctx = themed();
        let size = Vec2::new(200.0, 48.0);
        let mut pos = egui::Pos2::ZERO;
        frame(&ctx, vec![], |ui| {
            pos = primary_button(ui, "Start", ACCENT, size, enabled)
                .rect
                .center();
        });
        let mut clicked = false;
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            frame(&ctx, events, |ui| {
                clicked |= primary_button(ui, "Start", ACCENT, size, enabled).clicked();
            });
        }
        clicked
    }

    fn collect_text(shape: &egui::epaint::Shape, out: &mut String) {
        match shape {
            egui::epaint::Shape::Text(t) => out.push_str(t.galley.text()),
            egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| collect_text(s, out)),
            _ => {}
        }
    }

    #[test]
    fn text_and_muted_text_are_readable_on_every_surface() {
        for bg in [BACKGROUND, SURFACE] {
            assert!(contrast(TEXT, bg) >= 7.0, "TEXT on {bg:?}");
            assert!(contrast(MUTED, bg) >= 4.5, "MUTED on {bg:?}");
        }
        for colour in [ACCENT, SUCCESS, WARNING, DANGER] {
            assert!(contrast(colour, SURFACE) >= 3.0, "{colour:?} on SURFACE");
        }
    }

    #[test]
    fn the_theme_is_always_dark_and_uses_the_palette() {
        let ctx = themed();
        let style = ctx.style();
        assert!(style.visuals.dark_mode);
        assert_eq!(style.visuals.panel_fill, BACKGROUND);
        assert_eq!(style.visuals.window_fill, SURFACE);
        assert_eq!(style.visuals.override_text_color, Some(TEXT));
        assert_eq!(style.visuals.window_stroke.color, BORDER);
        assert_eq!(style.spacing.item_spacing, Vec2::new(8.0, 8.0));
    }

    #[test]
    fn applying_the_theme_twice_changes_nothing() {
        let ctx = themed();
        let once = format!("{:?}", ctx.style().visuals);
        apply_theme(&ctx);
        assert_eq!(format!("{:?}", ctx.style().visuals), once);
    }

    #[test]
    fn touch_sizes_make_targets_at_least_finger_sized() {
        let ctx = themed();
        apply_touch_sizes(&ctx);
        let spacing = ctx.style().spacing.clone();
        assert!(spacing.interact_size.x >= TOUCH_TARGET);
        assert!(spacing.interact_size.y >= TOUCH_TARGET);
        // The dark theme is kept.
        assert_eq!(ctx.style().visuals.panel_fill, BACKGROUND);
    }

    fn touch_event() -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase: egui::TouchPhase::Start,
            pos: egui::pos2(10.0, 10.0),
            force: None,
        }
    }

    #[test]
    fn a_mouse_only_window_keeps_compact_sizes_until_the_first_touch() {
        let ctx = themed();
        let compact = ctx.style().spacing.interact_size.y;
        assert!(compact < TOUCH_TARGET);
        frame(&ctx, vec![], |_| {});
        assert!(!adapt_to_touch(&ctx));
        assert!(!touch_mode(&ctx));
        // A frame with a touch event: the check runs inside the frame, as the
        // windows do, and the next frame sees the new style.
        let mut on = false;
        let _ = ctx.run(input(vec![touch_event()]), |ctx| on = adapt_to_touch(ctx));
        assert!(on);
        assert!(touch_mode(&ctx));
        assert!(ctx.style().spacing.interact_size.y >= TOUCH_TARGET);
        assert!(ctx.style().spacing.slider_rail_height >= 16.0);
        // Stays on when later frames have no touch.
        let _ = ctx.run(input(vec![]), |ctx| on = adapt_to_touch(ctx));
        assert!(on);
    }

    #[test]
    fn pad_keys_type_digits_up_to_the_limit_and_backspace() {
        let mut t = String::new();
        for k in "123456".chars() {
            pad_key_press(&mut t, k, 6);
        }
        assert_eq!(t, "123456");
        pad_key_press(&mut t, '7', 6);
        assert_eq!(t, "123456", "no seventh digit");
        pad_key_press(&mut t, 'x', 6);
        assert_eq!(t, "123456", "not a digit");
        pad_key_press(&mut t, '<', 6);
        assert_eq!(t, "12345");
        let mut empty = String::new();
        pad_key_press(&mut empty, '<', 6);
        assert!(empty.is_empty());
    }

    #[test]
    fn tapping_the_pad_types_into_the_text() {
        let ctx = themed();
        apply_touch_sizes(&ctx);
        let mut text = String::new();
        let mut keys = Vec::new();
        // A grid is sized on its first frame and placed on its second.
        for _ in 0..2 {
            frame(&ctx, vec![], |ui| {
                keys = digit_pad(ui, &mut String::new(), 6);
            });
        }
        let pos = keys.iter().find(|(k, _)| *k == '5').unwrap().1.center();
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            frame(&ctx, events, |ui| {
                digit_pad(ui, &mut text, 6);
            });
        }
        assert_eq!(text, "5");
    }

    #[test]
    fn touch_size_raises_height_only_in_touch_mode() {
        let ctx = themed();
        let mut small = Vec2::ZERO;
        frame(&ctx, vec![], |ui| {
            small = touch_size(ui, Vec2::new(100.0, 32.0));
        });
        assert_eq!(small, Vec2::new(100.0, 32.0));
        apply_touch_sizes(&ctx);
        let mut big = Vec2::ZERO;
        let mut tall = Vec2::ZERO;
        frame(&ctx, vec![], |ui| {
            big = touch_size(ui, Vec2::new(100.0, 32.0));
            tall = touch_size(ui, Vec2::new(100.0, 80.0));
        });
        assert_eq!(big, Vec2::new(100.0, TOUCH_TARGET));
        assert_eq!(tall, Vec2::new(100.0, 80.0));
    }

    #[test]
    fn a_primary_button_has_the_size_asked_for() {
        let ctx = themed();
        let mut size = Vec2::ZERO;
        frame(&ctx, vec![], |ui| {
            size = primary_button(ui, "Start", ACCENT, Vec2::new(220.0, 52.0), true)
                .rect
                .size();
        });
        assert_eq!(size, Vec2::new(220.0, 52.0));
    }

    #[test]
    fn a_disabled_primary_button_is_disabled_and_cannot_be_clicked() {
        let ctx = themed();
        let mut enabled = true;
        frame(&ctx, vec![], |ui| {
            enabled = primary_button(ui, "Start", ACCENT, Vec2::new(200.0, 48.0), false).enabled();
        });
        assert!(!enabled);
        assert!(!press_primary_button(false));
    }

    #[test]
    fn an_enabled_primary_button_can_be_clicked() {
        assert!(press_primary_button(true));
    }

    #[test]
    fn a_card_uses_the_full_width_and_returns_its_contents() {
        let ctx = themed();
        let mut avail = 0.0;
        let mut inner_width = 0.0;
        let mut value = 0;
        frame(&ctx, vec![], |ui| {
            avail = ui.available_width();
            value = card(ui, |ui| {
                ui.label("hello");
                inner_width = ui.min_rect().width();
                7
            });
        });
        assert_eq!(value, 7);
        // The inner width is the outer width less the 14 px margin on each side.
        assert!(
            (inner_width - (avail - 28.0)).abs() < 1.0,
            "{inner_width} {avail}"
        );
    }

    #[test]
    fn badge_and_stat_draw_their_text() {
        let ctx = themed();
        let out = frame(&ctx, vec![], |ui| {
            badge(ui, "Receiving", SUCCESS);
            stat(ui, "1080p", "Resolution");
        });
        let mut text = String::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        for expected in ["Receiving", "1080p", "Resolution"] {
            assert!(
                text.contains(expected),
                "{expected:?} not drawn in {text:?}"
            );
        }
    }

    #[test]
    fn the_clipboard_is_written_once_per_frame() {
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for _ in 0..2 {
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                seen.push(clipboard_free(ctx));
                copy_text(ctx, "first".into());
                seen.push(clipboard_free(ctx));
            });
            assert_eq!(output.platform_output.copied_text, "first");
        }
        assert_eq!(seen, [true, false, true, false]);
    }

    #[test]
    fn a_notice_waits_until_it_was_seen_in_a_focused_window() {
        let ctx = egui::Context::default();
        let start = Instant::now();
        let mut notice = Notice::new("Text arrived".to_string());
        let mut draw = |focused: bool, now: Instant| {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| notice.show(ui, now));
            });
            (
                notice.is_over(now + NOTICE_TIME / 2),
                notice.is_over(now + NOTICE_TIME),
            )
        };
        // Nobody can see it: its time does not run.
        assert_eq!(draw(false, start), (false, false));
        // Seen an hour later: from then on.
        let later = start + Duration::from_secs(3600);
        assert_eq!(draw(true, later), (false, true));
    }
}
