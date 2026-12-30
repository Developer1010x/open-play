//! The caption toggle and the caption band over a tile (slice 3 of #117).
//!
//! Built only with the `captions` feature. The window has a [`CaptionHub`]
//! only if the app gave it a provider, which it does only with
//! `captions-whisper`; otherwise nothing here is drawn.
//!
//! - The toggle is a text-labelled button next to Mute, as large as its
//!   neighbours, so it is reachable by touch and by keyboard (Tab, Space).
//! - The band is plain egui text: large light text on an opaque dark band, two
//!   lines at most, with a label that says the captions are automatic, may be
//!   wrong and are on **for this device**, so the people in the room can see
//!   it. The text is never markup, a link or a window title.
//! - The "Download model" step (slice 4) is one panel at the bottom of the
//!   window. It exists only with a provider **and** a [`ModelInstaller`] (the
//!   real app gives both only with `captions-whisper`), only while no model
//!   file is in place, and only next to a tile that could have captions. It is
//!   two clicks: "Download model" shows the size and the source, "Download"
//!   starts. Nothing downloads by itself, and turning captions on does not
//!   start it.
//! - Not offered when `room_mode` is on. Who may switch captions on in a shared
//!   room is an open owner decision (design note, section 14), so this stays
//!   conservative until it is made.

use std::sync::Arc;

use egui::{Color32, Rect};

use openplay_ui as theme;

use super::ReceiverWindow;
use crate::captions::{CaptionHub, CaptionProvider, Phase};
use crate::captions_model::{ModelInstaller, ModelSetup, Stage};
use crate::net::Tile;

/// Gap kept between buttons and the tile's edge (as in `layout.rs`).
const EDGE: f32 = 8.0;
const CAPTIONS_W: f32 = 110.0;
const SIZE_W: f32 = 140.0;
/// Opaque, so the picture or the sound card behind never lowers the contrast.
const BAND: Color32 = Color32::from_rgb(8, 8, 10);
const BAND_TEXT: Color32 = Color32::from_rgb(250, 250, 250);
const BAND_LABEL: Color32 = Color32::from_rgb(200, 204, 214);

const PANEL_W: f32 = 520.0;

/// What a click on the model panel asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelAction {
    Ask,
    Start,
    Cancel,
    Back,
    Dismiss,
}

/// A button as tall as the other touch targets, with a text label. Reachable
/// with Tab like any egui button.
fn panel_button_response(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let text = egui::RichText::new(label).size(17.0);
    ui.add(egui::Button::new(text).min_size(egui::vec2(130.0, theme::TOUCH_TARGET)))
}

fn panel_button(ui: &mut egui::Ui, label: &str) -> bool {
    panel_button_response(ui, label).clicked()
}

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
    /// Gives the window a caption engine provider. Called by tests and by
    /// `with_whisper_captions`.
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

    /// Gives the window the means to download the speech model. Called by
    /// tests and by `with_whisper_captions`. It does nothing visible without a
    /// caption provider too.
    pub fn with_model_installer(
        mut self,
        ctx: &egui::Context,
        installer: Arc<dyn ModelInstaller>,
    ) -> Self {
        let ctx = ctx.clone();
        self.model_setup = Some(ModelSetup::new(
            installer,
            Arc::new(move || ctx.request_repaint()),
        ));
        self
    }

    /// Whether the model panel is on screen: a provider and an installer, not a
    /// room, and either a download in progress or just finished, or no model
    /// yet beside a tile that could have captions.
    fn model_panel_shown(&self, tiles: &[Tile]) -> bool {
        let Some(setup) = &self.model_setup else {
            return false;
        };
        if self.captions.is_none() || self.config.room_mode {
            return false;
        }
        match setup.stage() {
            Stage::Running { .. } | Stage::Cancelling | Stage::Done => true,
            _ => !setup.installed() && tiles.iter().any(|t| self.captions_offered(t)),
        }
    }

    /// The "Download model" panel. Reads the stage, draws it, then applies the
    /// one click it got, if any.
    pub(super) fn model_panel(&mut self, ctx: &egui::Context, tiles: &[Tile]) {
        if !self.model_panel_shown(tiles) {
            return;
        }
        let Some(setup) = &self.model_setup else {
            return;
        };
        let (stage, mb, source) = (setup.stage(), setup.megabytes(), setup.source());
        let mut action = None;
        egui::Area::new(egui::Id::new("caption-model-panel"))
            .order(egui::Order::Foreground)
            // No fade: the panel is a plain prompt, and a fade hides the text
            // from a test that runs one frame at a time.
            .fade_in(false)
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -24.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(BAND)
                    .rounding(8.0)
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.set_max_width(PANEL_W);
                        action = model_panel_contents(ui, &stage, mb, source);
                    });
            });
        let Some(setup) = &self.model_setup else {
            return;
        };
        match action {
            Some(ModelAction::Ask) => setup.ask(),
            Some(ModelAction::Start) => setup.start(),
            Some(ModelAction::Cancel) => setup.cancel(),
            Some(ModelAction::Back) => setup.back(),
            Some(ModelAction::Dismiss) => setup.dismiss(),
            None => {}
        }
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

