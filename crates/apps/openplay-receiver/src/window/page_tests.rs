//! Draws every page and question at the sizes it must work at, without a
//! screen, and looks at what was drawn: nothing leaves the window at a side,
//! no control lies on another, every control has a name, a warning comes before
//! Allow, and both answers can be reached and pressed.

use std::collections::{BTreeSet, HashMap};

use egui::accesskit::Role;
use egui::{vec2, Event, Id, LayerId, Rect, Vec2};
use openplay_ui as theme;

use super::errors::tests::technical_words;
use super::scenes::{scene, Scene, LONG_HOST, NAMES};
use super::waiting::{DETAILS, MORE, NOT_LISTED};

/// Window sizes in points, from the smallest window to a 4K board.
const SIZES: [(f32, f32); 6] = [
    (480.0, 360.0),
    (480.0, 760.0),
    (800.0, 600.0),
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (3840.0, 2160.0),
];
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

/// Text on the window, with the part of the window it may be drawn in.
#[derive(Debug, Clone)]
struct Text {
    text: String,
    rect: Rect,
    clip: Rect,
    /// The smallest letters in it, in points.
    points: f32,
}

/// Something to press, tick or type in.
#[derive(Debug, Clone)]
struct Control {
    name: String,
    rect: Rect,
    /// The part of it that is not scrolled or cut away.
    shown: Rect,
    layer: LayerId,
    id: Id,
}

#[derive(Debug, Default)]
struct Page {
    texts: Vec<Text>,
    controls: Vec<Control>,
}

impl Page {
    fn control(&self, name: &str) -> &Control {
        let found = self.controls.iter().find(|c| c.name == name);
        found.unwrap_or_else(|| panic!("no {name:?} in {:?}", self.names()))
    }

    fn names(&self) -> Vec<&str> {
        self.controls.iter().map(|c| c.name.as_str()).collect()
    }

    fn text(&self, part: &str) -> &Text {
        let found = self.texts.iter().find(|t| t.text.contains(part));
        found.unwrap_or_else(|| panic!("no {part:?} in {:?}", self.texts))
    }

    fn all_text(&self) -> String {
        let texts: Vec<&str> = self.texts.iter().map(|t| t.text.as_str()).collect();
        texts.join("\n")
    }
}

/// One scene in a window of a size, drawn frame by frame.
struct Screen {
    ctx: egui::Context,
    scene: Scene,
    size: Vec2,
    scale: f32,
    time: f64,
    what: String,
}

impl Screen {
    fn new(name: &str, size: (f32, f32), scale: f32, touch: bool) -> Self {
        let ctx = egui::Context::default();
        let scene = scene(&ctx, name).expect("a scene of that name");
        if !touch {
            // The window sets touch sizes when it is made. Back to the theme's
            // own, for a computer with a mouse.
            ctx.set_style(egui::Style::default());
            theme::apply_theme(&ctx);
        }
        let mut screen = Self {
            ctx,
            scene,
            size: vec2(size.0, size.1),
            scale,
            time: 0.0,
            what: format!("{name} at {}x{} x{scale} touch {touch}", size.0, size.1),
        };
        // The names and kinds a screen reader gets.
        screen.ctx.enable_accesskit();
        // An egui window takes a few frames to find its size.
        for _ in 0..4 {
            screen.frame(vec![]);
        }
        screen
    }

