//! The senders' video: the grid of tiles, the controls which come up over it
//! on touch (spotlight, remove, draw), and the stats.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui::{self as theme, Action};

use super::annotate::{PENS, PEN_NAMES};
use super::page::panel_width;
use super::{is_fullscreen, layout, overlay, toggle_fullscreen, ReceiverWindow};
use crate::net::Tile;

/// Controls stay over the video for this long after the mouse stops.
pub(super) const CONTROLS_TIMEOUT: Duration = Duration::from_secs(5);

/// The button that ends one sender's cast.
pub(super) const STOP: &str = "Stop";

/// Live numbers of one incoming cast.
#[derive(Default)]
struct Stats {
    fps: f32,
    video_kbps: f32,
    audio_kbps: f32,
}

/// What the window keeps for one sender on screen.
pub(super) struct TileView {
    texture: Option<egui::TextureHandle>,
    /// Frame sequence from which the texture was made.
    sequence: u64,
    stats: Stats,
    /// Totals at the last sample, for the per-second figures.
    last_sample: (Instant, u64, u64, u64),
    /// Pixel buffer reused from frame to frame (see [`fill_image`]).
    image: Option<Arc<egui::ColorImage>>,
}

impl Default for TileView {
    fn default() -> Self {
        Self {
            texture: None,
            sequence: 0,
            stats: Stats::default(),
            last_sample: (Instant::now(), 0, 0, 0),
            image: None,
        }
    }
}

impl ReceiverWindow {
    /// All the senders, each in its own tile.
    pub(super) fn video_page(&mut self, ui: &mut egui::Ui, tiles: &[Tile]) {
        let ctx = ui.ctx().clone();
        if ctx.input(user_is_active) {
            self.last_pointer_move = Instant::now();
        }
        // While drawing, the pens and the way out stay on screen.
        let controls = self.board.drawing || self.last_pointer_move.elapsed() < CONTROLS_TIMEOUT;
        if !controls && is_fullscreen(&ctx) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        let alone = self.second_screen.or(self.focused);
        let shown: Vec<&Tile> = match tiles.iter().find(|t| Some(t.id) == alone) {
            Some(tile) => vec![tile],
            None => tiles.iter().collect(),
        };
        let area = ui.available_rect_before_wrap();
        let big = shown
            .iter()
            .position(|t| Some(t.id) == self.board.spotlight);
        let rects = match big {
            Some(big) if self.second_screen.is_none() => layout::spotlight(area, shown.len(), big),
            _ => layout::grid(area, shown.len()),
        };
        // A second screen is a screen: no name or buttons over it.
        let many = tiles.len() > 1 && self.second_screen.is_none();
        for (tile, rect) in shown.iter().zip(rects) {
            self.tile(ui, tile, rect, many, controls);
        }
        // A tile which is not on screen gets no pointer input to end its stroke.
        let ids: Vec<ConnectionId> = shown.iter().map(|t| t.id).collect();
        self.board.end_stroke_unless_shown(&ids);
        if controls {
            self.control_bar(&ctx, tiles);
        } else {
            // The bar comes up short the next time.
            self.bar_more = false;
        }
    }

