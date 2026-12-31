//! Draws every page without a window, at many sizes, and measures it: nothing cut
//! off, nothing on top of something else, the main button in sight, plain words
//! only, and every control reached by the Tab key.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, Rect, Vec2};
use openplay_ui::{self as theme, TextSize};

use super::local_send_question::{self, QuestionWindow};
use super::made_up::{window, Scene};
use super::{App, Page};

const SIZES: [Vec2; 6] = [
    Vec2::new(420.0, 560.0),
    Vec2::new(480.0, 760.0),
    Vec2::new(800.0, 600.0),
    Vec2::new(1280.0, 720.0),
    Vec2::new(1920.0, 1080.0),
    Vec2::new(3840.0, 2160.0),
];
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

/// The window and all that is needed to draw it.
struct Drawn {
    ctx: egui::Context,
    app: App,
    size: Vec2,
    scale: f32,
    time: f64,
    start: Instant,
    texts: Vec<Text>,
    /// A program's question over the page, with this many files.
    question: Option<(QuestionWindow, usize)>,
    output: egui::PlatformOutput,
    dir: PathBuf,
}

/// A text as it was painted.
struct Text {
    rect: Rect,
    /// Outside of this it cannot be seen.
    clip: Rect,
    string: String,
    smallest: f32,
}

struct Control {
    id: egui::Id,
    layer: egui::LayerId,
    rect: Rect,
    /// The part of it that can be seen and pressed.
    seen: Rect,
    enabled: bool,
}