    fn frame(&mut self, events: Vec<Event>) -> Page {
        self.time += 0.1;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.scale);
        let scene = &mut self.scene;
        let output = self.ctx.run(input, |ctx| scene.draw(ctx));
        let mut page = Page::default();
        for clipped in &output.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                if t.galley.text().trim().is_empty() {
                    continue;
                }
                let sections = &t.galley.job.sections;
                page.texts.push(Text {
                    text: t.galley.text().to_string(),
                    rect: t.galley.rect.translate(t.pos.to_vec2()),
                    clip: clipped.clip_rect,
                    points: sections
                        .iter()
                        .map(|s| s.format.font_id.size)
                        .fold(f32::INFINITY, f32::min),
                });
            }
        }
        let nodes: HashMap<_, _> = output
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|update| &update.nodes)
            .map(|(id, node)| (id.0, node))
            .collect();
        self.ctx.viewport(|v| {
            // The frame that just ended.
            for (layer, rects) in v.prev_pass.widgets.layers() {
                for w in rects {
                    let Some(node) = nodes.get(&w.id.value()) else {
                        continue;
                    };
                    if !matches!(
                        node.role(),
                        Role::Button
                            | Role::CheckBox
                            | Role::RadioButton
                            | Role::Slider
                            | Role::TextInput
                    ) {
                        continue;
                    }
                    let label = node.labelled_by().first().and_then(|id| nodes.get(&id.0));
                    let name = node.name().or_else(|| label.and_then(|l| l.name()));
                    page.controls.push(Control {
                        name: name.unwrap_or_default().to_string(),
                        rect: w.rect,
                        shown: w.interact_rect,
                        layer: *layer,
                        id: w.id,
                    });
                }
            }
        });
        page
    }

    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }

    /// Turns the wheel over what comes after the text `last`, down to the end:
    /// the answers of a question begin below its last warning.
    fn scroll_below(&mut self, last: &str) -> Page {
        let page = self.frame(vec![]);
        let at = page.text(last).rect.center_bottom() + vec2(0.0, 26.0);
        self.scroll_at(at)
    }

    fn scroll_at(&mut self, at: egui::Pos2) -> Page {
        self.wheel(at, -4000.0)
    }

    fn wheel(&mut self, at: egui::Pos2, by: f32) -> Page {
        self.frame(vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, by),
                modifiers: Default::default(),
            },
        ]);
        for _ in 0..12 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    /// What is wrong with the way `page` lies in the window.
    fn faults(&self, page: &Page, touch: bool) -> Vec<String> {
        let mut faults = Vec::new();
        let mut fault = |text: String| faults.push(format!("{}: {text}", self.what));
        for t in &page.texts {
            let side = |r: Rect| t.rect.left() < r.left() - 1.0 || t.rect.right() > r.right() + 1.0;
            if t.rect.left() < -0.5 || t.rect.right() > self.size.x + 0.5 || side(t.clip) {
                fault(format!("text cut off at a side: {t:?}"));
            }
            if t.points < 13.9 {
                fault(format!("{} points is too small: {:?}", t.points, t.text));
            }
        }
        for (n, a) in page.controls.iter().enumerate() {
            if a.rect.left() < -0.5 || a.rect.right() > self.size.x + 0.5 {
                fault(format!("control cut off at a side: {a:?}"));
            }
            // The box for a link is `openplay-ui`'s: it has no name and is low.
            let link_box = self.what.starts_with("video-link") && a.name.is_empty();
            if a.name.trim().is_empty() && !link_box {
                fault(format!("control without a name: {a:?}"));
            }
            if touch && a.rect.height() < 47.5 && !link_box {
                fault(format!("too low for a finger: {a:?}"));
            }
            for b in &page.controls[n + 1..] {
                let both = a.rect.intersect(b.rect);
                let on_top = both.width() > 0.5 && both.height() > 0.5;
                if a.id != b.id && a.layer == b.layer && on_top {
                    fault(format!("{:?} lies on {:?}", a.name, b.name));
                }
            }
        }
        faults
    }
}

/// Runs `check` on `names` at every size, scale and with touch sizes on and off.
fn everywhere(names: &[&str], check: impl Fn(&mut Screen, &Page, bool) -> Vec<String> + Sync) {
    let faults = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|threads| {
        for touch in [true, false] {
            for scale in SCALES {
                let (faults, check) = (&faults, &check);
                threads.spawn(move || {
                    for name in names {
                        for size in SIZES {
                            let mut screen = Screen::new(name, size, scale, touch);
                            let page = screen.frame(vec![]);
                            let found = check(&mut screen, &page, touch);
                            faults.lock().unwrap().extend(found);
                        }
                    }
                });
            }
        }
    });
    let faults = faults.into_inner().unwrap();
    let shown: Vec<_> = faults.iter().take(25).cloned().collect();
    assert!(
        faults.is_empty(),
        "{} faults:\n{}",
        faults.len(),
        shown.join("\n")
    );
}