    /// One sender's video, letterboxed inside `rect`.
    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        tile: &Tile,
        rect: egui::Rect,
        many: bool,
        controls: bool,
    ) {
        let view = self.views.entry(tile.id).or_default();
        refresh_texture(ui.ctx(), tile, view);
        if self.show_stats {
            sample_stats(tile, view);
        }

        let sense = if self.board.drawing {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        };
        let response = ui.interact(rect, egui::Id::new(("tile", tile.id)), sense);
        let painter = ui.painter_at(rect);
        let mut lines = Vec::new();
        // Strokes are kept relative to the picture, not the tile, so they stay
        // on the content when the letterbox bars change.
        let mut picture = rect;
        match &view.texture {
            Some(texture) => {
                let size = texture.size_vec2();
                // Every tile, not only a second screen: 1:1 when it fits, and
                // on whole pixels, as `tests::pictures_are_painted_...` checks.
                picture = layout::picture_rect(rect, size, ui.ctx().pixels_per_point());
                painter.image(
                    texture.id(),
                    picture,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                if self.show_stats {
                    lines.push(format!(
                        "{:.0} x {:.0}  {:.0} fps  {:.1} Mbps",
                        size.x,
                        size.y,
                        view.stats.fps,
                        view.stats.video_kbps / 1000.0
                    ));
                    if view.stats.audio_kbps > 0.0 {
                        lines.push(format!("audio {:.0} kbps", view.stats.audio_kbps));
                    }
                }
            }
            // Let in to send files only: no picture and no sound will come.
            None if tile.files_only => self.files_card(ui, tile, rect),
            // A Sound Only sender has no picture to wait for.
            None if tile.audio_only => self.sound_card(ui, tile, rect),
            // Joined, but the first frame is still on the way.
            None => {
                let state = if tile.connected {
                    "Receiving from"
                } else {
                    "Connecting to"
                };
                // A long name takes more lines instead of leaving the tile.
                let galley = painter.layout(
                    format!("{state} {}...", tile.sender_name),
                    egui::FontId::proportional(18.0),
                    theme::MUTED,
                    (rect.width() - 32.0).max(0.0),
                );
                painter.galley(rect.center() - galley.size() / 2.0, galley, theme::MUTED);
            }
        }
        #[cfg(feature = "captions")]
        self.paint_captions(&painter, tile, rect);
        self.board.paint(&painter, tile.id, picture);
        if self.board.drawing {
            let down_at = response
                .is_pointer_button_down_on()
                .then(|| response.interact_pointer_pos())
                .flatten();
            // Two fingers are a gesture or a resting hand, not a pen: no ink.
            let two_fingers = ui.ctx().multi_touch().is_some();
            self.board
                .pointer(tile.id, picture, ink_position(down_at, two_fingers));
        }

        if many {
            lines.insert(0, tile.sender_name.clone());
        }
        if !lines.is_empty() {
            // It ends before the tile's own buttons, when they are up.
            let (first, second) = layout::tile_buttons(rect);
            let buttons = second.or(first).filter(|_| many && controls);
            let right = buttons.map_or(rect.right(), |b| b.left());
            let mut job = egui::text::LayoutJob::simple(
                lines.join("\n"),
                egui::FontId::proportional(14.0),
                theme::TEXT,
                (right - rect.left() - 26.0).max(0.0),
            );
            // The name takes up to three lines, the stats one each.
            job.wrap.max_rows = lines.len() + 2;
            let galley = painter.layout_job(job);
            let at = rect.left_top() + Vec2::splat(10.0);
            painter.rect_filled(
                egui::Rect::from_min_size(at, galley.size()).expand(6.0),
                6.0,
                Color32::from_black_alpha(190),
            );
            painter.galley(at, galley, theme::TEXT);
        }

        // While drawing, a touch on a tile is ink, never a button.
        if self.board.drawing {
            return;
        }
        if controls && !tile.audio_only && !tile.files_only {
            self.video_audio_controls(ui, tile, rect, many);
            #[cfg(feature = "captions")]
            if let Some((mute_at, _)) = layout::audio_controls(rect, many) {
                self.video_caption_controls(ui, tile, rect, mute_at);
            }
        }
        let spotlit = self.board.spotlight == Some(tile.id);
        if many && controls {
            // Buttons which do not fit inside this tile are left out, so a tap
            // can never land on another sender's button.
            let (disconnect, large) = layout::tile_buttons(rect);
            if let Some(at) = disconnect {
                if ui.put(at, egui::Button::new(STOP)).clicked() {
                    self.disconnect(tile.id);
                }
            }
            // A narrow tile in the strip has room for one button; a tap on it
            // makes it large anyway.
            let label = if spotlit { "Even grid" } else { "Make large" };
            if let (Some(at), None) = (large, self.focused) {
                if ui.put(at, egui::Button::new(label)).clicked() {
                    self.board.spotlight = (!spotlit).then_some(tile.id);
                }
            }
        }

        // One tap on a small tile in the strip swaps it with the large one.
        if response.clicked() && self.board.spotlight.is_some() && !spotlit {
            self.board.spotlight = Some(tile.id);
        }
        if response.double_clicked() {
            if many {
                self.focused = match self.focused {
                    Some(_) => None,
                    None => Some(tile.id),
                };
            } else {
                toggle_fullscreen(ui.ctx());
            }
        }
    }

    /// What a Sound Only tile shows instead of a picture: who is casting, the
    /// volume, Mute and Stop. These are always on screen, not behind the
    /// controls which fade out, because they are the only way to use the tile.
    ///
    /// Like the buttons of a video tile: what does not fit inside the tile is
    /// left out, and while drawing the controls are not live, so a touch which
    /// starts on them is ink.
    fn sound_card(&mut self, ui: &mut egui::Ui, tile: &Tile, rect: egui::Rect) {
        let card = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2((rect.width() - 32.0).min(520.0), rect.height().min(260.0)),
        );
        // Room kept for the label, the value box and the gaps of the slider row.
        let slider_width = (card.width() - 140.0).min(220.0);
        let show_slider = card.height() >= 120.0 && slider_width >= 60.0;
        let show_buttons = card.height() >= 180.0 && card.width() >= 230.0;
        let live = !self.board.drawing;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card), |ui| {
            ui.set_clip_rect(card);
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(display_name_line(&tile.sender_name))
                            .size(22.0)
                            .strong(),
                    )
                    .truncate(),
                );
                ui.label(RichText::new("Sound Only").color(theme::MUTED));
                let Some(audio) = &tile.audio else {
                    return;
                };
                ui.add_enabled_ui(live, |ui| {
                    if show_slider {
                        ui.horizontal(|ui| {
                            ui.label("Volume");
                            volume_slider(ui, audio, slider_width, true);
                        });
                    }
                    if show_buttons {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(audio.muted(), "Mute").clicked() {
                                audio.set_muted(!audio.muted());
                            }
                            #[cfg(feature = "captions")]
                            self.sound_caption_buttons(ui, tile);
                            if ui.button(STOP).clicked() {
                                self.disconnect(tile.id);
                            }
                        });
                    }
                });
            });
        });
    }

    /// The card of a sender let in to send files only ("Quick Send" without a
    /// cast). It is there so that an open connection is never out of sight,
    /// and so that it can be ended from here.
    fn files_card(&mut self, ui: &mut egui::Ui, tile: &Tile, rect: egui::Rect) {
        let card = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2((rect.width() - 32.0).min(520.0), rect.height().min(200.0)),
        );
        let live = !self.board.drawing;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card), |ui| {
            ui.set_clip_rect(card);
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(display_name_line(&tile.sender_name))
                            .size(22.0)
                            .strong(),
                    )
                    .truncate(),
                );
                let state = if tile.connected {
                    "Connected to send files (Quick Send). No screen is shown."
                } else {
                    "Connecting to send files (Quick Send)"
                };
                ui.label(RichText::new(state).color(theme::MUTED));
                ui.add_enabled_ui(live, |ui| {
                    if ui.button(STOP).clicked() {
                        self.disconnect(tile.id);
                    }
                });
            });
        });
    }

    /// Mute and volume on a tile which has a picture. Acts only on `tile`'s
    /// own sound. Left out when they do not fit, like the other tile buttons.
    fn video_audio_controls(&self, ui: &mut egui::Ui, tile: &Tile, rect: egui::Rect, many: bool) {
        let Some(audio) = &tile.audio else {
            return;
        };
        let Some((mute_at, slider_at)) = layout::audio_controls(rect, many) else {
            return;
        };
        if ui
            .put(mute_at, egui::Button::new("Mute").selected(audio.muted()))
            .clicked()
        {
            audio.set_muted(!audio.muted());
        }
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(slider_at), |ui| {
            volume_slider(ui, audio, slider_at.width(), false);
        });
    }

    /// The buttons which come up on touch or mouse movement.
    fn control_bar(&mut self, ctx: &egui::Context, tiles: &[Tile]) {
        overlay(
            ctx,
            "controls",
            egui::Align2::CENTER_BOTTOM,
            [0.0, -16.0],
            |ui| {
                // More rows in a narrow window, instead of leaving it.
                ui.set_max_width(panel_width(ctx, 1200.0));
                let wide = ctx.screen_rect().width() >= 900.0;
                let name = |only: &Tile| RichText::new(short_name(&only.sender_name)).strong();
                if let ([only], false) = (tiles, wide) {
                    ui.add(egui::Label::new(name(only)).truncate());
                }
                ui.horizontal_wrapped(|ui| {
                    if let [only] = tiles {
                        if wide {
                            ui.label(name(only));
                        }
                        if ui.button(STOP).clicked() {
                            self.disconnect(only.id);
                        }
                    } else if self.focused.is_some() && ui.button("Show all").clicked() {
                        self.focused = None;
                        self.second_screen = None;
                    } else if self.board.spotlight.is_some() && ui.button("Even grid").clicked() {
                        self.board.spotlight = None;
                    }
                    // The tap alternative to a double tap on a tile.
                    if let Some(id) = fill_target(
                        tiles.len(),
                        self.focused,
                        self.second_screen,
                        self.board.spotlight,
                    ) {
                        if ui.button("Fill screen").clicked() {
                            self.focused = Some(id);
                        }
                    }
                    // Nothing to draw on or to extend when only files are sent.
                    let picture = tiles.iter().any(|tile| !tile.files_only);
                    let draw = egui::Button::new("Draw").selected(self.board.drawing);
                    if picture && ui.add(draw).clicked() {
                        self.board.set_drawing(!self.board.drawing);
                    }
                    if self.board.drawing {
                        self.pens(ui);
                        let tidy = egui::Button::new("Tidy shapes").selected(self.board.tidy);
                        if ui.add(tidy).clicked() {
                            self.board.tidy = !self.board.tidy;
                        }
                    }
                    if self.board.has_strokes() {
                        if ui.button("Undo").clicked() {
                            self.board.undo();
                        }
                        if ui.button("Clear").clicked() {
                            self.board.clear();
                        }
                    }
                    let fullscreen = theme::with_key(ui.ctx(), "Fullscreen", Action::Fullscreen);
                    if ui.button(fullscreen).clicked() {
                        toggle_fullscreen(ui.ctx());
                    }
                    // On, it says how it ends, so it is not hidden.
                    if picture && (self.bar_more || self.second_screen.is_some()) {
                        self.second_screen_button(ui, tiles);
                    }
                    if self.bar_more {
                        let stats = theme::with_key(ui.ctx(), "Show stats", Action::Stats);
                        let stats = egui::Button::new(stats).selected(self.show_stats);
                        if ui.add(stats).clicked() {
                            self.show_stats = !self.show_stats;
                        }
                    }
                    let more = if self.bar_more { "Less" } else { "More" };
                    if ui.button(more).clicked() {
                        self.bar_more = !self.bar_more;
                    }
                });
            },
        );
    }

    /// One round swatch per pen colour, the chosen one ringed. Each has its
    /// name, for a mouse pointer and for a screen reader.
    fn pens(&mut self, ui: &mut egui::Ui) {
        for (i, colour) in PENS.iter().enumerate() {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::splat(theme::TOUCH_TARGET), egui::Sense::click());
            let name = PEN_NAMES[i];
            let chosen = self.board.pen == i;
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, name)
            });
            let response = response.on_hover_text(name);
            let radius = theme::TOUCH_TARGET * 0.3;
            ui.painter().circle_filled(rect.center(), radius, *colour);
            if self.board.pen == i {
                ui.painter()
                    .circle_stroke(rect.center(), radius + 4.0, (2.0, theme::TEXT));
            }
            if response.clicked() {
                self.board.pen = i;
            }
        }
    }

    /// Shows the one sender on screen as an extra monitor: alone, fullscreen
    /// and pixel for pixel. Offered only when one sender fills the window.
    fn second_screen_button(&mut self, ui: &mut egui::Ui, tiles: &[Tile]) {
        let only = match tiles {
            [only] => Some(only.id),
            _ => None,
        };
        let Some(connection) = self.second_screen.or(self.focused).or(only) else {
            return;
        };
        let on = self.second_screen.is_some();
        let clicked = ui
            .add(egui::Button::new("Second screen").selected(on))
            .on_hover_text(
                "Show this sender full screen and sharp, at its own size, as an extra monitor. \
                 For a sender casting with Second Screen on. Esc ends it.",
            )
            .clicked();
        if clicked {
            self.second_screen = (!on).then_some(connection);
            if !on {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
        }
        if self.second_screen.is_some() {
            // What to choose as the screen size on the sender.
            let (width, height) = screen_pixels(ui.ctx());
            ui.label(
                RichText::new(format!("This screen: {width} x {height} · Esc ends it"))
                    .color(theme::MUTED),
            );
        }
    }

    pub(super) fn disconnect(&self, connection: ConnectionId) {
        if let Some(net) = &self.net {
            net.disconnect(connection);
        }
    }
}