impl Drop for Drawn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drawn {
    fn new(scene: Scene, size: Vec2, scale: f32, touch: bool, text: TextSize) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nth = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("openplay-layout-{}-{nth}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        if touch {
            theme::apply_touch_sizes(&ctx);
        }
        let mut app = window(&ctx, scene, &dir);
        app.shell.set_text_size(text);
        let mut drawn = Drawn {
            ctx,
            app,
            size,
            scale,
            time: 0.0,
            start: Instant::now(),
            texts: Vec::new(),
            question: None,
            output: egui::PlatformOutput::default(),
            dir,
        };
        // The size is taken in, then everything finds its place.
        for _ in 0..5 {
            drawn.frame(Vec::new());
        }
        drawn
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.2;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                self.size / self.ctx.zoom_factor(),
            )),
            time: Some(self.time),
            events,
            focused: true,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.scale);
        let app = &mut self.app;
        let question = &mut self.question;
        let now = self.start + Duration::from_secs_f64(self.time);
        let full = self.ctx.run(input, |ctx| {
            // The receiver's own page is not drawn here, but a stand-in for its prompt.
            app.show(ctx, &mut |_, ctx| {
                egui::CentralPanel::default().show(ctx, |ui| ui.button("Allow"));
            });
            if let Some((window, files)) = question {
                window.show(
                    ctx,
                    &local_send_question::tests::question(1, *files),
                    false,
                    now,
                );
            }
        });
        self.output = full.platform_output;
        self.texts.clear();
        for shape in full.shapes {
            take_texts(&shape.shape, shape.clip_rect, &mut self.texts);
        }
    }

    fn press(&mut self, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }

    fn page(&self) -> Rect {
        self.ctx.screen_rect()
    }

    /// The window drawn over the page, if there is one: a page of the shell.
    fn over(&self) -> Option<(egui::LayerId, Rect)> {
        let over = self.ctx.viewport(|v| {
            let layers: Vec<_> = v.prev_pass.widgets.layer_ids().collect();
            layers
                .into_iter()
                .filter(|l| l.order >= egui::Order::Middle && l.order < egui::Order::Tooltip)
                // One that was closed is still named, with nothing in it.
                .find(|l| v.prev_pass.widgets.get_layer(*l).next().is_some())
        })?;
        let rect = self.ctx.memory(|m| m.area_rect(over.id))?;
        Some((over, rect.expand(2.0)))
    }

    /// Everything that can be pressed. Text that can be marked is not a control.
    fn controls(&self) -> Vec<Control> {
        let over = self.over();
        self.ctx.viewport(|v| {
            let mut found = Vec::new();
            for (layer, widgets) in v.prev_pass.widgets.layers() {
                if over.is_some_and(|(over, _)| over != *layer) {
                    continue;
                }
                for w in widgets.iter().filter(|w| {
                    w.sense.click
                        && w.sense.focusable
                        && w.id != layer.id.with("move")
                        // A scroll bar.
                        && w.rect.width() > 3.0
                }) {
                    found.push(Control {
                        id: w.id,
                        layer: *layer,
                        rect: w.rect,
                        seen: w.interact_rect,
                        enabled: w.enabled,
                    });
                }
            }
            found
        })
    }

    /// What is wrong with the drawn page.
    fn faults(&self, main: &[&str], touch: bool) -> Vec<String> {
        let page = self.page().expand(1.0);
        let mut faults = Vec::new();
        let controls = self.controls();
        let over = self.over().map(|(_, rect)| rect);
        for text in &self.texts {
            if over.is_some_and(|over| !over.contains_rect(text.clip)) {
                continue;
            }
            // Scrolled away is not cut off; sideways nothing scrolls.
            if !text.clip.intersects(text.rect) || text.string.trim().is_empty() {
                continue;
            }
            let room = text.clip.intersect(page).expand(1.0);
            if text.rect.left() < room.left() || text.rect.right() > room.right() {
                faults.push(format!(
                    "cut off: {:?} {:?} in {room:?}",
                    text.string, text.rect
                ));
            }
            // Measured on the screen, as the person sees it.
            if text.smallest < theme::SMALL_TEXT {
                faults.push(format!("too small: {:?} {}", text.string, text.smallest));
            }
            let around = controls
                .iter()
                .filter(|c| c.seen.contains(text.rect.center()) && c.rect.height() < 120.0);
            for control in around {
                if !control
                    .rect
                    .expand(1.0)
                    .x_range()
                    .contains(text.rect.left())
                    || !control
                        .rect
                        .expand(1.0)
                        .x_range()
                        .contains(text.rect.right())
                {
                    faults.push(format!("wider than its button: {:?}", text.string));
                }
            }
        }
        for (n, a) in controls.iter().enumerate() {
            if a.rect.left() < page.left() || a.rect.right() > page.right() {
                faults.push(format!("a control leaves the window: {:?}", a.rect));
            }
            if touch && a.rect.height() < theme::TOUCH_TARGET - 0.5 {
                faults.push(format!("too low for a finger: {:?}", a.rect));
            }
            for b in &controls[n + 1..] {
                let both = a.seen.intersect(b.seen);
                if a.layer == b.layer && both.width() > 1.0 && both.height() > 1.0 {
                    faults.push(format!("overlap: {:?} and {:?}", a.rect, b.rect));
                }
            }
        }
        for name in main {
            // By its text, since a button that cannot be pressed yet is no control.
            let in_sight = self
                .texts
                .iter()
                .filter(|t| t.string.starts_with(name))
                .any(|t| {
                    let button = controls.iter().find(|c| c.seen.contains(t.rect.center()));
                    page.intersect(t.clip.expand(1.0))
                        .contains_rect(button.map_or(t.rect, |b| b.rect))
                });
            if !in_sight {
                let near: Vec<_> = self
                    .texts
                    .iter()
                    .filter(|t| t.string.starts_with(name))
                    .map(|t| (t.rect, t.clip))
                    .collect();
                faults.push(format!("{name:?} is not in sight: {near:?} of {page:?}"));
            }
        }
        faults
    }
}