#[test]
fn every_page_fits_its_window() {
    everywhere(NAMES, |screen, page, touch| {
        let mut faults = screen.faults(page, touch);
        // And what was below the edge.
        let end = screen.scroll_at((screen.size * 0.5).to_pos2());
        faults.extend(screen.faults(&end, touch));
        faults
    });
}

/// A question, its warnings in order, and its yes and no.
struct Asked {
    scene: &'static str,
    warnings: &'static [&'static str],
    yes: &'static str,
    no: &'static str,
}

const NAME_WARNING: &str = "The name is chosen by the sender. Allow only a device you know.";
const RELAY_WARNING: &str = "It is NOT from this network.";

const ASKED: &[Asked] = &[
    Asked {
        scene: "consent",
        warnings: &["Allow this device to cast?", NAME_WARNING],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "consent-room",
        warnings: &["Allow this device to cast?", NAME_WARNING],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "consent-files",
        warnings: &[
            "to send files?",
            "It will not show its screen.",
            NAME_WARNING,
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "consent-relay",
        warnings: &["Allow this device to cast?", NAME_WARNING, RELAY_WARNING],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "consent-long",
        warnings: &["Allow this device to cast?", NAME_WARNING],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "consent-over-video",
        warnings: &["Allow this device to cast?", NAME_WARNING, RELAY_WARNING],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "apple-consent",
        warnings: &[
            "Allow this device to cast?",
            "Allow only if someone here is casting.",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "files-ask",
        warnings: &["send you files?", "nothing is saved until you accept."],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "files-ask-controlled",
        warnings: &["send you files?", "nothing is saved until you accept."],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "files-offer",
        warnings: &["Accept 12 files?", "The names are chosen by the sender."],
        yes: "Accept",
        no: "Decline",
    },
    Asked {
        scene: "clipboard-ask",
        warnings: &[
            "Share clipboards",
            "stays there after the cast",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "input-ask",
        warnings: &[
            "control this computer?",
            "It can type and click here.",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "camera-ask",
        warnings: &[
            "webcam?",
            "virtual camera",
            "any app using that camera",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "camera-ask-controlled",
        warnings: &[
            "webcam?",
            "virtual camera",
            "any app using that camera",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "link-open",
        warnings: &[
            "Open this link?",
            "name chosen by the sender",
            "through a relay",
            "letters of other alphabets",
            "on this computer or its own network",
        ],
        yes: "Open",
        no: "Dismiss",
    },
    Asked {
        scene: "link-open-room",
        warnings: &[
            "Open this link?",
            "name chosen by the sender",
            "through a relay",
            "letters of other alphabets",
            "on this computer or its own network",
        ],
        yes: "Open",
        no: "Dismiss",
    },
    Asked {
        scene: "link-open-controlled",
        warnings: &[
            "Open this link?",
            "name chosen by the sender",
            "through a relay",
            "letters of other alphabets",
            "on this computer or its own network",
        ],
        yes: "Open",
        no: "Dismiss",
    },
    Asked {
        scene: "link-ask",
        warnings: &[
            "Send web links to and from",
            "opens only if you press Open",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
    Asked {
        scene: "notices-ask",
        warnings: &[
            "notifications here?",
            "Nothing is shown until",
            "through a relay",
        ],
        yes: "Allow",
        no: "Deny",
    },
];

/// The names a question may show, the one of the picture under it last.
const NAMES_SHOWN: [&str; 4] = ["WWWW", "Conference laptop", "An iPhone", "Anna's laptop"];

/// A question's warnings stand above its buttons, the name and the warnings
/// never leave the screen, and scrolling reaches both answers.
#[test]
fn a_warning_comes_before_the_answers_and_both_can_be_reached() {
    for asked in ASKED {
        everywhere(&[asked.scene], |screen, page, _| {
            let mut faults = Vec::new();
            let mut fault = |text: String| faults.push(format!("{}: {text}", screen.what));
            let (yes, no) = (page.control(asked.yes).rect, page.control(asked.no).rect);
            if (yes.top() - no.top()).abs() > 0.5 {
                fault(format!("the answers are not at one height: {yes:?} {no:?}"));
            }
            let mut last = f32::NEG_INFINITY;
            for warning in asked.warnings {
                let rect = page.text(warning).rect;
                if rect.bottom() > yes.top() || rect.bottom() > no.top() {
                    fault(format!("{warning:?} is not above the answers"));
                }
                if rect.top() < last - 0.5 {
                    fault(format!("{warning:?} is out of order"));
                }
                last = rect.top();
            }
            let end = screen.scroll_below(asked.warnings[asked.warnings.len() - 1]);
            // The name and every warning are in sight at first, and still are
            // once the answers are scrolled to.
            let window = Rect::from_min_size(egui::Pos2::ZERO, screen.size);
            let bar = super::page::below_the_bar(&screen.ctx);
            let mut fault = |text: String| faults.push(format!("{}: {text}", screen.what));
            for (when, page) in [("at first", page), ("at the answers", &end)] {
                let mut wanted = asked.warnings.to_vec();
                wanted.extend(NAMES_SHOWN.iter().find(|n| page.all_text().contains(*n)));
                for part in wanted {
                    let t = page.text(part);
                    if !t.clip.intersect(window).expand(1.0).contains_rect(t.rect) {
                        fault(format!("{part:?} is out of sight {when}: {t:?}"));
                    }
                    if t.rect.top() < bar {
                        fault(format!("{part:?} is behind the control bar: {t:?}"));
                    }
                }
            }
            for answer in [asked.yes, asked.no] {
                let c = end.control(answer);
                if !c.shown.expand(1.0).contains_rect(c.rect) {
                    faults.push(format!("{}: {answer} is not in sight: {c:?}", screen.what));
                }
            }
            faults
        });
    }
}

/// Presses the answers in the smallest window, where they may be scrolled to,
/// and in a common one. It proves that nothing lies over them.
#[test]
fn both_answers_can_be_pressed() {
    for asked in ASKED {
        for size in [SIZES[0], SIZES[1], SIZES[3]] {
            for (answer, yes) in [(asked.yes, true), (asked.no, false)] {
                let mut screen = Screen::new(asked.scene, size, 1.0, true);
                let page = screen.scroll_below(asked.warnings[asked.warnings.len() - 1]);
                let at = page.control(answer).rect.center();
                screen.click(at);
                let what = format!("{} {answer} at {size:?}", asked.scene);
                if asked.scene == "apple-consent" {
                    let view = screen.scene.window().apple_rx.view();
                    assert!(view.ask.is_none(), "{what}: not answered");
                    continue;
                }
                let cast: Vec<bool> = {
                    let given = &screen.scene.window().decisions;
                    given.iter().map(|(_, yes)| *yes).collect()
                };
                let other: Vec<String> = std::iter::from_fn(&mut screen.scene.sent)
                    .map(|(_, said)| said)
                    .collect();
                if asked.scene.starts_with("consent") {
                    assert_eq!(cast, [yes], "{what}");
                } else {
                    assert_eq!(other.len(), 1, "{what}: {other:?}");
                    assert!(other[0].ends_with(&yes.to_string()), "{what}: {other:?}");
                }
            }
        }
    }
}

/// In a window lower than any may be, the answers scroll and the warnings stay:
/// Allow never stands there without them.
#[test]
fn the_warnings_stay_when_the_answers_scroll() {
    let mut screen = Screen::new("consent-relay", (480.0, 224.0), 1.0, true);
    let end = screen.scroll_below("Allow it only if you gave");
    let c = end.control("Allow");
    assert!(c.shown.height() > 20.0, "{c:?}");
    for part in ["Conference laptop", NAME_WARNING, RELAY_WARNING] {
        let t = end.text(part);
        assert!(t.clip.expand(1.0).contains_rect(t.rect), "{t:?}");
    }
}

/// The files on offer scroll by themselves: Accept and Decline are in sight at
/// once, on a small window and on a board.
#[test]
fn many_files_do_not_push_the_answers_out_of_sight() {
    everywhere(&["files-offer", "files-offer-room"], |screen, page, _| {
        let hidden = |name: &&str| {
            let c = page.control(name);
            !c.shown.expand(1.0).contains_rect(c.rect)
        };
        let names = ["Accept", "Decline", "Stop files from this device"];
        let hidden: Vec<_> = names.iter().filter(|n| hidden(n)).collect();
        if hidden.is_empty() {
            return Vec::new();
        }
        vec![format!("{}: {hidden:?} not in sight", screen.what)]
    });
}

/// The end of a host says whose it is: it is in sight however long the host.
#[test]
fn the_end_of_a_long_host_is_in_sight() {
    everywhere(
        &["link-open", "link-open-room", "link-open-controlled"],
        |screen, page, _| {
            let host = page.texts.iter().find(|t| t.text == LONG_HOST);
            let host = host.expect("the whole host");
            let end = host.rect.bottom();
            let line = Rect::from_x_y_ranges(host.rect.x_range(), end - 20.0..=end);
            if host.clip.expand(1.0).contains_rect(line) {
                return Vec::new();
            }
            vec![format!("{}: {host:?}", screen.what)]
        },
    );
}

/// "Send link" is there with the cast, without a press on "More", and lies on
/// none of the other controls. It is dead while a device controls this one.
#[test]
fn a_link_can_be_sent_from_the_first_level() {
    let scenes = ["video-link", "video-link-controlled", "video-link-two"];
    everywhere(&scenes, |screen, page, _| {
        let mut faults = Vec::new();
        let send = page.control("Send link");
        if !send.shown.expand(1.0).contains_rect(send.rect) {
            faults.push(format!("{}: out of sight: {send:?}", screen.what));
        }
        let panel = |c: &&Control| c.layer == send.layer;
        for a in page.controls.iter().filter(panel) {
            for b in page.controls.iter().filter(|c| !panel(c)) {
                let both = a.shown.intersect(b.shown);
                if a.shown.is_positive() && both.width() > 0.5 && both.height() > 0.5 {
                    faults.push(format!("{}: {:?} on {:?}", screen.what, a.name, b.name));
                }
            }
        }
        faults
    });
    for (scene, wanted) in [
        ("video-link", Some("https://example.org/")),
        ("video-link-controlled", None),
    ] {
        let mut screen = Screen::new(scene, (1280.0, 720.0), 1.0, true);
        let at = screen.frame(vec![]).control("Send link").rect.center();
        screen.click(at);
        let sent = (screen.scene.sent)().map(|(_, link)| link);
        assert_eq!(sent.as_deref(), wanted, "{scene}");
    }
}

/// The code is in sight at once, and Cancel can be reached.
#[test]
fn a_code_is_in_sight_and_can_be_cancelled() {
    for (name, code) in [
        ("code", "123 456"),
        ("code-relay", "123 456"),
        ("code-room", "123 456"),
        ("code-over-video", "123 456"),
        ("apple-code", "1234"),
    ] {
        everywhere(&[name], |screen, page, _| {
            let mut faults = Vec::new();
            let shown = page.text(code);
            if !shown.clip.contains_rect(shown.rect) {
                faults.push(format!("{}: the code is cut off: {shown:?}", screen.what));
            }
            let end = screen.scroll_below(code);
            let cancel = end.control("Cancel");
            if !cancel.shown.expand(1.0).contains_rect(cancel.rect) {
                faults.push(format!("{}: Cancel is not in sight", screen.what));
            }
            faults
        });
    }
}

/// The next question must not start where the last one was scrolled to: "Allow"
/// would come before "Remember this device".
#[test]
fn a_new_question_starts_at_its_top() {
    // Lower than the window may be, so that it has to scroll.
    let mut screen = Screen::new("consent-long", (480.0, 200.0), 1.0, true);
    let remember = "Remember this device (no code next time)";
    let in_sight = |page: &Page| {
        let c = page.control(remember);
        c.shown.expand(1.0).contains_rect(c.rect)
    };
    let first = screen.frame(vec![]);
    assert!(in_sight(&first), "{:?}", first.control(remember));
    let end = screen.scroll_below(NAME_WARNING);
    assert!(!in_sight(&end), "this test needs a question that scrolls");
    let status = screen.scene.window().status.clone().unwrap();
    if let crate::net::Status::PendingConsent { connection, .. } = &mut *status.lock().unwrap() {
        *connection = openplay_signaling::ConnectionId::for_test(77);
    }
    screen.frame(vec![]);
    let page = screen.frame(vec![]);
    assert!(in_sight(&page), "{:?}", page.control(remember));
}

/// A page or question shorter than the window stands in its middle, and does so
/// from its first frame: a button never moves away from under a finger.
#[test]
fn what_fits_stands_in_the_middle_from_the_first_frame() {
    // The top and bottom of all that is drawn.
    let span = |page: &Page| {
        let texts = page.texts.iter().map(|t| t.rect);
        let all = texts.chain(page.controls.iter().map(|c| c.rect));
        let all = all.fold(Rect::NOTHING, Rect::union);
        (all.top(), all.bottom())
    };
    for name in ["waiting", "failed-lost", "consent", "code", "apple-consent"] {
        for size in [SIZES[1], SIZES[3], SIZES[4], SIZES[5]] {
            let mut screen = Screen::new(name, size, 1.0, true);
            let (top, bottom) = span(&screen.frame(vec![]));
            let off = (top - (size.1 - bottom)).abs();
            assert!(
                off <= 0.05 * size.1,
                "{name} at {size:?}: {top} to {bottom}"
            );
        }
    }
    let mut screen = Screen::new("waiting", (1280.0, 720.0), 1.0, true);
    let status = screen.scene.window().status.clone().unwrap();
    *status.lock().unwrap() = crate::net::Status::PendingConsent {
        sender_name: "Guest".into(),
        connection: openplay_signaling::ConnectionId::for_test(77),
        via_relay: false,
        files_only: false,
    };
    let first = screen.frame(vec![]).control("Allow").rect;
    for _ in 0..5 {
        screen.frame(vec![]);
    }
    assert_eq!(first, screen.frame(vec![]).control("Allow").rect);
}

/// What a person must see on opening the page is there without scrolling, in
/// the smallest window too.
#[test]
fn the_name_and_the_steps_need_no_scrolling() {
    for name in ["waiting", "waiting-long-name", "waiting-version"] {
        everywhere(&[name], |screen, page, _| {
            let mut faults = Vec::new();
            for part in ["Ready", "Open OpenPlay.", "Press Share.", "Pick \""] {
                let t = page.text(part);
                if t.rect.bottom() > screen.size.y {
                    faults.push(format!("{}: {part:?} needs scrolling", screen.what));
                }
            }
            faults
        });
    }
}

/// The first level speaks to a person who knows no networks.
#[test]
fn the_first_level_has_no_technical_words() {
    for name in [
        "waiting",
        "waiting-on",
        "waiting-version",
        "waiting-long-name",
        "waiting-apple-failed",
        "room",
        "failed-not-listed",
        "failed-lost",
        "failed-no-way",
        "failed-start",
        "failed-port",
    ] {
        let mut screen = Screen::new(name, (800.0, 600.0), 1.0, true);
        let text = screen.frame(vec![]).all_text();
        assert_eq!(technical_words(&text), [""; 0], "{name}: {text}");
    }
    // They are one press away.
    let mut screen = Screen::new("waiting", (800.0, 600.0), 1.0, true);
    let at = screen.frame(vec![]).control(NOT_LISTED).rect.center();
    screen.click(at);
    let text = screen.frame(vec![]).all_text();
    assert!(technical_words(&text).contains(&"port"), "{text}");
}

/// Everything the page had before is still there, one press down.
#[test]
fn more_holds_what_the_first_level_leaves_out() {
    let mut screen = Screen::new("waiting", (800.0, 600.0), 1.0, true);
    let page = screen.frame(vec![]);
    let first: BTreeSet<_> = page.names().into_iter().map(String::from).collect();
    let wanted: BTreeSet<_> = ["Fullscreen (F11)", NOT_LISTED, MORE]
        .map(String::from)
        .into();
    assert_eq!(first, wanted, "the first level");
    screen.click(page.control(MORE).rect.center());
    let page = screen.frame(vec![]);
    for part in [
        "Receive from iPhone",
        "Reach (EXPERIMENTAL)",
        "Show stats",
        "Settings",
        "Keyboard shortcuts",
        "About OpenPlay",
    ] {
        assert!(
            page.names().iter().any(|n| n.starts_with(part)),
            "no {part:?} in {:?}",
            page.names()
        );
    }
}

/// While others can reach this computer, the page says so with "More" closed.
#[test]
fn what_is_on_is_seen_without_opening_more() {
    let mut screen = Screen::new("waiting-on", (800.0, 600.0), 1.0, true);
    let page = screen.frame(vec![]);
    assert!(!screen.scene.window().open.more);
    page.text("Reach ID");
    page.text("New ID in");
    page.control("Turn Reach off");
    page.text("Screen Mirroring");
    // Not twice when it is open.
    let mut screen = Screen::new("waiting-on-more", (800.0, 600.0), 1.0, true);
    let text = screen.frame(vec![]).all_text();
    assert_eq!(text.matches("Reach ID").count(), 1, "{text}");
}

/// Every question is as large in room mode as the one for a cast.
#[test]
fn every_question_is_larger_in_room_mode() {
    for (scene, heading) in [
        ("consent", "Allow this device to cast?"),
        ("files-ask", "send you files?"),
        ("files-offer", "Accept 12 files?"),
        ("clipboard-ask", "Share clipboards"),
        ("camera-ask", "webcam?"),
    ] {
        let points = |name: &str| {
            let mut screen = Screen::new(name, (1280.0, 720.0), 1.0, true);
            screen.frame(vec![]).text(heading).points
        };
        let (usual, room) = (points(scene), points(&format!("{scene}-room")));
        assert!(room > 1.5 * usual, "{scene}: {usual} and {room}");
    }
}

/// The controls of a room screen with a remembered device and every section
/// open. `unlock`: after the admin typed the PIN.
fn room_controls(scene: &str, unlock: bool) -> BTreeSet<String> {
    let dir = std::env::temp_dir().join(format!("openplay-{scene}-{unlock}"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut screen = Screen::new(scene, (1920.0, 1080.0), 1.0, true);
    let w = screen.scene.window();
    let net = w.net.as_mut().expect("a network side");
    net.paired_for_test(dir.join("paired.json"));
    net.paired().remember("guest", "00").unwrap();
    if unlock {
        let room = w.room.as_mut().expect("a room");
        room.try_unlock("2468", std::time::Instant::now());
    }
    w.open = super::waiting::Sections {
        not_listed: true,
        more: true,
        details: true,
    };
    screen.frame(vec![]);
    let page = screen.frame(vec![]);
    std::fs::remove_dir_all(&dir).unwrap();
    let names = page.names().into_iter();
    // The switch of the other Apple receiver, where that one is installed.
    names
        .filter(|n| !n.ends_with("(AirPlay)"))
        .map(String::from)
        .collect()
}

/// Room mode keeps what it hid: Reach, and everything of the admin. These are
/// the controls the pages of a room had before they were made simpler, and
/// the closed sections.
#[test]
fn a_locked_room_offers_no_more_than_before() {
    let apple = "Receive from iPhone, iPad or Mac with OpenPlay's own receiver (beta)";
    let forget = "Forget remembered devices (1)";
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
    assert_eq!(
        room_controls("room-more", false),
        set(&["Admin", NOT_LISTED, MORE, apple, forget])
    );
    // No way to forget devices from the page of a fault, no switch, and no
    // text of the program: it is in the log, and shown once unlocked.
    assert_eq!(
        room_controls("failed-cast-details-room", false),
        set(&["Admin", NOT_LISTED])
    );
    let mut screen = Screen::new("failed-cast-details-room", (1920.0, 1080.0), 1.0, true);
    let text = screen.frame(vec![]).all_text();
    assert!(!text.contains("avdec_h264"), "{text}");

    // With a cast: no link can be sent or opened (the network side refuses
    // Pick Up in room mode), and nothing else came.
    assert_eq!(
        room_controls("video-room", false),
        set(&["Stop", "Draw", "Fullscreen (F11)", MORE, "Mute", "Volume"])
    );

    // The admin has what there was, on both pages.
    let admin = [
        "Lock room mode",
        "Fullscreen (F11)",
        NOT_LISTED,
        MORE,
        forget,
        "Show stats (S)",
        "Settings",
        "Keyboard shortcuts",
        "About OpenPlay",
    ];
    let mut wanted = set(&admin);
    wanted.insert(DETAILS.into());
    assert_eq!(room_controls("failed-cast-details-room", true), wanted);
    let mut wanted = set(&admin);
    wanted.insert(apple.into());
    assert_eq!(room_controls("room-more", true), wanted);

    // Its text is not smaller than it was.
    let page = Screen::new("room-more", (1920.0, 1080.0), 1.0, true).frame(vec![]);
    let name = page.text("Living room");
    assert!(name.points >= 72.0, "{name:?}");
    assert!(page.text("Open OpenPlay.").points >= 30.0);
}

/// OK and Cancel of the PIN pad can be reached in the smallest window too.
#[test]
fn the_pin_pad_can_be_reached_to_its_end() {
    everywhere(&["room-pin"], |screen, _, _| {
        let end = screen.scroll_at((screen.size * 0.5).to_pos2());
        let shown = |name| {
            let c = end.control(name);
            c.shown.expand(1.0).contains_rect(c.rect)
        };
        if shown("OK") && shown("Cancel") {
            return Vec::new();
        }
        vec![format!("{}: OK or Cancel is not in sight", screen.what)]
    });
}

/// An admin with a finger only can type the PIN while a question is on screen
/// and while a device controls this computer: the pad lies over the question,
/// and below the bar with "Stop control", which stays in sight.
#[test]
fn the_pin_pad_is_over_a_question_and_takes_a_finger() {
    for name in ["consent-over-video-room", "files-ask-controlled-room"] {
        for size in SIZES {
            let mut screen = Screen::new(name, size, 1.0, true);
            screen.scene.window().room.as_mut().unwrap().open_pad();
            for _ in 0..4 {
                screen.frame(vec![]);
            }
            for key in ["2", "4", "6", "8", "OK"] {
                let mut page = screen.frame(vec![]);
                let c = page.control(key);
                if !c.shown.expand(1.0).contains_rect(c.rect) {
                    // Turn the wheel over a key in sight until this one is.
                    let layer = c.layer;
                    let seen = |c: &&Control| c.layer == layer && c.shown.area() > 400.0;
                    let on = page.controls.iter().find(seen).expect("a key in sight");
                    let (at, to) = (on.shown.center(), c.rect.center());
                    page = screen.wheel(at, at.y - to.y);
                }
                if page.names().contains(&"Stop control") {
                    let bar = page.control("Stop control").rect;
                    assert!(!bar.intersects(page.control(key).shown), "{name} {size:?}");
                }
                screen.click(page.control(key).shown.center());
            }
            let w = screen.scene.window();
            let locked = w.room.as_ref().unwrap().is_locked();
            assert!(!locked, "{name} at {size:?}: the PIN did not arrive");
            // Nothing fell through to the question.
            assert_eq!(w.decisions, [], "{name} at {size:?}");
            assert!((screen.scene.sent)().is_none(), "{name} at {size:?}");
        }
    }
}

/// The bar over the picture: the few things a person needs, the rest a press
/// away, and short again when it comes up the next time.
#[test]
fn the_bar_over_the_picture_is_short_until_more_is_pressed() {
    let mut screen = Screen::new("video", (1280.0, 720.0), 1.0, true);
    let page = screen.frame(vec![]);
    let names: BTreeSet<_> = page.names().into_iter().map(String::from).collect();
    let wanted: BTreeSet<_> = ["Stop", "Draw", "Fullscreen (F11)", MORE, "Mute", "Volume"]
        .map(String::from)
        .into();
    assert_eq!(names, wanted);
    screen.click(page.control(MORE).rect.center());
    let page = screen.frame(vec![]);
    page.control("Second screen");
    page.control("Show stats (S)");
}
