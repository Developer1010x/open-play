//! The caption toggle and the caption band over a tile (slice 3 of #117).
//!
//! Built only with the `captions` feature. The window has a [`CaptionHub`]
//! only if the app gave it a provider; the real app gives none in this slice,
//! so nothing here is ever drawn.
//!
//! - The toggle is a text-labelled button next to Mute, as large as its
//!   neighbours, so it is reachable by touch and by keyboard (Tab, Space).
//! - The band is plain egui text: large light text on an opaque dark band, two
//!   lines at most, with a label that says the captions are automatic, may be
//!   wrong and are on **for this device**, so the people in the room can see
//!   it. The text is never markup, a link or a window title.
//! - Not offered when `room_mode` is on. Who may switch captions on in a shared
//!   room is an open owner decision (design note, section 14), so this stays
//!   conservative until it is made.

use std::sync::Arc;

use egui::{Color32, Rect};

use super::ReceiverWindow;
use crate::captions::{CaptionHub, CaptionProvider, Phase};
use crate::net::Tile;

/// Gap kept between buttons and the tile's edge (as in `layout.rs`).
const EDGE: f32 = 8.0;
const CAPTIONS_W: f32 = 110.0;
const SIZE_W: f32 = 140.0;
/// Opaque, so the picture or the sound card behind never lowers the contrast.
const BAND: Color32 = Color32::from_rgb(8, 8, 10);
const BAND_TEXT: Color32 = Color32::from_rgb(250, 250, 250);
const BAND_LABEL: Color32 = Color32::from_rgb(200, 204, 214);

/// How large the caption text is. Session only, never saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TextSize {
    fn points(self) -> f32 {
        match self {
            TextSize::Small => 22.0,
            TextSize::Medium => 30.0,
            TextSize::Large => 40.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            TextSize::Small => "Small",
            TextSize::Medium => "Medium",
            TextSize::Large => "Large",
        }
    }

    fn next(self) -> Self {
        match self {
            TextSize::Small => TextSize::Medium,
            TextSize::Medium => TextSize::Large,
            TextSize::Large => TextSize::Small,
        }
    }
}

/// Where the Captions button and the text size button go, to the left of
/// `mute` and inside `tile`. One which does not fit is left out, like the
/// other tile buttons.
fn caption_buttons(tile: Rect, mute: Rect) -> (Option<Rect>, Option<Rect>) {
    let size = |right: f32, w: f32| {
        Rect::from_min_size(
            egui::pos2(right - w, mute.top()),
            egui::vec2(w, mute.height()),
        )
    };
    let fits = |r: Rect| r.min.x >= tile.min.x + EDGE;
    let captions = size(mute.left() - EDGE, CAPTIONS_W);
    let sized = size(captions.left() - EDGE, SIZE_W);
    let first = fits(captions).then_some(captions);
    let second = (first.is_some() && fits(sized)).then_some(sized);
    (first, second)
}

impl ReceiverWindow {
    /// Gives the window a caption engine provider. Only tests and a future
    /// build with a real engine call this; the app does not.
    pub fn with_caption_provider(
        mut self,
        ctx: &egui::Context,
        provider: Arc<dyn CaptionProvider>,
    ) -> Self {
        let ctx = ctx.clone();
        self.captions = Some(CaptionHub::new(
            provider,
            Arc::new(move || ctx.request_repaint()),
        ));
        self
    }

    /// Whether `tile` gets a Captions toggle: there is a provider, this is not
    /// a room (see the module note) and the tile has sound, which it has only
    /// after the sender was let in.
    fn captions_offered(&self, tile: &Tile) -> bool {
        self.captions.is_some() && !self.config.room_mode && tile.audio.is_some()
    }

    /// Called once a frame with the tiles on screen: a tile which went away
    /// takes its captions with it.
    pub(super) fn sync_captions(&mut self, tiles: &[Tile]) {
        if let Some(hub) = &mut self.captions {
            hub.sync(tiles);
        }
    }

    fn toggle_captions(&mut self, tile: &Tile) {
        let Some(hub) = &mut self.captions else {
            return;
        };
        if hub.is_on(tile.id) {
            hub.disable(tile.id);
        } else {
            // A tile with no sound refuses; the button is not shown then.
            let _ = hub.enable(tile);
        }
    }

    fn captions_are_on(&self, tile: &Tile) -> bool {
        self.captions.as_ref().is_some_and(|h| h.is_on(tile.id))
    }

