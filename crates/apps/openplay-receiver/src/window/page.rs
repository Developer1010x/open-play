//! What every page and question of this window shares: how large text is for the
//! size of the window, the column a page is written in, the closed sections
//! ("More") and the frame of a question.
//!
//! Nothing here answers a question or decides which one is shown.

use egui::{Align, Id, Layout, RichText, Sense, TextStyle, Ui, Vec2};
use openplay_ui as theme;

/// Body text on a laptop window, in points. Other sizes are written for this
/// one and grow with it, see [`sized`].
const BODY: f32 = 16.0;
/// The smallest text, for notes.
const SMALL: f32 = 14.0;
/// Width of a page's column and of a question, before they grow.
const COLUMN: f32 = 640.0;
const QUESTION: f32 = 460.0;
/// Space kept free at each side of a page or a question.
const EDGE: f32 = 16.0;
/// Space above and below a question that has the window to itself.
const GAP: f32 = 8.0;
/// A window lower than this has no room for wide gaps.
const LOW: f32 = 480.0;

/// How much larger than on a laptop everything is drawn. A large window is a
/// TV or a board, read from across the room; in room mode it is larger still,
/// but never so large that a small window has no room for it.
fn scale(window: Vec2, room: bool) -> f32 {
    let large = (window.x / 1100.0).min(window.y / 720.0).clamp(1.0, 2.5);
    if room {
        (window.x / 480.0)
            .min(window.y / 360.0)
            .clamp(1.0, 1.9)
            .max(large)
    } else {
        large
    }
}

/// The parts of the style that [`raise_text`] changes, as they were.
pub(super) struct TextBefore {
    sizes: std::collections::BTreeMap<TextStyle, egui::FontId>,
    tooltip_width: f32,
}

/// Raises the text of this window's panels to a size everybody can read, keeps
/// tooltips in the window, and gives what [`restore_text`] needs: in the PC app
/// the other pages share the style.
pub(super) fn raise_text(ctx: &egui::Context) -> TextBefore {
    let style = ctx.style();
    let before = TextBefore {
        sizes: style.text_styles.clone(),
        tooltip_width: style.spacing.tooltip_width,
    };
    let tooltip_width = panel_width(ctx, before.tooltip_width);
    ctx.style_mut(|style| {
        style.spacing.tooltip_width = tooltip_width;
        for (name, least) in [
            (TextStyle::Body, BODY),
            (TextStyle::Button, BODY),
            (TextStyle::Small, SMALL),
            (TextStyle::Monospace, SMALL),
        ] {
            if let Some(font) = style.text_styles.get_mut(&name) {
                font.size = font.size.max(least);
            }
        }
    });
    before
}

pub(super) fn restore_text(ctx: &egui::Context, before: TextBefore) {
    ctx.style_mut(|style| {
        style.text_styles = before.sizes;
        style.spacing.tooltip_width = before.tooltip_width;
    });
}

/// Sets text, buttons and gaps of `ui` to `scale` times their size.
fn apply_scale(ui: &mut Ui, scale: f32, window_height: f32) {
    let style = ui.style_mut();
    for font in style.text_styles.values_mut() {
        font.size *= scale;
    }
    let spacing = &mut style.spacing;
    spacing.interact_size *= scale;
    spacing.button_padding *= scale;
    spacing.icon_width *= scale;
    spacing.icon_width_inner *= scale;
    spacing.item_spacing.y = if window_height < LOW {
        4.0
    } else {
        12.0 * scale
    };
    // Seen without a mouse over it: it is the sign that there is more below.
    spacing.scroll = egui::style::ScrollStyle::thin();
}

/// `points`, written for a laptop window, for the text around it in `ui`.
pub(super) fn sized(ui: &Ui, points: f32) -> f32 {
    points * (TextStyle::Body.resolve(ui.style()).size / BODY).max(1.0)
}

/// The largest size up to `points` at which `text` fits on one line, but not
/// below 24: a longer name takes two lines.
pub(super) fn fitted(ui: &Ui, text: &str, points: f32) -> f32 {
    let most = sized(ui, points);
    let font = egui::FontId::proportional(most);
    let width = ui.fonts(|f| {
        f.layout_no_wrap(text.to_owned(), font, theme::TEXT)
            .size()
            .x
    });
    // A little less, as `strong` text and rounding take some room.
    (most * (ui.available_width() * 0.98 / width.max(1.0)).min(1.0)).max(sized(ui, 24.0))
}