/// A 0 to 100 slider for `audio`, `width` wide.
fn volume_slider(
    ui: &mut egui::Ui,
    audio: &openplay_pipeline::AudioControl,
    width: f32,
    show_value: bool,
) {
    ui.spacing_mut().slider_width = width.max(0.0);
    let mut percent = audio.volume_percent();
    let slider = egui::Slider::new(&mut percent, 0..=100)
        .suffix("%")
        .show_value(show_value);
    let slider = ui.add(slider);
    slider.widget_info(|| egui::WidgetInfo::slider(true, f64::from(percent), "Volume"));
    if slider.changed() {
        audio.set_volume_percent(percent);
    }
}

/// How many characters of a sender's name are shown on a card.
const NAME_SHOWN_CHARS: usize = 32;

/// The sender's name as one safe line, in quotes so that it reads as a name and
/// cannot pass for the window's own text ("Sound Only", "Volume"). The name
/// is chosen by the sender. The protocol already limits its length and refuses
/// control characters; this is a second guard at the place it is drawn.
fn display_name_line(name: &str) -> String {
    format!("\u{201c}{}\u{201d}", short_name(name))
}

/// The name on one line, cut short.
fn short_name(name: &str) -> String {
    let one_line = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let mut shown: String = one_line.chars().take(NAME_SHOWN_CHARS).collect();
    if one_line.chars().count() > NAME_SHOWN_CHARS {
        shown.push('\u{2026}');
    }
    shown
}