    /// Captions and text size buttons of a video tile, left of its Mute.
    pub(super) fn video_caption_controls(
        &mut self,
        ui: &mut egui::Ui,
        tile: &Tile,
        tile_rect: Rect,
        mute: Rect,
    ) {
        if !self.captions_offered(tile) {
            return;
        }
        let (captions, size) = caption_buttons(tile_rect, mute);
        let on = self.captions_are_on(tile);
        if let Some(at) = captions {
            if ui
                .put(at, egui::Button::new("Captions").selected(on))
                .clicked()
            {
                self.toggle_captions(tile);
            }
        }
        if let (true, Some(at)) = (on, size) {
            let label = format!("Text: {}", self.caption_size.label());
            if ui.put(at, egui::Button::new(label)).clicked() {
                self.caption_size = self.caption_size.next();
            }
        }
    }

    /// The same buttons inside the row of a Sound Only card.
    pub(super) fn sound_caption_buttons(&mut self, ui: &mut egui::Ui, tile: &Tile) {
        if !self.captions_offered(tile) {
            return;
        }
        let on = self.captions_are_on(tile);
        if ui.selectable_label(on, "Captions").clicked() {
            self.toggle_captions(tile);
        }
        if on
            && ui
                .button(format!("Text: {}", self.caption_size.label()))
                .clicked()
        {
            self.caption_size = self.caption_size.next();
        }
    }

    /// The band over the bottom of `rect`: a label, then the caption lines.
    /// Drawn before the ink, so a pen stroke stays on top of it.
    pub(super) fn paint_captions(&self, painter: &egui::Painter, tile: &Tile, rect: Rect) {
        if self.config.room_mode {
            return;
        }
        let Some(state) = self.captions.as_ref().and_then(|h| h.state(tile.id)) else {
            return;
        };
        let pad = 10.0;
        let width = (rect.width() - 2.0 * pad).max(1.0);
        let label_font = egui::FontId::proportional(15.0);
        let text_font = egui::FontId::proportional(self.caption_size.points());

        let (label, body) = match (state.phase, state.notice) {
            (_, Some(notice)) => (notice.text().to_string(), String::new()),
            (Phase::Starting, _) => (
                "Captions starting (this device). Automatic captions, may be wrong".to_string(),
                String::new(),
            ),
            _ => (
                "Captions on (this device). Automatic captions, may be wrong".to_string(),
                state.lines.join(" "),
            ),
        };
        let label = layout(painter, label, label_font, BAND_LABEL, width, 2);
        let body =
            (!body.is_empty()).then(|| layout(painter, body, text_font, BAND_TEXT, width, 2));

        let height = 2.0 * pad + label.size().y + body.as_ref().map_or(0.0, |b| b.size().y + 4.0);
        let band = Rect::from_min_max(
            egui::pos2(rect.left(), (rect.bottom() - height).max(rect.top())),
            rect.right_bottom(),
        );
        painter.rect_filled(band, 0.0, BAND);
        let mut at = band.left_top() + egui::vec2(pad, pad);
        let step = label.size().y + 4.0;
        painter.galley(at, label, BAND_LABEL);
        if let Some(body) = body {
            at.y += step;
            painter.galley(at, body, BAND_TEXT);
        }
    }
}