/// The size of an answer button: finger sized, larger on a large screen.
pub(super) fn answer_size(ui: &Ui) -> Vec2 {
    let larger = (sized(ui, BODY) / BODY).min(1.4);
    Vec2::new(140.0, theme::TOUCH_TARGET) * larger
}

fn question_key(ctx: &egui::Context) -> Id {
    let serial = ctx.data(|d| d.get_temp::<u64>(Id::new("question-serial")));
    Id::new(("question", serial))
}

/// Notes which question is on screen, by its number. The answers of each start
/// at their top, not where the last ones were scrolled to.
pub(super) fn set_question_number(ctx: &egui::Context, number: u64) {
    ctx.data_mut(|d| d.insert_temp(Id::new("question-serial"), number));
}

/// A page: one column in the middle of the window, which scrolls when the
/// window is too low for it.
pub(super) fn page(ui: &mut Ui, id: &str, room: bool, contents: impl FnOnce(&mut Ui)) {
    let window = ui.available_size();
    let scale = scale(window, room);
    ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .show(ui, |ui| {
            let width = (ui.available_width() - 2.0 * EDGE).min(COLUMN * scale);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let id = Id::new(id);
                ui.add_space(space_above(ui, id, window.y));
                let column = ui.allocate_ui_with_layout(
                    Vec2::new(width, 0.0),
                    Layout::top_down(Align::Center),
                    |ui| {
                        apply_scale(ui, scale, window.y);
                        contents(ui);
                    },
                );
                note_height(ui, id, column.response.rect.height());
                ui.add_space(GAP);
            });
        });
}

/// [`page`] for the question that has the window to itself. It does not
/// scroll: only its [`answers`] do.
pub(super) fn question_page(ui: &mut Ui, room: bool, contents: impl FnOnce(&mut Ui)) {
    let window = ui.available_size();
    let scale = scale(window, room);
    let width = (window.x - 2.0 * EDGE).min(COLUMN * scale);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let id = question_key(ui.ctx());
        let above = space_above(ui, id, window.y);
        ui.add_space(above);
        let size = Vec2::new(width, window.y - above - GAP);
        let column = ui.allocate_ui_with_layout(size, Layout::top_down(Align::Center), |ui| {
            apply_scale(ui, scale, window.y);
            contents(ui);
        });
        let hidden = ui.data(|d| d.get_temp::<f32>(id.with("hidden")));
        let height = column.response.rect.height() + hidden.unwrap_or(0.0);
        note_height(ui, id, height);
    });
}

/// The space above a column that brings it to the middle of the window, or to
/// its top when the column does not fit.
fn space_above(ui: &Ui, id: Id, window: f32) -> f32 {
    let height = ui.data(|d| d.get_temp::<f32>(id.with("height")));
    height.map_or(GAP, |height| ((window - height) / 2.0).max(GAP))
}

/// Notes how high the column was. When that is new, the frame is drawn once
/// more before it is shown, so that nothing jumps under a finger.
fn note_height(ui: &Ui, id: Id, height: f32) {
    let id = id.with("height");
    let before = ui.data(|d| d.get_temp::<f32>(id));
    if before.is_none_or(|before| (before - height).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, height));
        ui.ctx().request_discard("the height of a page is new");
    }
}

/// The part of a question below its warnings: the buttons, and what may go out
/// of sight. When the window is too low for all of it this part scrolls, so
/// that a yes never stands on the screen without the warnings.
pub(super) fn answers<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    // In a window lower than any may be, a strip is left to scroll in.
    let left = ui.available_height().max(24.0);
    let key = question_key(ui.ctx());
    let area = egui::ScrollArea::vertical()
        .id_salt(key)
        .auto_shrink([false, true])
        .max_height(left)
        .min_scrolled_height(left)
        .show(ui, |ui| ui.vertical_centered(contents).inner);
    let hidden = (area.content_size.y - area.inner_rect.height()).max(0.0);
    ui.data_mut(|d| d.insert_temp(key.with("hidden"), hidden));
    area.inner
}

/// The name a device gave, on the card of a question. In a low window a long
/// one is cut short, so that the warnings below it stay in sight.
pub(super) fn device_name(ui: &mut Ui, name: &str, points: f32) {
    let rows = match free_height(ui.ctx()) {
        r if r < 260.0 => 1,
        r if r < LOW => 2,
        _ => 4,
    };
    name_in_rows(ui, name, points, theme::ACCENT, rows);
}