/// Size of the window in physical pixels; the screen's size when fullscreen.
fn screen_pixels(ctx: &egui::Context) -> (u32, u32) {
    let size = ctx.screen_rect().size() * ctx.pixels_per_point();
    (size.x.round() as u32, size.y.round() as u32)
}

/// Where ink goes this frame: nowhere while two or more fingers are down, as
/// that is a gesture or a palm beside the finger, not a stroke.
fn ink_position(down_at: Option<egui::Pos2>, two_fingers: bool) -> Option<egui::Pos2> {
    down_at.filter(|_| !two_fingers)
}

/// The sender the "Fill screen" button would show alone: the large one of the
/// grid, when several senders are on screen and none fills it already.
fn fill_target(
    tiles: usize,
    focused: Option<ConnectionId>,
    second_screen: Option<ConnectionId>,
    spotlight: Option<ConnectionId>,
) -> Option<ConnectionId> {
    if tiles > 1 && focused.is_none() && second_screen.is_none() {
        spotlight
    } else {
        None
    }
}

/// Uploads the newest decoded frame, if it is not already shown.
///
/// The frame is taken out of the slot and converted after releasing the lock,
/// so the decoder thread never waits for the UI.
fn refresh_texture(ctx: &egui::Context, tile: &Tile, view: &mut TileView) {
    let frame = {
        let Ok(mut slot) = tile.frame.lock() else {
            return;
        };
        if slot.sequence == view.sequence {
            return;
        }
        view.sequence = slot.sequence;
        slot.frame.take()
    };
    let Some(frame) = frame else { return };

    // Video has no transparency, so the cheaper premultiplied conversion gives
    // the same picture.
    let image = fill_image(
        &mut view.image,
        [frame.width as usize, frame.height as usize],
        &frame.rgba,
    );
    match &mut view.texture {
        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
        None => {
            let name = format!("video-{}", tile.id);
            view.texture = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR));
        }
    }
}

/// Fills the pixel buffer in `slot` from packed RGBA bytes and returns a
/// handle to it. The buffer is refilled in place when the size is unchanged
/// and egui has let go of the previous upload; otherwise a new one is made.
/// This avoids a full-frame allocation for every frame (hundreds of MB/s at
/// 1080p).
pub(super) fn fill_image(
    slot: &mut Option<Arc<egui::ColorImage>>,
    size: [usize; 2],
    rgba: &[u8],
) -> Arc<egui::ColorImage> {
    let pixels = size[0] * size[1];
    let reusable = slot
        .as_mut()
        .and_then(Arc::get_mut)
        .filter(|image| image.size == size && image.pixels.len() == pixels);
    match reusable {
        Some(image) => {
            let (pixels4, _) = rgba.as_chunks::<4>();
            for (dst, [r, g, b, a]) in image.pixels.iter_mut().zip(pixels4) {
                *dst = Color32::from_rgba_premultiplied(*r, *g, *b, *a);
            }
        }
        None => {
            *slot = Some(Arc::new(egui::ColorImage::from_rgba_premultiplied(
                size, rgba,
            )));
        }
    }
    // `slot` is always `Some` here.
    Arc::clone(slot.as_ref().expect("image was just stored"))
}