/// Plain text only, wrapped to `width` and cut at `rows` rows.
fn layout(
    painter: &egui::Painter,
    text: String,
    font: egui::FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text, font, color, width);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_stay_inside_the_tile_or_are_left_out() {
        let tile = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(900.0, 300.0));
        let mute = Rect::from_min_size(egui::pos2(700.0, 58.0), egui::vec2(84.0, 48.0));
        let (c, s) = caption_buttons(tile, mute);
        let (c, s) = (c.unwrap(), s.unwrap());
        assert!(tile.contains_rect(c) && tile.contains_rect(s));
        assert!(!c.intersects(mute) && !s.intersects(mute) && !c.intersects(s));
        let narrow = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(300.0, 300.0));
        let mute = Rect::from_min_size(egui::pos2(200.0, 58.0), egui::vec2(84.0, 48.0));
        assert_eq!(caption_buttons(narrow, mute), (None, None));
    }

    use crate::captions::{CaptionUnavailable, Phase};
    use openplay_captions::{CaptionEngine, FakeEngine};
    use openplay_common::AppConfig;
    use openplay_signaling::ConnectionId;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const FULL_WINDOW: usize = 2 * 16_000;

    struct Fake;
    impl CaptionProvider for Fake {
        fn start(&self) -> Result<Box<dyn CaptionEngine>, CaptionUnavailable> {
            Ok(Box::new(
                FakeEngine::new().on_samples(FULL_WINDOW, &["hello \u{202E}there\u{7}"]),
            ))
        }
    }

    fn sound_tile(id: u64, sound: bool) -> Tile {
        Tile {
            id: ConnectionId::for_test(id),
            sender_name: format!("sender {id}"),
            connected: true,
            frame: Arc::new(Mutex::new(Default::default())),
            counters: None,
            audio_only: true,
            audio: sound.then(openplay_pipeline::AudioControl::default),
        }
    }

    fn texts(w: &mut ReceiverWindow, ctx: &egui::Context, tiles: &[Tile]) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| w.video_page(ui, tiles));
        });
        let mut all = Vec::new();
        for c in &out.shapes {
            collect(&c.shape, &mut all);
        }
        all
    }

    fn window(ctx: &egui::Context, config: AppConfig, provider: bool) -> ReceiverWindow {
        let w = ReceiverWindow::new(ctx, config, None, false);
        if provider {
            w.with_caption_provider(ctx, Arc::new(Fake))
        } else {
            w
        }
    }

    #[test]
    fn the_real_app_has_no_provider_and_shows_nothing() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, AppConfig::default(), false);
        let tiles = [sound_tile(1, true)];
        let shown = texts(&mut w, &ctx, &tiles);
        assert!(shown.iter().any(|t| t == "Mute"), "{shown:?}");
        assert!(!shown.iter().any(|t| t.contains("aption")), "{shown:?}");
    }

    #[test]
    fn the_toggle_is_offered_with_a_provider_and_sound_only() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, AppConfig::default(), true);
        let shown = texts(&mut w, &ctx, &[sound_tile(1, true)]);
        assert!(shown.iter().any(|t| t == "Captions"), "{shown:?}");
        // No sound yet (no pipeline): nothing to caption, no button.
        let shown = texts(&mut w, &ctx, &[sound_tile(2, false)]);
        assert!(!shown.iter().any(|t| t == "Captions"), "{shown:?}");
    }

    #[test]
    fn room_mode_offers_no_toggle_and_draws_no_band() {
        let ctx = egui::Context::default();
        let config = AppConfig {
            room_mode: true,
            ..AppConfig::default()
        };
        let mut w = window(&ctx, config, true);
        let tile = sound_tile(1, true);
        // Even with captions forced on, a room draws nothing.
        w.captions.as_mut().unwrap().enable(&tile).unwrap();
        let shown = texts(&mut w, &ctx, &[tile]);
        assert!(!shown.iter().any(|t| t.contains("aption")), "{shown:?}");
    }

    #[test]
    fn the_band_is_labelled_and_shows_only_sanitised_text() {
        let ctx = egui::Context::default();
        let mut w = window(&ctx, AppConfig::default(), true);
        let tile = sound_tile(1, true);
        w.toggle_captions(&tile);
        let end = Instant::now() + Duration::from_secs(5);
        while w.captions.as_ref().unwrap().state(tile.id).unwrap().phase != Phase::On {
            assert!(Instant::now() < end, "engine never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        let tap = w.captions.as_ref().unwrap().tap_of(tile.id).unwrap();
        tap(&vec![0.2; FULL_WINDOW]);
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let shown = texts(&mut w, &ctx, std::slice::from_ref(&tile));
            if shown.iter().any(|t| t == "hello there") {
                assert!(
                    shown.iter().any(|t| t.contains("Captions on (this device)")
                        && t.contains("Automatic captions, may be wrong")),
                    "{shown:?}"
                );
                break;
            }
            assert!(Instant::now() < end, "no caption text: {shown:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Toggling off removes the band and the text.
        w.toggle_captions(&tile);
        let shown = texts(&mut w, &ctx, std::slice::from_ref(&tile));
        assert!(!shown.iter().any(|t| t.contains("hello")), "{shown:?}");
        assert!(
            !shown.iter().any(|t| t.contains("this device")),
            "{shown:?}"
        );
    }

    #[test]
    fn text_sizes_cycle_and_grow() {
        assert!(TextSize::Small.points() < TextSize::Medium.points());
        assert!(TextSize::Medium.points() < TextSize::Large.points());
        assert_eq!(TextSize::Large.next(), TextSize::Small);
        assert_eq!(TextSize::default(), TextSize::Medium);
    }
}
