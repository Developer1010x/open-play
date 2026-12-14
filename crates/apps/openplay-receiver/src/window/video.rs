//! The senders' video: the grid of tiles, the controls which come up over it
//! on touch (spotlight, remove, draw), and the stats.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, RichText, Vec2};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::annotate::PENS;
use super::{is_fullscreen, layout, overlay, toggle_fullscreen, ReceiverWindow};
use crate::net::Tile;

/// Controls stay over the video for this long after the mouse stops.
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(5);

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
                picture = if self.second_screen == Some(tile.id) {
                    layout::unscaled(rect, size, ui.ctx().pixels_per_point())
                } else {
                    let scale = (rect.width() / size.x).min(rect.height() / size.y);
                    egui::Rect::from_center_size(rect.center(), size * scale)
                };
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
            // A Sound Only sender has no picture to wait for.
            None if tile.audio_only => self.sound_card(ui, tile, rect),
            // Joined, but the first frame is still on the way.
            None => {
                let state = if tile.connected {
                    "Receiving from"
                } else {
                    "Connecting to"
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{state} {}...", tile.sender_name),
                    egui::FontId::proportional(18.0),
                    theme::MUTED,
                );
            }
        }
        self.board.paint(&painter, tile.id, picture);
        if self.board.drawing {
            let down_at = response
                .is_pointer_button_down_on()
                .then(|| response.interact_pointer_pos())
                .flatten();
            self.board.pointer(tile.id, picture, down_at);
        }

        if many {
            lines.insert(0, tile.sender_name.clone());
        }
        if !lines.is_empty() {
            let galley = painter.layout_no_wrap(
                lines.join("\n"),
                egui::FontId::proportional(14.0),
                theme::TEXT,
            );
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
        let spotlit = self.board.spotlight == Some(tile.id);
        if many && controls {
            // Buttons which do not fit inside this tile are left out, so a tap
            // can never land on another sender's button.
            let (disconnect, large) = layout::tile_buttons(rect);
            if let Some(at) = disconnect {
                if ui.put(at, egui::Button::new("Disconnect")).clicked() {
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
    /// volume, Mute and Disconnect. These are always on screen, not behind the
    /// controls which fade out, because they are the only way to use the tile.
    fn sound_card(&self, ui: &mut egui::Ui, tile: &Tile, rect: egui::Rect) {
        let card = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(rect.width().min(520.0), rect.height().min(260.0)),
        );
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(card), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(&tile.sender_name).size(22.0).strong());
                ui.label(RichText::new("Sound Only").color(theme::MUTED));
                let Some(audio) = &tile.audio else {
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label("Volume");
                    ui.spacing_mut().slider_width = 220.0;
                    let mut percent = audio.volume_percent();
                    if ui
                        .add(egui::Slider::new(&mut percent, 0..=100).suffix("%"))
                        .changed()
                    {
                        audio.set_volume_percent(percent);
                    }
                });
                ui.horizontal(|ui| {
                    if ui.selectable_label(audio.muted(), "Mute").clicked() {
                        audio.set_muted(!audio.muted());
                    }
                    if ui.button("Disconnect").clicked() {
                        self.disconnect(tile.id);
                    }
                });
            });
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
                ui.horizontal(|ui| {
                    if let [only] = tiles {
                        ui.label(RichText::new(&only.sender_name).strong());
                        if ui.button("Disconnect").clicked() {
                            self.disconnect(only.id);
                        }
                        ui.separator();
                    } else if self.focused.is_some() && ui.button("Show all").clicked() {
                        self.focused = None;
                        self.second_screen = None;
                    } else if self.board.spotlight.is_some() && ui.button("Even grid").clicked() {
                        self.board.spotlight = None;
                    }
                    if ui.selectable_label(self.board.drawing, "Draw").clicked() {
                        self.board.set_drawing(!self.board.drawing);
                    }
                    if self.board.drawing {
                        self.pens(ui);
                        if ui
                            .selectable_label(self.board.tidy, "Tidy shapes")
                            .clicked()
                        {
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
                    ui.separator();
                    self.second_screen_button(ui, tiles);
                    if ui.button("Fullscreen (F11)").clicked() {
                        toggle_fullscreen(ui.ctx());
                    }
                    if ui.selectable_label(self.show_stats, "Stats (S)").clicked() {
                        self.show_stats = !self.show_stats;
                    }
                });
            },
        );
    }

    /// One round swatch per pen colour, the chosen one ringed.
    fn pens(&mut self, ui: &mut egui::Ui) {
        for (i, colour) in PENS.iter().enumerate() {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::splat(theme::TOUCH_TARGET), egui::Sense::click());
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
            .selectable_label(on, "Second screen")
            .on_hover_text(
                "Show this sender full screen, pixel for pixel, as an extra monitor. \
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
        ui.separator();
    }

    pub(super) fn disconnect(&self, connection: ConnectionId) {
        if let Some(net) = &self.net {
            net.disconnect(connection);
        }
    }
}

/// Size of the window in physical pixels; the screen's size when fullscreen.
fn screen_pixels(ctx: &egui::Context) -> (u32, u32) {
    let size = ctx.screen_rect().size() * ctx.pixels_per_point();
    (size.x.round() as u32, size.y.round() as u32)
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
fn fill_image(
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
        let _ = ctx.run(input, |ctx| w.handle_keys(ctx));
        assert_eq!(w.second_screen, None);
    }

    #[test]
    fn other_keys_leave_a_second_screen_on() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        w.second_screen = Some(ConnectionId::for_test(1));
        let _ = ctx.run(egui::RawInput::default(), |ctx| w.handle_keys(ctx));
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

    #[test]
    fn a_sound_only_tile_shows_the_sound_card_and_not_a_wait_for_video() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx);
        let audio = openplay_pipeline::AudioControl::default();
        let tiles = [sound_tile(1, &audio)];
        let texts = frame_texts(&mut w, &ctx, vec![], &tiles);
        for wanted in ["sender 1", "Sound Only", "Volume", "Mute", "Disconnect"] {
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
