//! Shared drawing vectors in `fixtures/drawing/`, which the Kotlin port
//! (`android/core-drawing`) must also pass (see `fixtures/README.md`).
//!
//! Drawing has no wire format: strokes never leave the board. So these pin the
//! rules, not bytes: what [`Board`] keeps after each scripted step, what
//! [`tidy::recognise`] makes of a stroke, and where a picture and a touch land
//! on screen ([`layout::picture_rect`], [`normalise`]). Each test builds its
//! file from what the Rust code does now and fails if the saved one differs.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures` writes
//! the files instead.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Pos2, Rect};
use openplay_signaling::ConnectionId;
use serde_json::{json, Value};

use super::super::layout::picture_rect;
use super::tidy::{self, samples, Shape};
use super::*;

const REGENERATE: &str = "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures";

/// Writes `fixtures/drawing/<name>` in regenerate mode, else fails if it differs.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/drawing")
        .join(name);
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fresh).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    // Through the same text and parser as the saved file, so that a float
    // compares equal whatever the parser's last-bit rounding.
    let fresh: Value = serde_json::from_str(&serde_json::to_string(&fresh).unwrap()).unwrap();
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/drawing/{name} ({e}). Write it with: {REGENERATE}")
        });
    assert!(
        same(&saved, &fresh),
        "fixtures/drawing/{name} no longer matches what the Rust code does. \
         Read the change, then write it with: {REGENERATE}"
    );
}

/// Equal, except that numbers may differ in their last bits: `sin`, `cos` and
/// `hypot` come from the platform's maths library, and Windows' differs from
/// macOS' and Linux's there. The Kotlin replay allows 1e-4 for the same
/// reason; this stays far tighter, so a real rule change still fails.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            x == y || (x - y).abs() <= 1e-5 * x.abs().max(y.abs()).max(1.0)
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[test]
fn numbers_may_differ_only_in_their_last_bits() {
    assert!(same(
        &json!([1.0, {"x": 0.3}]),
        &json!([1.000001, {"x": 0.3000001}])
    ));
    assert!(!same(&json!([1.0]), &json!([1.01])));
    assert!(!same(&json!({"x": 1}), &json!({"x": 1, "y": 2})));
    assert!(!same(&json!("a"), &json!("b")));
}

/// An `f32` as the shortest decimal that reads back as the same `f32`
/// (`0.1`, not `0.10000000149011612`), for a smaller file and an exact read.
fn f(v: f32) -> Value {
    json!(v
        .to_string()
        .parse::<f64>()
        .expect("an f32 prints as a number"))
}

fn p(v: Pos2) -> Value {
    json!([f(v.x), f(v.y)])
}

fn ps(v: &[Pos2]) -> Value {
    Value::Array(v.iter().copied().map(p).collect())
}

