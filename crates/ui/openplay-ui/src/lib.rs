//! Common look for both OpenPlay windows.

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

/// Makes buttons and checkboxes big enough for a finger, for screens which may
/// be touch screens. Call after [`apply_theme`].
pub fn apply_touch_sizes(ctx: &egui::Context) {
    ctx.style_mut(|style| {
        style.spacing.interact_size = Vec2::new(TOUCH_TARGET, TOUCH_TARGET);
        style.spacing.button_padding = Vec2::new(18.0, 12.0);
        style.spacing.item_spacing = Vec2::new(12.0, 12.0);
        style.spacing.icon_width = 26.0;
        style.spacing.icon_width_inner = 16.0;
    });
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
}
