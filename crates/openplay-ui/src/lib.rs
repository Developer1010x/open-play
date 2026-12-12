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