fn take_texts(shape: &egui::Shape, clip: Rect, found: &mut Vec<Text>) {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| take_texts(s, clip, found)),
        // Line by line: a text that starts in the middle of a line has a box which
        // is wider than any of its lines.
        egui::Shape::Text(text) => found.extend(text.galley.rows.iter().map(|row| {
            Text {
                rect: row.rect.translate(text.pos.to_vec2()),
                clip,
                string: row.text(),
                smallest: text
                    .galley
                    .job
                    .sections
                    .iter()
                    .map(|s| s.format.font_id.size)
                    .fold(f32::INFINITY, f32::min),
            }
        })),
        _ => {}
    }
}

/// The main thing to press on each page.
fn main_buttons(scene: Scene) -> &'static [&'static str] {
    match scene {
        Scene::Welcome => &["Share this screen", "Show another screen here"],
        Scene::NothingFound | Scene::OneScreen => &["Choose a screen above"],
        Scene::Chosen | Scene::ManyScreens | Scene::MoreOptions | Scene::Problem => &["Share to "],
        Scene::Code => &["Connect", "Cancel"],
        Scene::TwoCasts => &["Stop all"],
        Scene::LinkWaits => &["Open", "Dismiss", "Stop sharing"],
        Scene::NotListed => &["Add"],
        Scene::OtherNetwork => &["Share once"],
        Scene::Receive | Scene::ReceiveProblem => &["Start receiving"],
        Scene::RemoteView => &["Connect"],
        Scene::Help | Scene::About | Scene::Settings | Scene::Shortcuts => &["Close"],
    }
}

fn check(scenes: &[Scene]) {
    let mut wrong = Vec::new();
    for &scene in scenes {
        for size in SIZES {
            for scale in SCALES {
                for touch in [false, true] {
                    for text in [TextSize::Normal, TextSize::ExtraLarge] {
                        let drawn = Drawn::new(scene, size, scale, touch, text);
                        for fault in drawn.faults(main_buttons(scene), touch) {
                            wrong.push(format!(
                                "{scene:?} {size:?} x{scale} {touch} {text:?}: {fault}"
                            ));
                        }
                    }
                }
            }
        }
    }
    let count = wrong.len();
    wrong.truncate(60);
    assert!(wrong.is_empty(), "{count} faults:\n{}", wrong.join("\n"));
}

// One test for each few pages, so that they run side by side.
#[test]
fn the_first_pages_fit_every_window() {
    check(&[
        Scene::Welcome,
        Scene::NothingFound,
        Scene::OneScreen,
        Scene::Chosen,
    ]);
}

#[test]
fn many_screens_and_all_options_fit_every_window() {
    check(&[Scene::ManyScreens, Scene::MoreOptions]);
}

#[test]
fn a_code_running_casts_and_a_problem_fit_every_window() {
    check(&[
        Scene::Code,
        Scene::TwoCasts,
        Scene::LinkWaits,
        Scene::Problem,
    ]);
}

#[test]
fn the_ways_to_a_screen_not_listed_fit_every_window() {
    check(&[Scene::NotListed, Scene::OtherNetwork]);
}

#[test]
fn receiving_and_remote_view_fit_every_window() {
    check(&[Scene::Receive, Scene::ReceiveProblem, Scene::RemoteView]);
}

#[test]
fn help_about_settings_and_shortcuts_fit_every_window() {
    check(&[Scene::Help, Scene::About, Scene::Settings, Scene::Shortcuts]);
}