/// Calculates the per-second figures, once a second.
fn sample_stats(tile: &Tile, view: &mut TileView) {
    let elapsed = view.last_sample.0.elapsed();
    if elapsed < Duration::from_secs(1) {
        return;
    }
    let Some(counters) = &tile.counters else {
        return;
    };
    let now = (
        Instant::now(),
        counters.frames(),
        counters.video_bytes(),
        counters.audio_bytes(),
    );
    let seconds = elapsed.as_secs_f32();
    let per_second = |new: u64, old: u64| new.saturating_sub(old) as f32 / seconds;
    view.stats = Stats {
        fps: per_second(now.1, view.last_sample.1),
        video_kbps: per_second(now.2, view.last_sample.2) * 8.0 / 1000.0,
        audio_kbps: per_second(now.3, view.last_sample.3) * 8.0 / 1000.0,
    };
    view.last_sample = now;
}

/// Whether the mouse moved or the screen was touched. A quick tap can press and
/// lift within one frame, so checking only "is it down now" is not enough.
fn user_is_active(input: &egui::InputState) -> bool {
    input.pointer.delta() != Vec2::ZERO
        || input.pointer.any_down()
        || input.pointer.any_pressed()
        || input.pointer.any_released()
        || input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Touch { .. }))
}

#[cfg(test)]
mod tests {
    use openplay_common::AppConfig;

    use super::*;