/// [`device_name`] in at most `rows` rows, for a question with more to say.
pub(super) fn name_in_rows(
    ui: &mut Ui,
    name: &str,
    points: f32,
    colour: egui::Color32,
    rows: usize,
) {
    let text = RichText::new(name)
        .size(sized(ui, points))
        .strong()
        .color(colour);
    let mut job = egui::WidgetText::from(text).into_layout_job(
        ui.style(),
        TextStyle::Body.into(),
        Align::Min,
    );
    job.wrap.max_rows = rows;
    ui.label(job);
}

/// The height of the window below the bar with "Stop control".
pub(super) fn free_height(ctx: &egui::Context) -> f32 {
    ctx.screen_rect().height() - below_the_bar(ctx)
}

/// How much of the window's top the bar with "Stop control" takes. It stays
/// in sight, so questions and the PIN pad start below it.
pub(super) fn below_the_bar(ctx: &egui::Context) -> f32 {
    let bar = egui::LayerId::new(egui::Order::Foreground, super::phone::indicators_id());
    let shown = ctx.memory(|m| {
        let shown = m.areas().visible_last_frame(&bar);
        shown.then(|| m.area_rect(bar.id)).flatten()
    });
    shown.map_or(0.0, |r| r.bottom() - ctx.screen_rect().top())
}

/// A question in the middle of the screen, over whatever is shown. Only its
/// [`answers`] scroll when the window is too low for it.
pub(super) fn question_window(
    ctx: &egui::Context,
    id: &str,
    room: bool,
    contents: impl FnOnce(&mut Ui),
) {
    let screen = ctx.screen_rect();
    let top = below_the_bar(ctx);
    let scale = scale(screen.size(), room);
    let width = (QUESTION * scale).min(screen.width() - 2.5 * EDGE);
    let height = screen.height() - top - 28.0;
    let shown = egui::Window::new(id)
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .default_height(screen.height())
        .anchor(egui::Align2::CENTER_CENTER, Vec2::new(0.0, top / 2.0))
        .show(ctx, |ui| {
            apply_scale(ui, scale, screen.height());
            ui.set_width(width);
            let size = Vec2::new(width, height);
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Center), contents);
        });
    // The panels in the corners are as wide as a small window: they stay below.
    if let Some(shown) = shown {
        ctx.move_to_top(shown.response.layer_id);
    }
}

/// The line that opens and closes a section, with an arrow that shows which.
/// Pressing it when closed also moves the section into view.
pub(super) fn section(ui: &mut Ui, label: &str, open: &mut bool) {
    let size = Vec2::new(ui.available_width(), ui.spacing().interact_size.y.max(36.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *open = !*open;
        if *open {
            response.scroll_to_me(Some(Align::TOP));
        }
    }
    let shown = *open;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, shown, label)
    });
    let look = *ui.style().interact(&response);
    let painter = ui.painter();
    painter.rect(rect, look.rounding, look.weak_bg_fill, look.bg_stroke);
    let font = TextStyle::Button.resolve(ui.style());
    let half = font.size * 0.32;
    let arrow = rect.left_center() + Vec2::new(size.y.min(56.0) * 0.5, 0.0);
    let points = if shown {
        [(-half, -half * 0.6), (half, -half * 0.6), (0.0, half * 0.8)]
    } else {
        [(-half * 0.6, -half), (half * 0.8, 0.0), (-half * 0.6, half)]
    };
    painter.add(egui::Shape::convex_polygon(
        points.map(|(x, y)| arrow + Vec2::new(x, y)).to_vec(),
        theme::TEXT,
        egui::Stroke::NONE,
    ));
    painter.text(
        arrow + Vec2::new(size.y.min(56.0) * 0.5, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        theme::TEXT,
    );
}

/// A note in the smaller text.
pub(super) fn note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(theme::MUTED));
}

/// Whether the window has no room to spare from top to bottom.
pub(super) fn is_low(ctx: &egui::Context) -> bool {
    ctx.screen_rect().height() < LOW
}

/// The width of a panel over the picture: `wanted`, or what the window has.
pub(super) fn panel_width(ctx: &egui::Context, wanted: f32) -> f32 {
    wanted.min(ctx.screen_rect().width() - 3.0 * EDGE)
}