/// `[x, y, width, height]`, as the scripts give a picture.
fn r(v: Rect) -> Value {
    json!([f(v.min.x), f(v.min.y), f(v.width()), f(v.height())])
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

fn id_number(id: &ConnectionId) -> u64 {
    id.to_string()
        .strip_prefix("conn-")
        .and_then(|n| n.parse().ok())
        .expect("ConnectionId prints as conn-<n>")
}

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

fn colour(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

// ── Board scripts ──────────────────────────────────────────────────────────────

/// One step of a script, as it is written to the file and run here.
enum Step {
    Pointer(u64, Rect, Option<Pos2>),
    /// Pointer down at each point, then up: one stroke, as a finger draws it.
    Stroke(u64, Rect, Vec<Pos2>),
    SetDrawing(bool),
    SetPen(usize),
    SetTidy(bool),
    SetSpotlight(Option<u64>),
    Undo,
    Clear,
    Retain(Vec<u64>),
    EndStrokeUnlessShown(Vec<u64>),
}

impl Step {
    fn to_json(&self) -> Value {
        match self {
            Step::Pointer(t, pic, at) => {
                json!({"op": "pointer", "tile": t, "picture": r(*pic), "at": at.map(p)})
            }
            Step::Stroke(t, pic, pts) => {
                json!({"op": "stroke", "tile": t, "picture": r(*pic), "points": ps(pts)})
            }
            Step::SetDrawing(on) => json!({"op": "set_drawing", "on": on}),
            Step::SetPen(pen) => json!({"op": "set_pen", "pen": pen}),
            Step::SetTidy(on) => json!({"op": "set_tidy", "on": on}),
            Step::SetSpotlight(t) => json!({"op": "set_spotlight", "tile": t}),
            Step::Undo => json!({"op": "undo"}),
            Step::Clear => json!({"op": "clear"}),
            Step::Retain(ts) => json!({"op": "retain", "tiles": ts}),
            Step::EndStrokeUnlessShown(ts) => {
                json!({"op": "end_stroke_unless_shown", "shown": ts})
            }
        }
    }

    fn run(&self, board: &mut Board) {
        let id = |n: &u64| ConnectionId::for_test(*n);
        match self {
            Step::Pointer(t, pic, at) => board.pointer(id(t), *pic, *at),
            Step::Stroke(t, pic, pts) => {
                for pt in pts {
                    board.pointer(id(t), *pic, Some(*pt));
                }
                board.pointer(id(t), *pic, None);
            }
            Step::SetDrawing(on) => board.set_drawing(*on),
            Step::SetPen(pen) => board.pen = *pen,
            Step::SetTidy(on) => board.tidy = *on,
            Step::SetSpotlight(t) => board.spotlight = t.as_ref().map(id),
            Step::Undo => board.undo(),
            Step::Clear => board.clear(),
            Step::Retain(ts) => {
                let tiles: Vec<Tile> = ts.iter().map(|n| tile(*n)).collect();
                board.retain(&tiles);
            }
            Step::EndStrokeUnlessShown(ts) => {
                let shown: Vec<ConnectionId> = ts.iter().map(id).collect();
                board.end_stroke_unless_shown(&shown);
            }
        }
    }
}

/// Everything a port must agree on after a step. Tiles with no strokes left
/// are not listed: whether an empty list is kept is not behaviour.
fn state(board: &Board) -> Value {
    let mut tiles: Vec<(&ConnectionId, &Vec<Stroke>)> = board
        .strokes
        .iter()
        .filter(|(_, s)| !s.is_empty())
        .collect();
    tiles.sort_by_key(|(id, _)| **id);
    let strokes: Vec<Value> = tiles
        .into_iter()
        .map(|(id, strokes)| {
            let strokes: Vec<Value> = strokes
                .iter()
                .map(|s| {
                    json!({
                        "colour": colour(s.colour),
                        "points": ps(&s.points),
                        "head": s.head.map(|h| ps(&h)),
                    })
                })
                .collect();
            json!({"tile": id_number(id), "strokes": strokes})
        })
        .collect();
    json!({
        "drawing": board.drawing,
        "pen": board.pen,
        "tidy": board.tidy,
        "spotlight": board.spotlight.as_ref().map(id_number),
        "active": board.active.as_ref().map(id_number),
        "has_strokes": board.has_strokes(),
        "history": board.history.iter().map(id_number).collect::<Vec<_>>(),
        "strokes": strokes,
    })
}

/// Runs `steps` on a fresh board. With `each`, the state after every step is
/// kept; else only the final one (for the long scripts about the caps).
fn script(name: &str, each: bool, steps: Vec<Step>) -> Value {
    let mut board = Board::default();
    let mut out = Vec::new();
    for step in &steps {
        step.run(&mut board);
        let mut s = step.to_json();
        if each {
            s["state"] = state(&board);
        }
        out.push(s);
    }
    json!({"name": name, "steps": out, "final": state(&board)})
}

fn arrow_stroke() -> Vec<Pos2> {
    samples::jittered_path(
        &[
            pos2(50.0, 300.0),
            pos2(400.0, 300.0),
            pos2(355.0, 272.0),
            pos2(400.0, 300.0),
            pos2(355.0, 328.0),
        ],
        25,
        2.0,
    )
}

fn scribble(cx: f32, cy: f32, size: f32, n: usize) -> Vec<Pos2> {
    let mut w = samples::Wobble::new();
    (0..n)
        .map(|_| pos2(cx + size * w.next(), cy + size * w.next()))
        .collect()
}

fn board_scripts() -> Vec<Value> {
    use Step::*;
    let square = rect(0.0, 0.0, 100.0, 100.0);
    let wide = rect(0.0, 0.0, 600.0, 400.0);
    let offset = rect(100.0, 50.0, 400.0, 200.0);
    let wobbly_line: Vec<Pos2> = (0..=40)
        .map(|i| pos2(50.0 + 10.0 * i as f32, 100.0 + 4.0 * (i as f32).sin()))
        .collect();

    let mut caps = Vec::new();
    for i in 0..MAX_STROKES + 5 {
        caps.push(Stroke(
            1 + (i as u64 % 2),
            rect(0.0, 0.0, 1000.0, 1000.0),
            vec![pos2(i as f32, 0.0)],
        ));
    }
    let mut caps_then_undo = vec![SetTidy(false)];
    caps_then_undo.extend(caps);
    caps_then_undo.extend((0..MAX_STROKES - 3).map(|_| Undo));

    let long: Vec<Pos2> = (0..MAX_POINTS + 10)
        .map(|i| pos2(i as f32 * 2.0, 0.0))
        .collect();

    vec![
        script(
            "resize_keeps_the_spot_and_repeats_are_dropped",
            true,
            vec![Stroke(
                1,
                offset,
                vec![pos2(100.0, 50.0), pos2(300.0, 150.0), pos2(300.0, 150.0)],
            )],
        ),
        script(
            "off_the_picture_is_kept_on_its_edge",
            true,
            vec![
                Stroke(1, square, vec![pos2(-20.0, 250.0), pos2(50.0, 50.0)]),
                Stroke(1, rect(5.0, 5.0, 0.0, 0.0), vec![pos2(9.0, 9.0)]),
            ],
        ),
        script(
            "undo_on_any_tile_then_clear",
            true,
            vec![
                Stroke(1, square, vec![pos2(10.0, 10.0)]),
                SetPen(2),
                Stroke(2, square, vec![pos2(20.0, 20.0), pos2(30.0, 30.0)]),
                Stroke(1, square, vec![pos2(40.0, 40.0)]),
                Undo,
                Undo,
                Clear,
                Undo,
            ],
        ),
        script(
            "a_pen_past_the_last_is_the_last",
            true,
            vec![
                SetPen(9),
                Stroke(1, square, vec![pos2(10.0, 10.0)]),
                SetPen(1),
                Stroke(1, square, vec![pos2(20.0, 20.0)]),
                SetPen(3),
                Stroke(1, square, vec![pos2(30.0, 30.0)]),
            ],
        ),
        script("stroke_cap_oldest_first", false, caps_then_undo),
        script(
            "point_cap_oldest_first",
            false,
            vec![
                SetTidy(false),
                Stroke(1, rect(0.0, 0.0, 8000.0, 100.0), long),
            ],
        ),
        script(
            "points_under_a_pixel_apart_are_skipped",
            true,
            vec![Stroke(
                1,
                square,
                vec![
                    pos2(10.0, 10.0),
                    pos2(10.4, 10.0),
                    pos2(11.0, 10.0),
                    pos2(11.5, 10.5),
                ],
            )],
        ),
        script(
            "drawing_off_or_a_hidden_tile_ends_the_stroke",
            true,
            vec![
                SetDrawing(true),
                Pointer(1, square, Some(pos2(10.0, 10.0))),
                SetDrawing(false),
                SetDrawing(true),
                Pointer(1, square, Some(pos2(90.0, 90.0))),
                EndStrokeUnlessShown(vec![1]),
                EndStrokeUnlessShown(vec![2]),
                Pointer(1, square, Some(pos2(50.0, 90.0))),
                SetDrawing(false),
                Pointer(1, square, Some(pos2(50.0, 50.0))),
                EndStrokeUnlessShown(vec![1]),
            ],
        ),
        script(
            "drawing_mode_does_not_outlive_the_last_sender",
            true,
            vec![
                SetDrawing(true),
                SetPen(3),
                SetTidy(false),
                Retain(vec![1]),
                Retain(vec![]),
            ],
        ),
        script(
            "a_rough_circle_is_snapped_in_pixels",
            true,
            vec![Stroke(
                1,
                rect(40.0, 20.0, 800.0, 450.0),
                samples::noisy_circle(pos2(440.0, 245.0), 120.0),
            )],
        ),
        script(
            "an_arrow_is_one_undo",
            true,
            vec![
                Stroke(1, wide, vec![pos2(10.0, 10.0)]),
                Stroke(1, wide, arrow_stroke()),
                Undo,
                Undo,
            ],
        ),
        script(
            "tidy_off_or_a_scribble_keeps_the_stroke",
            true,
            vec![
                SetTidy(false),
                Stroke(1, wide, wobbly_line.clone()),
                Retain(vec![]),
                Stroke(1, wide, wobbly_line),
                Stroke(2, wide, scribble(300.0, 200.0, 80.0, 60)),
            ],
        ),
        script(
            "a_stroke_cut_short_by_draw_off_is_not_tidied",
            true,
            vec![
                SetDrawing(true),
                Pointer(1, wide, Some(pos2(50.0, 100.0))),
                Pointer(1, wide, Some(pos2(250.0, 100.0))),
                Pointer(1, wide, Some(pos2(450.0, 100.0))),
                SetDrawing(false),
                Pointer(1, wide, None),
            ],
        ),
        script(
            "a_sender_leaving_takes_its_strokes_and_spotlight",
            true,
            vec![
                Stroke(1, square, vec![pos2(10.0, 10.0)]),
                Pointer(2, square, Some(pos2(5.0, 5.0))),
                SetSpotlight(Some(2)),
                Retain(vec![1]),
                Undo,
                SetSpotlight(Some(1)),
                Retain(vec![1, 3]),
            ],
        ),
        script(
            "a_stroke_moved_to_another_tile_starts_anew",
            true,
            vec![
                Pointer(1, square, Some(pos2(10.0, 10.0))),
                Pointer(1, square, Some(pos2(20.0, 10.0))),
                Pointer(2, square, Some(pos2(30.0, 10.0))),
                Pointer(1, square, None),
                Pointer(2, square, Some(pos2(40.0, 10.0))),
                Pointer(2, square, None),
            ],
        ),
    ]
}

#[test]
fn board_fixtures() {
    let pens: Vec<Value> = PENS
        .iter()
        .zip(PEN_NAMES)
        .map(|(c, name)| json!({"name": name, "colour": colour(*c)}))
        .collect();
    check_fixture(
        "board.json",
        json!({
            "limits": {
                "max_strokes": MAX_STROKES,
                "max_points": MAX_POINTS,
                "min_step": f(MIN_STEP),
                "pen_width": f(PEN_WIDTH),
            },
            "pens": pens,
            "scripts": board_scripts(),
        }),
    );
}

// ── Tidy ───────────────────────────────────────────────────────────────────────

fn shape(s: &Shape) -> Value {
    let (outline, head) = s.outline();
    let mut v = match s {
        Shape::Line(a, b) => json!({"kind": "line", "from": p(*a), "to": p(*b)}),
        Shape::Arrow { from, tip, wings } => {
            json!({"kind": "arrow", "from": p(*from), "tip": p(*tip), "wings": ps(wings)})
        }
        Shape::Rectangle(rc) => json!({"kind": "rectangle", "min": p(rc.min), "max": p(rc.max)}),
        Shape::Ellipse(rc) => json!({"kind": "ellipse", "min": p(rc.min), "max": p(rc.max)}),
    };
    v["outline"] = ps(&outline);
    v["head"] = head.map(|h| ps(&h)).unwrap_or(Value::Null);
    v
}

#[test]
fn tidy_fixtures() {
    let wobbly: Vec<Pos2> = (0..=60)
        .map(|i| {
            let t = i as f32 / 60.0;
            pos2(50.0 + 400.0 * t, 50.0 + 200.0 * t + 6.0 * (t * 17.0).sin())
        })
        .collect();
    let jp = samples::jittered_path;
    let cases: Vec<(&str, Vec<Pos2>)> = vec![
        (
            "noisy_circle",
            samples::noisy_circle(pos2(300.0, 200.0), 100.0),
        ),
        (
            "noisy_ellipse_wide",
            samples::noisy_circle(pos2(300.0, 200.0), 100.0)
                .into_iter()
                .map(|q| pos2(300.0 + (q.x - 300.0) * 1.8, q.y))
                .collect(),
        ),
        (
            "hand_drawn_box",
            jp(
                &[
                    pos2(250.0, 102.0),
                    pos2(398.0, 98.0),
                    pos2(403.0, 301.0),
                    pos2(101.0, 297.0),
                    pos2(97.0, 103.0),
                    pos2(270.0, 100.0),
                ],
                20,
                3.0,
            ),
        ),
        ("wobbly_line", wobbly),
        ("arrow", arrow_stroke()),
        ("scribble", scribble(200.0, 200.0, 100.0, 80)),
        (
            "tick",
            jp(
                &[pos2(100.0, 200.0), pos2(150.0, 260.0), pos2(300.0, 60.0)],
                20,
                1.0,
            ),
        ),
        (
            "letter_l",
            jp(
                &[pos2(100.0, 100.0), pos2(100.0, 300.0), pos2(220.0, 300.0)],
                20,
                1.0,
            ),
        ),
        (
            "open_arc",
            samples::noisy_circle(pos2(300.0, 200.0), 100.0)[..50].to_vec(),
        ),
        ("short_mark", vec![pos2(10.0, 10.0), pos2(15.0, 12.0)]),
        ("one_point", vec![pos2(10.0, 10.0)]),
        ("no_points", vec![]),
        (
            "back_and_forth",
            jp(
                &[pos2(100.0, 100.0), pos2(400.0, 104.0), pos2(102.0, 108.0)],
                20,
                0.0,
            ),
        ),
        (
            "slanted_box",
            jp(
                &[
                    pos2(200.0, 50.0),
                    pos2(350.0, 200.0),
                    pos2(200.0, 350.0),
                    pos2(50.0, 200.0),
                    pos2(200.0, 50.0),
                ],
                20,
                0.0,
            ),
        ),
        (
            "square_exact",
            jp(
                &[
                    pos2(100.0, 100.0),
                    pos2(300.0, 100.0),
                    pos2(300.0, 300.0),
                    pos2(100.0, 300.0),
                    pos2(100.0, 100.0),
                ],
                20,
                0.0,
            ),
        ),
        (
            "line_up_and_left",
            vec![pos2(400.0, 300.0), pos2(250.0, 200.0), pos2(100.0, 100.0)],
        ),
    ];
    let cases: Vec<Value> = cases
        .into_iter()
        .map(|(name, points)| {
            let expect = tidy::recognise(&points)
                .as_ref()
                .map(shape)
                .unwrap_or(Value::Null);
            json!({"name": name, "points": ps(&points), "expect": expect})
        })
        .collect();
    check_fixture("tidy.json", json!({"cases": cases}));
}

// ── Where things land on screen ────────────────────────────────────────────────

#[test]
fn mapping_fixtures() {
    let areas = [
        rect(0.0, 0.0, 1920.0, 1080.0),
        rect(0.0, 0.0, 1366.0, 768.0),
        rect(0.0, 0.0, 1080.0, 2340.0),
        rect(0.3, 0.6, 1000.4, 700.6),
        rect(12.0, 40.0, 961.5, 540.5),
        rect(0.0, 0.0, 1440.0, 900.0),
        rect(5.0, 5.0, 0.0, 0.0),
    ];
    let images = [
        vec2(1920.0, 1080.0),
        vec2(3840.0, 2160.0),
        vec2(1364.0, 768.0),
        vec2(1600.0, 1200.0),
        vec2(1001.0, 1000.0),
        vec2(1450.0, 905.0),
        vec2(1432.0, 895.0),
        vec2(720.0, 1600.0),
        vec2(0.0, 0.0),
    ];
    let mut picture = Vec::new();
    for area in areas {
        for image in images {
            for ppp in [1.0, 1.25, 1.5, 2.0, 0.0] {
                picture.push(json!({
                    "area": r(area),
                    "image": [f(image.x), f(image.y)],
                    "pixels_per_point": f(ppp),
                    "picture": r(picture_rect(area, image, ppp)),
                }));
            }
        }
    }

    let pictures = [
        rect(0.0, 0.0, 100.0, 100.0),
        rect(100.0, 50.0, 400.0, 200.0),
        rect(240.0, 0.0, 1440.0, 1080.0),
        rect(0.0, 585.0, 1080.0, 1170.0),
        rect(5.0, 5.0, 0.0, 0.0),
        rect(5.0, 5.0, 0.5, 0.25),
    ];
    let positions = [
        pos2(0.0, 0.0),
        pos2(100.0, 50.0),
        pos2(300.0, 150.0),
        pos2(-20.0, 250.0),
        pos2(9.0, 9.0),
        pos2(960.0, 540.0),
        pos2(1700.0, 1200.0),
        pos2(5.3, 5.1),
    ];
    let mut normalised = Vec::new();
    for pic in pictures {
        for pos in positions {
            let n = normalise(pic, pos);
            normalised.push(json!({
                "picture": r(pic),
                "pos": p(pos),
                "point": p(n),
                "back": p(denormalise(pic, n)),
            }));
        }
    }
    check_fixture(
        "mapping.json",
        json!({"picture_rect": picture, "normalise": normalised}),
    );
}