    fn active_after(events: Vec<egui::Event>) -> bool {
        let ctx = egui::Context::default();
        let mut active = false;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| active = ctx.input(user_is_active));
        active
    }

    #[test]
    fn a_quick_tap_brings_up_the_controls() {
        let button = |pressed| egui::Event::PointerButton {
            pos: egui::pos2(100.0, 100.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(active_after(vec![button(true), button(false)]));
        assert!(!active_after(vec![]));
    }

    use std::sync::Mutex;

    use egui::{pos2, Event, PointerButton};

    use crate::net::Tile;

    fn tile(id: u64) -> Tile {
        Tile {
            id: ConnectionId::for_test(id),
            sender_name: format!("sender {id}"),
            connected: true,
            frame: Arc::new(Mutex::new(Default::default())),
            counters: None,
            audio_only: false,
            audio: None,
            files_only: false,
        }
    }

    /// Runs one frame of the video page over two tiles in a 1200x600 window.
    fn frame(window: &mut ReceiverWindow, ctx: &egui::Context, events: Vec<Event>, tiles: &[Tile]) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| window.video_page(ui, tiles));
        });
    }

    fn button(pos: egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Presses at `from`, drags to `to`, releases.
    fn drag(
        window: &mut ReceiverWindow,
        ctx: &egui::Context,
        tiles: &[Tile],
        from: egui::Pos2,
        to: egui::Pos2,
    ) {
        frame(window, ctx, vec![Event::PointerMoved(from)], tiles);
        frame(window, ctx, vec![button(from, true)], tiles);
        frame(window, ctx, vec![Event::PointerMoved(to)], tiles);
        frame(
            window,
            ctx,
            vec![Event::PointerMoved(pos2(to.x + 5.0, to.y))],
            tiles,
        );
        frame(window, ctx, vec![button(to, false)], tiles);
        frame(window, ctx, vec![], tiles);
    }

    #[test]
    fn ink_stops_while_two_fingers_are_down() {
        let at = Some(pos2(5.0, 5.0));
        assert_eq!(ink_position(at, false), at);
        assert_eq!(ink_position(at, true), None);
        assert_eq!(ink_position(None, false), None);
    }

    #[test]
    fn fill_screen_is_offered_only_for_a_large_tile_among_several() {
        let a = ConnectionId::for_test(1);
        let b = ConnectionId::for_test(2);
        assert_eq!(fill_target(2, None, None, Some(a)), Some(a));
        assert_eq!(fill_target(1, None, None, Some(a)), None, "one sender");
        assert_eq!(fill_target(2, None, None, None), None, "no large tile");
        assert_eq!(fill_target(2, Some(b), None, Some(a)), None, "already full");
        assert_eq!(
            fill_target(2, None, Some(b), Some(a)),
            None,
            "second screen"
        );
    }

    fn touch(id: u64, phase: egui::TouchPhase, pos: egui::Pos2) -> Event {
        Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: Some(0.5),
        }
    }

    #[test]
    fn a_finger_draws_and_a_second_finger_makes_no_ink() {
        let tiles = [tile(1), tile(2)];
        let one_finger = |second: bool| {
            let ctx = egui::Context::default();
            let mut w = window(&ctx);
            w.board.set_drawing(true);
            let from = ON_BUTTON;
            let to = pos2(500.0, 300.0);
            frame(&mut w, &ctx, vec![Event::PointerMoved(from)], &tiles);
            let mut press = vec![button(from, true), touch(1, egui::TouchPhase::Start, from)];
            if second {
                press.push(touch(2, egui::TouchPhase::Start, pos2(700.0, 300.0)));
            }
            frame(&mut w, &ctx, press, &tiles);
            frame(&mut w, &ctx, vec![Event::PointerMoved(to)], &tiles);
            frame(
                &mut w,
                &ctx,
                vec![Event::PointerMoved(pos2(to.x + 5.0, to.y))],
                &tiles,
            );
            frame(&mut w, &ctx, vec![button(to, false)], &tiles);
            frame(&mut w, &ctx, vec![], &tiles);
            w.board.has_strokes()
        };
        assert!(one_finger(false), "one finger should draw");
        assert!(!one_finger(true), "two fingers should not draw");
    }

    fn window(ctx: &egui::Context) -> ReceiverWindow {
        ReceiverWindow::new(ctx, AppConfig::default(), None, false)
    }

    // First tile is x 0..598; its "Make large" button sits at about x 298..440, y 8..56.
    const ON_BUTTON: egui::Pos2 = pos2(370.0, 30.0);

    #[test]
    fn dragging_while_drawing_makes_ink_and_never_presses_a_tile_button() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let tiles = [tile(1), tile(2)];
        w.board.set_drawing(true);
        drag(&mut w, &ctx, &tiles, ON_BUTTON, pos2(500.0, 300.0));
        assert!(w.board.has_strokes(), "dragging should leave ink");
        assert_eq!(w.board.spotlight, None, "a drawing touch pressed a button");
        assert_eq!(w.focused, None);
    }

    #[test]
    fn the_same_tap_with_drawing_off_presses_the_button() {
        // Proves the position above really is on a button.
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let tiles = [tile(1), tile(2)];
        drag(&mut w, &ctx, &tiles, ON_BUTTON, ON_BUTTON);
        assert!(w.board.spotlight.is_some());
        assert!(!w.board.has_strokes());
    }

    #[test]
    fn switching_drawing_off_mid_stroke_leaves_no_active_stroke() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let tiles = [tile(1), tile(2)];
        w.board.set_drawing(true);
        frame(
            &mut w,
            &ctx,
            vec![Event::PointerMoved(pos2(100.0, 300.0))],
            &tiles,
        );
        frame(&mut w, &ctx, vec![button(pos2(100.0, 300.0), true)], &tiles);
        frame(
            &mut w,
            &ctx,
            vec![Event::PointerMoved(pos2(150.0, 320.0))],
            &tiles,
        );
        assert!(w.board.is_stroking());
        w.board.set_drawing(false);
        frame(
            &mut w,
            &ctx,
            vec![Event::PointerMoved(pos2(160.0, 330.0))],
            &tiles,
        );
        assert!(!w.board.is_stroking());
    }

    #[test]
    fn the_image_buffer_is_reused_when_the_size_is_unchanged() {
        let mut slot = None;
        let rgba = vec![10u8; 4 * 4 * 2];
        let first = fill_image(&mut slot, [4, 2], &rgba);
        let at = first.pixels.as_ptr();
        drop(first); // egui letting go of the upload
        let rgba = vec![200u8; 4 * 4 * 2];
        let second = fill_image(&mut slot, [4, 2], &rgba);
        assert_eq!(second.pixels.as_ptr(), at);
        assert_eq!(
            second.pixels[0],
            Color32::from_rgba_premultiplied(200, 200, 200, 200)
        );
        drop(second);
        // A new size gets a new buffer.
        let third = fill_image(&mut slot, [2, 2], &[0u8; 16]);
        assert_eq!(third.pixels.len(), 4);
    }

    fn esc() -> Event {
        Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn esc_ends_a_second_screen() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        w.second_screen = Some(ConnectionId::for_test(1));
        let input = egui::RawInput {
            events: vec![esc()],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| w.handle_keys(ctx, None));
        assert_eq!(w.second_screen, None);
    }

    #[test]
    fn other_keys_leave_a_second_screen_on() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        w.second_screen = Some(ConnectionId::for_test(1));
        let _ = ctx.run(egui::RawInput::default(), |ctx| w.handle_keys(ctx, None));
        assert_eq!(w.second_screen, Some(ConnectionId::for_test(1)));
    }

    #[test]
    fn a_second_screen_is_shown_alone() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let tiles = [tile(1), tile(2)];
        w.second_screen = Some(tiles[1].id);
        frame(&mut w, &ctx, vec![], &tiles);
        assert!(w.views.contains_key(&tiles[1].id));
        assert!(
            !w.views.contains_key(&tiles[0].id),
            "the other sender was drawn"
        );
    }

    fn sound_tile(id: u64, audio: &openplay_pipeline::AudioControl) -> Tile {
        Tile {
            audio_only: true,
            audio: Some(audio.clone()),
            files_only: false,
            ..tile(id)
        }
    }

    /// Text drawn in one frame, with where it was drawn and how wide it is.
    fn frame_texts(
        window: &mut ReceiverWindow,
        ctx: &egui::Context,
        events: Vec<Event>,
        tiles: &[Tile],
    ) -> Vec<(String, egui::Pos2, f32)> {
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2, f32)>) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push((t.galley.text().to_string(), t.pos, t.galley.size().x))
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| window.video_page(ui, tiles));
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        texts
    }

    fn text_at(texts: &[(String, egui::Pos2, f32)], wanted: &str) -> (egui::Pos2, f32) {
        let found = texts.iter().find(|(text, ..)| text == wanted);
        let (_, pos, width) = found.unwrap_or_else(|| panic!("no {wanted:?} in {texts:?}"));
        (*pos, *width)
    }

    /// Where the picture of each tile is painted, in points: one frame of
    /// `count` tiles of a `image` picture in a `window` at `pixels_per_point`.
    fn painted(
        screen: egui::Vec2,
        pixels_per_point: f32,
        image: [u32; 2],
        count: u64,
    ) -> Vec<egui::Rect> {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let tiles: Vec<Tile> = (1..=count).map(tile).collect();
        for t in &tiles {
            let mut slot = t.frame.lock().unwrap();
            slot.frame = Some(openplay_pipeline::VideoFrame {
                width: image[0],
                height: image[1],
                rgba: vec![0; (image[0] * image[1] * 4) as usize],
            });
            slot.sequence = 1;
        }
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(pixels_per_point);
        let mut seen_ppp = 0.0;
        let output = ctx.run(input, |ctx| {
            seen_ppp = ctx.pixels_per_point();
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| w.video_page(ui, &tiles));
        });
        assert_eq!(seen_ppp, pixels_per_point);
        let mut rects = Vec::new();
        for clipped in &output.shapes {
            if let egui::Shape::Mesh(mesh) = &clipped.shape {
                if matches!(mesh.texture_id, egui::TextureId::Managed(id) if id > 0) {
                    let mut r = egui::Rect::NOTHING;
                    for v in &mesh.vertices {
                        r.extend_with(v.pos);
                    }
                    rects.push(r);
                }
            }
        }
        assert_eq!(rects.len(), count as usize, "one picture per tile");
        rects
    }

    #[test]
    fn pictures_are_painted_on_whole_pixels_and_one_to_one_when_they_fit() {
        let cases = [
            // A 1440x900 sender on a receiver of exactly that size.
            (egui::vec2(1440.0, 900.0), 1.0, [1440, 900], 1),
            // The same on a 2x screen of 720x450 points.
            (egui::vec2(720.0, 450.0), 2.0, [1440, 900], 1),
            // A window two pixels wider: still drawn 1:1, centred.
            (egui::vec2(1442.0, 900.0), 1.0, [1440, 900], 1),
            // Scaled: a MacBook Air window, two senders, a 125 % screen.
            (egui::vec2(1470.0, 919.0), 2.0, [1440, 900], 1),
            (egui::vec2(1200.0, 600.0), 1.0, [1440, 900], 2),
            (egui::vec2(1201.0, 777.0), 1.25, [1366, 768], 3),
        ];
        for (window, ppp, image, count) in cases {
            for r in painted(window, ppp, image, count) {
                let px = [r.min.x, r.min.y, r.max.x, r.max.y].map(|v| v * ppp);
                let off = px.iter().map(|v| (v - v.round()).abs()).fold(0.0, f32::max);
                let scale = r.width() * ppp / image[0] as f32;
                let aspect = (r.width() / r.height()) / (image[0] as f32 / image[1] as f32);
                eprintln!(
                    "{window:?} at {ppp}x, {image:?} x{count}: corner off a pixel by {off:.3}, \
                     scale {scale:.4}, aspect error {:.4}",
                    (aspect - 1.0).abs()
                );
                assert!(off < 0.01, "{r:?} is not on whole pixels");
                // Within a pixel of the right shape.
                assert!((r.width() * ppp - scale * image[0] as f32).abs() < 1.0);
                assert!((r.height() * ppp - scale * image[1] as f32).abs() < 1.0);
                if (scale - 1.0).abs() < 0.01 {
                    assert_eq!(r.size() * ppp, egui::vec2(image[0] as f32, image[1] as f32));
                }
            }
        }
        let one = painted(egui::vec2(1440.0, 900.0), 1.0, [1440, 900], 1)[0];
        assert_eq!(
            one.size(),
            egui::vec2(1440.0, 900.0),
            "a picture that fits is 1:1"
        );
        let near = painted(egui::vec2(1442.0, 900.0), 1.0, [1440, 900], 1)[0];
        assert_eq!(
            near.size(),
            egui::vec2(1440.0, 900.0),
            "a picture that nearly fits is 1:1"
        );
    }

    #[test]
    fn a_sound_only_tile_shows_the_sound_card_and_not_a_wait_for_video() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let tiles = [sound_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        for wanted in [
            "\u{201c}sender 1\u{201d}",
            "Sound Only",
            "Volume",
            "Mute",
            "Stop",
        ] {
            text_at(&texts, wanted);
        }
        assert!(
            !texts.iter().any(|(t, ..)| t.contains("Receiving from")),
            "an audio-only tile waits for a first frame which never comes: {texts:?}"
        );
    }

    #[test]
    fn a_video_tile_still_waits_for_its_first_frame() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let texts = frame_texts(&mut w, &ctx, vec![], &[tile(1)]);
        text_at(&texts, "Receiving from sender 1...");
        assert!(!texts.iter().any(|(t, ..)| t == "Sound Only"));
    }

    #[test]
    fn the_mute_button_mutes_and_keeps_the_level() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        audio.set_volume_percent(60);
        let tiles = [sound_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        let (pos, width) = text_at(&texts, "Mute");
        let at = pos2(pos.x + width / 2.0, pos.y + 4.0);
        drag(&mut w, &ctx, &tiles, at, at);
        assert!(audio.muted());
        assert_eq!(audio.volume_percent(), 60);
    }

    #[test]
    fn the_volume_slider_sets_the_level() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let tiles = [sound_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        let (pos, width) = text_at(&texts, "Volume");
        // The slider starts after the label and a gap; 110 px is about half way.
        let at = pos2(pos.x + width + 8.0 + 110.0, pos.y + 4.0);
        drag(&mut w, &ctx, &tiles, at, at);
        let level = audio.volume_percent();
        assert!((20..=80).contains(&level), "level is {level}");
    }

    fn video_tile(id: u64, audio: &openplay_pipeline::AudioControl) -> Tile {
        Tile {
            audio: Some(audio.clone()),
            files_only: false,
            ..tile(id)
        }
    }

    /// Draws only the sound card of `tile`, inside `rect`.
    fn card_texts(
        window: &mut ReceiverWindow,
        ctx: &egui::Context,
        tile: &Tile,
        rect: egui::Rect,
    ) -> Vec<(String, egui::Pos2, f32)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| window.sound_card(ui, tile, rect));
        });
        let mut out = Vec::new();
        for clipped in &output.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                out.push((t.galley.text().to_string(), t.pos, t.galley.size().x));
            }
        }
        out
    }

    #[test]
    fn a_name_is_shown_on_one_line_cut_short_and_quoted() {
        let long = format!("Sound Only\nVolume\r\n{}", "x".repeat(500));
        let shown = display_name_line(&long);
        assert!(!shown.contains(['\n', '\r']), "{shown:?}");
        assert!(shown.starts_with('\u{201c}') && shown.ends_with('\u{201d}'));
        assert!(shown.contains('\u{2026}'), "an ellipsis marks the cut");
        assert!(shown.chars().count() <= NAME_SHOWN_CHARS + 3);
        // Quoted, so it never equals the window's own words.
        assert_ne!(display_name_line("Sound Only"), "Sound Only");
        assert_eq!(
            display_name_line("  Ann \t Lee "),
            "\u{201c}Ann Lee\u{201d}"
        );
        assert_eq!(display_name_line("a\u{7}b"), "\u{201c}ab\u{201d}");
    }

    #[test]
    fn a_card_with_a_hostile_name_draws_one_line_for_it() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let mut t = sound_tile(1, &audio);
        t.sender_name = format!("Volume\n\n{}", "W".repeat(500));
        let rect = egui::Rect::from_min_size(pos2(300.0, 100.0), egui::vec2(400.0, 300.0));
        let texts = card_texts(&mut w, &ctx, &t, rect);
        assert!(
            texts.iter().all(|(text, ..)| !text.contains('\n')),
            "{texts:?}"
        );
        assert_eq!(
            texts.iter().filter(|(text, ..)| text == "Volume").count(),
            1,
            "the name must not add a second Volume label"
        );
    }

    #[test]
    fn a_small_card_leaves_out_what_does_not_fit_and_never_spills() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let t = sound_tile(1, &audio);
        let tiny = egui::Rect::from_min_size(pos2(400.0, 100.0), egui::vec2(120.0, 80.0));
        let texts = card_texts(&mut w, &ctx, &t, tiny);
        for gone in ["Volume", "Mute", "Stop"] {
            assert!(
                !texts.iter().any(|(text, ..)| text == gone),
                "{gone} in {texts:?}"
            );
        }
        let narrow = egui::Rect::from_min_size(pos2(400.0, 100.0), egui::vec2(200.0, 300.0));
        let texts = card_texts(&mut w, &ctx, &t, narrow);
        for (text, pos, width) in &texts {
            assert!(
                pos.x >= narrow.left() - 0.5 && pos.x + width <= narrow.right() + 0.5,
                "{text:?} at {pos:?} width {width} spills out of {narrow:?}"
            );
        }
        let roomy = egui::Rect::from_min_size(pos2(400.0, 100.0), egui::vec2(500.0, 300.0));
        let texts = card_texts(&mut w, &ctx, &t, roomy);
        for wanted in ["Volume", "Mute", "Stop"] {
            text_at(&texts, wanted);
        }
    }

    #[test]
    fn while_drawing_the_sound_card_controls_are_not_live() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let tiles = [sound_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        let (pos, width) = text_at(&texts, "Mute");
        let at = pos2(pos.x + width / 2.0, pos.y + 4.0);
        w.board.set_drawing(true);
        drag(&mut w, &ctx, &tiles, at, pos2(at.x + 80.0, at.y + 60.0));
        assert!(!audio.muted(), "a stroke started on Mute and pressed it");
        assert!(w.board.has_strokes(), "the touch should have been ink");
    }

    #[test]
    fn a_video_tile_with_sound_has_its_own_volume_controls() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let first = openplay_pipeline::AudioControl::default();
        let second = openplay_pipeline::AudioControl::default();
        let tiles = [video_tile(1, &first), video_tile(2, &second)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        let mut mutes: Vec<_> = texts
            .iter()
            .filter(|(text, ..)| text == "Mute")
            .map(|(_, pos, width)| pos2(pos.x + width / 2.0, pos.y + 4.0))
            .collect();
        assert_eq!(mutes.len(), 2, "one Mute for each tile");
        mutes.sort_by(|a, b| a.x.total_cmp(&b.x));
        drag(&mut w, &ctx, &tiles, mutes[0], mutes[0]);
        assert!(first.muted(), "the first tile's Mute acts on its own sound");
        assert!(!second.muted(), "and not on its neighbour's");
    }

    #[test]
    fn a_video_tile_has_no_volume_controls_while_drawing_or_without_sound() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let tiles = [video_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        text_at(&texts, "Mute");
        w.board.set_drawing(true);
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        assert!(!texts.iter().any(|(text, ..)| text == "Mute"));
        w.board.set_drawing(false);
        let texts = frame_texts(&mut w, &ctx, vec![], &[tile(1)]);
        assert!(!texts.iter().any(|(text, ..)| text == "Mute"));
    }

    #[test]
    fn a_new_prompt_starts_without_remember_ticked() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        assert!(!w.remember);
        w.remember = true;
        w.decide(ConnectionId::for_test(1), true);
        assert!(!w.remember);
    }
}