/// A program's question is over whatever page is open, with both answers in sight.
#[test]
fn a_programs_question_fits_every_window_and_is_over_every_page() {
    let mut wrong = Vec::new();
    for scene in [Scene::Welcome, Scene::TwoCasts, Scene::Receive] {
        for size in SIZES {
            for text in [TextSize::Normal, TextSize::ExtraLarge] {
                for files in [1, 100] {
                    let mut drawn = Drawn::new(scene, size, 1.0, true, text);
                    drawn.question = Some((QuestionWindow::default(), files));
                    for _ in 0..8 {
                        drawn.frame(Vec::new());
                    }
                    assert!(drawn.over().is_some());
                    for fault in drawn.faults(&["Send", "Do not send"], true) {
                        wrong.push(format!("{scene:?} {size:?} {text:?} {files}: {fault}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The measuring itself: a text too wide for the window, two buttons on one place
/// and a main button below the edge are all found.
#[test]
fn a_planted_fault_is_found() {
    let mut drawn = Drawn::new(Scene::Welcome, SIZES[0], 1.0, false, TextSize::Normal);
    assert!(drawn.faults(main_buttons(Scene::Welcome), false).is_empty());
    let input = egui::RawInput {
        screen_rect: Some(drawn.page()),
        ..Default::default()
    };
    let mut plant = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add(egui::Label::new("wide ".repeat(40)).extend());
            let place = Rect::from_min_size(egui::pos2(20.0, 80.0), Vec2::new(90.0, 40.0));
            ui.put(place, egui::Button::new("One"));
            ui.put(
                place.translate(Vec2::new(40.0, 0.0)),
                egui::Button::new("Two"),
            );
            let below = place.translate(Vec2::new(0.0, 460.0));
            ui.put(below, egui::Button::new("Go"));
        });
    };
    let full = drawn.ctx.run(input, &mut plant);
    drawn.texts.clear();
    for shape in full.shapes {
        take_texts(&shape.shape, shape.clip_rect, &mut drawn.texts);
    }
    let faults = drawn.faults(&["Go", "Missing"], false).join("\n");
    for expected in [
        "cut off",
        "overlap",
        "\"Go\" is not in sight",
        "\"Missing\" is not in sight",
    ] {
        assert!(faults.contains(expected), "{expected} not in:\n{faults}");
    }
}

/// The words the pages a beginner sees first must not have.
#[test]
fn the_first_pages_have_no_technical_word() {
    const FORBIDDEN: [&str; 25] = [
        "airplay",
        "miracast",
        "webrtc",
        "vnc",
        "dlna",
        "h264",
        "mbps",
        "mbit",
        "kbit",
        "kbps",
        "fps",
        "frames",
        "port",
        "address",
        "ip",
        "relay",
        "stun",
        "fingerprint",
        "certificate",
        "pixels",
        "pixel",
        "encoder",
        "codec",
        "receiver",
        "sender",
    ];
    for scene in [
        Scene::Welcome,
        Scene::NothingFound,
        Scene::OneScreen,
        Scene::Chosen,
        Scene::Code,
        Scene::TwoCasts,
        Scene::LinkWaits,
        Scene::Problem,
        Scene::Receive,
        Scene::ReceiveProblem,
        Scene::Help,
    ] {
        // Tall, so that everything is on the page.
        let tall = Vec2::new(900.0, 3000.0);
        let mut drawn = Drawn::new(scene, tall, 1.0, false, TextSize::Normal);
        // The question of a program too, which can come over any of them.
        drawn.question = Some((QuestionWindow::default(), 3));
        drawn.frame(Vec::new());
        drawn.frame(Vec::new());
        assert!(drawn.texts.iter().any(|t| t.string == "Do not send"));
        assert!(drawn.texts.len() > 3, "{scene:?} is empty");
        for text in &drawn.texts {
            for word in text
                .string
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
            {
                assert!(
                    !FORBIDDEN.contains(&word),
                    "{scene:?}: {word:?} in {:?}",
                    text.string
                );
            }
        }
    }
}

/// The window on the Receive page with receiving on, and a device that asks or not.
fn receiving(scene: Scene, asks: bool) -> Drawn {
    let mut drawn = Drawn::new(scene, SIZES[1], 1.0, true, TextSize::Normal);
    let config = drawn.app.config.clone();
    let receiver = openplay_receiver::ReceiverWindow::new(&drawn.ctx, config, None, false);
    drawn.app.receiver = Some(receiver);
    drawn.app.page = Page::Receive;
    drawn.app.device_asks = asks;
    for _ in 0..3 {
        drawn.frame(Vec::new());
    }
    drawn
}

fn place(drawn: &Drawn, text: &str) -> Option<Rect> {
    let found = drawn.texts.iter().find(|t| t.string.starts_with(text));
    found.map(|t| t.rect)
}

/// A line that comes or goes above the prompt would put Allow under a finger.
#[test]
fn allow_stays_where_it_is_whatever_else_happens() {
    let still = receiving(Scene::Chosen, true);
    let allow = place(&still, "Allow").expect("the prompt is drawn");
    // Sharing, a link that waits, and a code to type.
    for scene in [Scene::TwoCasts, Scene::LinkWaits, Scene::Code] {
        let drawn = receiving(scene, true);
        assert_eq!(place(&drawn, "Allow"), Some(allow), "{scene:?}");
        // With no prompt there it is said.
        let drawn = receiving(scene, false);
        assert!(place(&drawn, "You are sharing your screen now").is_some());
    }
}

/// The code is typed on the Share page, so every other page leads there.
#[test]
fn a_code_to_type_is_said_on_every_other_page() {
    const SAYS: &str = "The other screen shows a code";
    for page in [Page::Welcome, Page::Receive, Page::RemoteView] {
        let mut drawn = Drawn::new(Scene::Code, SIZES[0], 1.0, true, TextSize::Normal);
        drawn.app.page = page;
        drawn.frame(Vec::new());
        drawn.frame(Vec::new());
        assert!(place(&drawn, SAYS).is_some(), "{page:?}");
        drawn.app.page = Page::Share;
        drawn.frame(Vec::new());
        assert!(place(&drawn, SAYS).is_none());
    }
    // Over a video that fills the screen there are no tabs, but it is said too.
    for (scene, asks, said) in [
        (Scene::Code, false, true),
        (Scene::Code, true, false),
        (Scene::TwoCasts, false, false),
    ] {
        let mut drawn = Drawn::new(scene, SIZES[0], 1.0, true, TextSize::Normal);
        drawn.app.page = Page::Receive;
        drawn.app.device_asks = asks;
        for _ in 0..2 {
            let app = &mut drawn.app;
            let full = drawn.ctx.run(Default::default(), |ctx| app.over_video(ctx));
            drawn.texts.clear();
            for shape in full.shapes {
                take_texts(&shape.shape, shape.clip_rect, &mut drawn.texts);
            }
        }
        assert_eq!(place(&drawn, SAYS).is_some(), said, "{scene:?} {asks}");
    }
}

/// Text size can be reached with a finger from the first page on.
#[test]
fn the_welcome_page_has_the_more_menu() {
    let drawn = Drawn::new(Scene::Welcome, SIZES[0], 1.0, true, TextSize::Normal);
    assert!(place(&drawn, "More").is_some());
}

#[test]
fn esc_closes_every_dialog() {
    for (scene, title) in [
        (Scene::NotListed, "Not listed?"),
        (Scene::OtherNetwork, "Where is the other screen?"),
        (Scene::Help, "If something goes wrong"),
        (Scene::About, "What OpenPlay is"),
        (Scene::Settings, "Text size"),
        (Scene::Shortcuts, "Keyboard shortcuts"),
    ] {
        let mut drawn = Drawn::new(scene, SIZES[1], 1.0, true, TextSize::Normal);
        assert!(drawn.over().is_some(), "{scene:?}");
        drawn.press(Key::Escape);
        drawn.frame(Vec::new());
        assert!(drawn.over().is_none(), "{scene:?}");
        assert!(title == "Not listed?" || place(&drawn, title).is_none());
    }
}

/// A question is answered with its buttons only.
#[test]
fn esc_answers_no_question() {
    let mut drawn = Drawn::new(Scene::LinkWaits, SIZES[1], 1.0, true, TextSize::Normal);
    drawn.question = Some((QuestionWindow::default(), 1));
    for _ in 0..6 {
        drawn.press(Key::Escape);
    }
    assert!(drawn.app.sender.link_waits());
    assert!(place(&drawn, "Do not send").is_some());
}

/// Tab goes to every control that can be used, and each says its name to a screen
/// reader when it is reached.
#[test]
fn every_control_is_reached_with_tab_and_has_a_name() {
    for scene in Scene::ALL {
        let mut drawn = Drawn::new(scene, SIZES[1], 1.0, true, TextSize::Normal);
        let wanted: Vec<Control> = drawn.controls().into_iter().filter(|c| c.enabled).collect();
        assert!(!wanted.is_empty(), "{scene:?}");
        let mut reached = HashSet::new();
        let mut seen = Vec::new();
        for _ in 0..wanted.len() * 2 + 4 {
            drawn.frame(vec![Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            for event in &drawn.output.events {
                if let egui::output::OutputEvent::FocusGained(info) = event {
                    // What is typed in, and numbers, get theirs from the label.
                    let own = matches!(
                        info.typ,
                        egui::WidgetType::TextEdit | egui::WidgetType::DragValue
                    );
                    let named = info.label.as_deref().is_some_and(|l| !l.trim().is_empty());
                    seen.push(info.description());
                    assert!(own || named, "{scene:?}: no name for {info:?}");
                }
            }
            // There may be several, so each says what it stops. The last name counts.
            let last = drawn.output.events.iter().rev().find_map(|e| match e {
                egui::output::OutputEvent::FocusGained(info) => info.label.as_deref(),
                _ => None,
            });
            assert_ne!(last, Some("Stop"), "{scene:?}");
            // The page follows, so that the person sees where the keyboard is.
            for _ in 0..8 {
                drawn.frame(Vec::new());
            }
            let focused = drawn.ctx.memory(|m| m.focused());
            if let Some(c) = drawn.controls().iter().find(|c| Some(c.id) == focused) {
                let hidden = c.rect.height() - c.seen.height();
                assert!(hidden < 2.0, "{scene:?}: {:?} is scrolled away", c.rect);
            }
            reached.extend(focused);
        }
        for control in wanted {
            assert!(
                reached.contains(&control.id),
                "{scene:?}: Tab does not reach {:?}; it goes to {seen:#?}",
                control.rect
            );
        }
    }
}

fn focused_text(drawn: &Drawn) -> Option<String> {
    let id = drawn.ctx.memory(|m| m.focused())?;
    let control = drawn.controls().into_iter().find(|c| c.id == id)?;
    let inside = drawn
        .texts
        .iter()
        .find(|t| control.rect.contains(t.rect.center()))?;
    Some(inside.string.clone())
}

fn tab_to(drawn: &mut Drawn, text: &str) {
    for _ in 0..40 {
        drawn.press(Key::Tab);
        if focused_text(drawn).is_some_and(|t| t.starts_with(text)) {
            return;
        }
    }
    panic!("Tab never came to {text:?}");
}

/// Three presses from the first start to asking the other screen.
#[test]
fn enter_goes_from_the_first_page_to_the_main_button() {
    let mut drawn = Drawn::new(Scene::OneScreen, SIZES[1], 1.0, false, TextSize::Normal);
    drawn.app.page = Page::Welcome;
    drawn.frame(Vec::new());
    tab_to(&mut drawn, "Share this screen");
    drawn.press(Key::Enter);
    assert_eq!(drawn.app.page, Page::Share);
    assert_eq!(drawn.app.shell.remembered(super::PAGE), Some("share"));

    // One screen is found, but it is not chosen by itself.
    assert!(!drawn
        .texts
        .iter()
        .any(|t| t.string.starts_with("Share to ")));
    tab_to(&mut drawn, "Living room");
    drawn.press(Key::Enter);
    drawn.frame(Vec::new());
    // The next Enter is on the button that asks. It is not pressed here, since that
    // would really connect.
    assert_eq!(
        focused_text(&drawn).as_deref(),
        Some("Share to Living room")
    );
}