/// The words and buttons of each stage. None of the wording uses "ended",
/// "failed", "stopped" or "error".
fn model_panel_contents(
    ui: &mut egui::Ui,
    stage: &Stage,
    mb: u64,
    source: &str,
) -> Option<ModelAction> {
    let say = |ui: &mut egui::Ui, text: String| {
        ui.add(egui::Label::new(
            egui::RichText::new(text).size(17.0).color(BAND_TEXT),
        ));
    };
    let mut action = None;
    match stage {
        Stage::Offer => {
            say(
                ui,
                format!("Captions need a speech model ({mb} MB, downloaded once from {source})"),
            );
            if panel_button(ui, "Download model") {
                action = Some(ModelAction::Ask);
            }
        }
        Stage::Confirm => {
            say(
                ui,
                format!(
                    "Download the speech model? It is {mb} MB and comes from {source}. \
                     It is saved on this computer and checked before it is used."
                ),
            );
            ui.horizontal(|ui| {
                if panel_button(ui, "Download") {
                    action = Some(ModelAction::Start);
                }
                if panel_button(ui, "Not now") {
                    action = Some(ModelAction::Back);
                }
            });
        }
        Stage::Running { done, total } => {
            say(ui, "Downloading the speech model".to_string());
            let fraction = if *total == 0 {
                0.0
            } else {
                (*done as f32 / *total as f32).clamp(0.0, 1.0)
            };
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_width(PANEL_W - 28.0)
                    .text(format!("{} of {} MB", done / 1_000_000, mb)),
            );
            if panel_button(ui, "Cancel") {
                action = Some(ModelAction::Cancel);
            }
        }
        Stage::Cancelling => say(ui, "Cancelling the download".to_string()),
        Stage::Problem(sentence) => {
            // The sentence stands alone ("The download was cancelled", ...).
            say(ui, sentence.clone());
            ui.horizontal(|ui| {
                if panel_button(ui, "Retry") {
                    action = Some(ModelAction::Start);
                }
                if panel_button(ui, "Not now") {
                    action = Some(ModelAction::Back);
                }
            });
        }
        Stage::Done => {
            say(
                ui,
                "The speech model is downloaded and checked. Captions can be turned on now."
                    .to_string(),
            );
            if panel_button(ui, "OK") {
                action = Some(ModelAction::Dismiss);
            }
        }
    }
    action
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

    /// One default runner window (`RunnerConfig::default`).
    const FULL_WINDOW: usize = 5 * 16_000;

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
            files_only: false,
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

    // ---- the "Download model" panel ----

    use crate::captions_model::tests::Fake as FakeInstaller;

    /// One frame of the video page and the model panel. Returns every text with
    /// its place on screen, after `events` were fed to it.
    fn frame(
        w: &mut ReceiverWindow,
        ctx: &egui::Context,
        tiles: &[Tile],
        events: Vec<egui::Event>,
    ) -> Vec<(String, Rect)> {
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
            match shape {
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_string(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| w.video_page(ui, tiles));
            w.model_panel(ctx, tiles);
        });
        let mut all = Vec::new();
        for c in &out.shapes {
            collect(&c.shape, &mut all);
        }
        all
    }

    /// Two frames, the second returned: an egui area is only measured in its
    /// first frame, so a test that expects nothing must look at the second.
    fn settled(w: &mut ReceiverWindow, ctx: &egui::Context, tiles: &[Tile]) -> Vec<(String, Rect)> {
        frame(w, ctx, tiles, vec![]);
        frame(w, ctx, tiles, vec![])
    }

    fn plain(shown: &[(String, Rect)]) -> Vec<&str> {
        shown.iter().map(|(t, _)| t.as_str()).collect()
    }

    /// Clicks the button labelled `label`, found on a first frame.
    fn click(w: &mut ReceiverWindow, ctx: &egui::Context, tiles: &[Tile], label: &str) {
        // The first frame of an egui area only measures it.
        frame(w, ctx, tiles, vec![]);
        let shown = frame(w, ctx, tiles, vec![]);
        let at = shown
            .iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("no `{label}` in {:?}", plain(&shown)))
            .1
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            w,
            ctx,
            tiles,
            vec![egui::Event::PointerMoved(at), button(true), button(false)],
        );
    }

    fn with_installer(
        ctx: &egui::Context,
        config: AppConfig,
        provider: bool,
    ) -> (
        ReceiverWindow,
        Arc<FakeInstaller>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (fake, release) = FakeInstaller::new(Ok(()));
        let w = window(ctx, config, provider).with_model_installer(ctx, fake.clone());
        (w, fake, release)
    }

    fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const OFFER: &str = "Captions need a speech model (78 MB, downloaded once from Hugging Face)";

    #[test]
    fn nothing_about_the_model_shows_without_a_provider_or_an_installer() {
        let ctx = egui::Context::default();
        let tiles = [sound_tile(1, true)];
        // Installer but no provider.
        let (fake, _r) = FakeInstaller::new(Ok(()));
        let mut w = window(&ctx, AppConfig::default(), false).with_model_installer(&ctx, fake);
        let shown = settled(&mut w, &ctx, &tiles);
        assert!(!plain(&shown).iter().any(|t| t.contains("speech model")));
        // Provider but no installer: the real app today.
        let mut w = window(&ctx, AppConfig::default(), true);
        let shown = settled(&mut w, &ctx, &tiles);
        assert!(!plain(&shown).iter().any(|t| t.contains("speech model")));
        assert!(plain(&shown).contains(&"Captions"));
    }

    #[test]
    fn the_offer_shows_size_and_source_and_starts_nothing() {
        let ctx = egui::Context::default();
        let (mut w, fake, _r) = with_installer(&ctx, AppConfig::default(), true);
        let tiles = [sound_tile(1, true)];
        for _ in 0..3 {
            let shown = settled(&mut w, &ctx, &tiles);
            assert!(plain(&shown).contains(&OFFER), "{:?}", plain(&shown));
            assert!(plain(&shown).contains(&"Download model"));
        }
        // Turning captions on does not download either.
        w.toggle_captions(&tiles[0]);
        settled(&mut w, &ctx, &tiles);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fake.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn no_tile_with_sound_no_offer_and_a_room_gets_none() {
        let ctx = egui::Context::default();
        let (mut w, _f, _r) = with_installer(&ctx, AppConfig::default(), true);
        let shown = settled(&mut w, &ctx, &[sound_tile(1, false)]);
        assert!(!plain(&shown).iter().any(|t| t.contains("speech model")));
        let config = AppConfig {
            room_mode: true,
            ..AppConfig::default()
        };
        let (mut w, _f, _r) = with_installer(&ctx, config, true);
        let shown = settled(&mut w, &ctx, &[sound_tile(1, true)]);
        assert!(!plain(&shown).iter().any(|t| t.contains("speech model")));
    }

    #[test]
    fn two_clicks_start_it_progress_shows_and_the_panel_ends_on_ok() {
        let ctx = egui::Context::default();
        let (mut w, fake, release) = with_installer(&ctx, AppConfig::default(), true);
        let tiles = [sound_tile(1, true)];
        click(&mut w, &ctx, &tiles, "Download model");
        let shown = frame(&mut w, &ctx, &tiles, vec![]);
        assert!(
            plain(&shown)
                .iter()
                .any(|t| t.contains("78 MB and comes from Hugging Face")),
            "{:?}",
            plain(&shown)
        );
        assert!(plain(&shown).contains(&"Download") && plain(&shown).contains(&"Not now"));
        assert_eq!(fake.calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        click(&mut w, &ctx, &tiles, "Download");
        wait_until("progress", || {
            let shown = frame(&mut w, &ctx, &tiles, vec![]);
            plain(&shown).iter().any(|t| t.contains("0 of 78 MB"))
        });
        let shown = frame(&mut w, &ctx, &tiles, vec![]);
        assert!(plain(&shown).contains(&"Downloading the speech model"));
        assert!(plain(&shown).contains(&"Cancel"));
        assert!(!plain(&shown).contains(&"Download model"));

        release.send(()).unwrap();
        wait_until("done", || {
            let shown = frame(&mut w, &ctx, &tiles, vec![]);
            plain(&shown).contains(&"OK")
        });
        click(&mut w, &ctx, &tiles, "OK");
        // The file is in place now: the offer does not come back.
        let shown = frame(&mut w, &ctx, &tiles, vec![]);
        assert!(!plain(&shown).iter().any(|t| t.contains("speech model")));
        assert_eq!(fake.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn not_now_goes_back_and_cancel_then_retry_work() {
        let ctx = egui::Context::default();
        let (mut w, fake, _release) = with_installer(&ctx, AppConfig::default(), true);
        let tiles = [sound_tile(1, true)];
        click(&mut w, &ctx, &tiles, "Download model");
        click(&mut w, &ctx, &tiles, "Not now");
        let shown = frame(&mut w, &ctx, &tiles, vec![]);
        assert!(plain(&shown).contains(&OFFER));

        click(&mut w, &ctx, &tiles, "Download model");
        click(&mut w, &ctx, &tiles, "Download");
        wait_until("running", || {
            plain(&frame(&mut w, &ctx, &tiles, vec![])).contains(&"Cancel")
        });
        click(&mut w, &ctx, &tiles, "Cancel");
        wait_until("problem with retry", || {
            plain(&frame(&mut w, &ctx, &tiles, vec![])).contains(&"Retry")
        });
        let shown = frame(&mut w, &ctx, &tiles, vec![]);
        assert!(
            plain(&shown).contains(&"The download was cancelled"),
            "{:?}",
            plain(&shown)
        );
        // Retry runs again (the gate was used up, so this one finishes).
        click(&mut w, &ctx, &tiles, "Retry");
        wait_until("done", || {
            plain(&frame(&mut w, &ctx, &tiles, vec![])).contains(&"OK")
        });
        assert_eq!(fake.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn the_panel_wording_avoids_the_words_a_live_cast_must_not_show() {
        let ctx = egui::Context::default();
        let stages = [
            Stage::Offer,
            Stage::Confirm,
            Stage::Running {
                done: 5_000_000,
                total: 77_691_713,
            },
            Stage::Cancelling,
            Stage::Problem(
                "Could not reach the download site. Check the internet connection".into(),
            ),
            Stage::Done,
        ];
        for stage in stages {
            let out = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    model_panel_contents(ui, &stage, 78, "Hugging Face");
                });
            });
            let mut texts = Vec::new();
            fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
                match shape {
                    egui::Shape::Text(t) => out.push(t.galley.text().to_lowercase()),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                    _ => {}
                }
            }
            out.shapes
                .iter()
                .for_each(|c| collect(&c.shape, &mut texts));
            assert!(!texts.is_empty());
            for t in texts {
                for bad in ["ended", "failed", "stopped", "error"] {
                    assert!(!t.contains(bad), "{stage:?}: {t}");
                }
            }
        }
    }

    #[test]
    fn the_panel_buttons_are_touch_sized() {
        let ctx = egui::Context::default();
        let mut heights = Vec::new();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for label in [
                    "Download model",
                    "Download",
                    "Not now",
                    "Cancel",
                    "Retry",
                    "OK",
                ] {
                    heights.push(panel_button_response(ui, label).rect.height());
                }
            });
        });
        assert_eq!(heights.len(), 6);
        assert!(
            heights.iter().all(|h| *h >= theme::TOUCH_TARGET),
            "{heights:?}"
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
