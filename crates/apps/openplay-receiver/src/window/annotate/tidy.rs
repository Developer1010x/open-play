//! Turns a finished hand-drawn stroke into the clean shape it was meant to be:
//! a straight line, an arrow, a rectangle or an ellipse. Anything else is left
//! exactly as drawn.
//!
//! The method is geometric fitting, not a trained model. The stroke is first
//! resampled to evenly spaced points, which is step 1 of the $1 recognizer
//! (Wobbrock, Wilson & Li, "Gestures without Libraries, Toolkits or Training",
//! UIST 2007), so a slow part of a stroke does not outweigh a fast one. Each
//! shape is then tested by how far the points stray from its ideal, in the
//! manner of the primitive fits in PaleoSketch (Paulson & Hammond, IUI 2008):
//! distance from the start-end segment for a line, a straight shaft plus a
//! short turned-back tail for an arrow, distance from the bounding box's edges
//! and corners for a rectangle, and the spread of the normalised radius for an
//! ellipse. No templates, no files, nothing stored, no network.
//!
//! Everything here works in screen pixels: the thresholds are about what a
//! person sees, and the picture is rarely square.

use egui::{pos2, vec2, Pos2, Rect, Vec2};

/// Points the stroke is resampled to ($1 uses 64 as well).
const SAMPLES: usize = 64;
/// A stroke smaller than this, in pixels, is handwriting or a dot: left alone.
const MIN_SIZE: f32 = 24.0;
/// Line: no point further from the start-end segment than this share of it.
const LINE_TOL: f32 = 0.07;
/// Line: path length at most this many times the start-end distance, so a
/// scribble kept inside a narrow band is not taken for a line.
const LINE_MAX_DETOUR: f32 = 1.2;
/// Arrow: head path length, as a share of the shaft, inclusive range.
const HEAD_MIN: f32 = 0.1;
const HEAD_MAX: f32 = 1.0;
/// Arrow: the head must reach at least this far sideways off the shaft line,
/// as a share of the shaft (otherwise it is the pen retracing the line).
const HEAD_SPREAD: f32 = 0.05;
/// Arrow: every head point within this share of the shaft from the tip.
const HEAD_REACH: f32 = 0.5;
/// Drawn arrowhead: wing length as a share of the shaft, clamped, and angle.
const WING_MIN: f32 = 0.08;
const WING_MAX: f32 = 0.3;
const WING_ANGLE: f32 = 0.5; // radians, about 29 degrees
/// Closed: start and end no further apart than this share of the bounding
/// box's diagonal.
const CLOSE_TOL: f32 = 0.2;
/// Closed shapes thinner than this (short side / long side) are not boxes or
/// ellipses but a line drawn back and forth.
const MIN_ASPECT: f32 = 0.1;
/// Rectangle: every point within this share of the short side from an edge
/// of the bounding box, and each corner visited within the same distance. A
/// circle's nearest point to a corner is 0.207 of its width away, and its
/// points at 45 degrees sit 0.146 from the edges, so circles fail both.
const RECT_TOL: f32 = 0.12;
/// Ellipse: mean and worst |r - 1|, where r is the point's radius normalised
/// by the bounding-box ellipse (1 is exactly on it).
const ELLIPSE_MEAN_TOL: f32 = 0.1;
const ELLIPSE_MAX_TOL: f32 = 0.25;
/// Segments in a drawn ellipse.
const ELLIPSE_SEGMENTS: usize = 64;

/// What a stroke was recognised as, in the coordinates it was given in.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shape {
    Line(Pos2, Pos2),
    /// Shaft from `from` to `tip`, and the free ends of the two head wings.
    Arrow {
        from: Pos2,
        tip: Pos2,
        wings: [Pos2; 2],
    },
    /// Axis-aligned: a box drawn at a slant is left as drawn.
    Rectangle(Rect),
    /// Axis-aligned ellipse filling `Rect`; a circle when it is square.
    Ellipse(Rect),
}

impl Shape {
    /// The shape as one polyline to paint, plus arrowhead wings if any.
    pub(super) fn outline(&self) -> (Vec<Pos2>, Option<[Pos2; 2]>) {
        match *self {
            Shape::Line(a, b) => (vec![a, b], None),
            Shape::Arrow { from, tip, wings } => (vec![from, tip], Some(wings)),
            // Starts and ends mid-edge so the seam is not on a corner, where
            // two butt-ended line ends would leave a notch.
            Shape::Rectangle(r) => {
                let top = pos2(r.center().x, r.min.y);
                (
                    vec![
                        top,
                        r.right_top(),
                        r.right_bottom(),
                        r.left_bottom(),
                        r.left_top(),
                        top,
                    ],
                    None,
                )
            }
            Shape::Ellipse(r) => {
                let (c, radii) = (r.center(), r.size() / 2.0);
                let points = (0..=ELLIPSE_SEGMENTS)
                    .map(|i| {
                        let a = i as f32 / ELLIPSE_SEGMENTS as f32 * std::f32::consts::TAU;
                        c + vec2(radii.x * a.cos(), radii.y * a.sin())
                    })
                    .collect();
                (points, None)
            }
        }
    }
}

/// Recognises a finished stroke, or `None` to keep it as drawn.
pub(super) fn recognise(points: &[Pos2]) -> Option<Shape> {
    if points.len() < 2 || path_length(points) < MIN_SIZE {
        return None;
    }
    let pts = resample(points, SAMPLES);
    let (start, end) = (pts[0], pts[pts.len() - 1]);

    if is_line(&pts) {
        return Some(Shape::Line(start, end));
    }
    if let Some(arrow) = arrow(&pts) {
        return Some(arrow);
    }

    let bbox = Rect::from_points(&pts);
    let (w, h) = (bbox.width(), bbox.height());
    let closed = (end - start).length() <= CLOSE_TOL * bbox.size().length();
    if !closed || w.max(h) < MIN_SIZE || w.min(h) < MIN_ASPECT * w.max(h) {
        return None;
    }
    if is_rectangle(&pts, bbox) {
        return Some(Shape::Rectangle(bbox));
    }
    if is_ellipse(&pts, bbox) {
        return Some(Shape::Ellipse(bbox));
    }
    None
}

/// Straight: close to the start-end segment, and without doubling back.
fn is_line(pts: &[Pos2]) -> bool {
    let (start, end) = (pts[0], pts[pts.len() - 1]);
    let chord = (end - start).length();
    chord >= MIN_SIZE
        && path_length(pts) <= LINE_MAX_DETOUR * chord
        && pts
            .iter()
            .all(|p| distance_to_line(*p, start, end) <= LINE_TOL * chord)
}

/// A straight shaft to the point furthest from the start, then a short head
/// that turns back from that tip and spreads sideways.
fn arrow(pts: &[Pos2]) -> Option<Shape> {
    let from = pts[0];
    let tip_at = (0..pts.len()).max_by(|&a, &b| {
        (pts[a] - from)
            .length()
            .total_cmp(&(pts[b] - from).length())
    })?;
    let (shaft, head) = (&pts[..=tip_at], &pts[tip_at..]);
    let tip = pts[tip_at];
    let length = (tip - from).length();
    if head.len() < 2 || !is_line(shaft) {
        return None;
    }
    let head_length = path_length(head);
    let spread = head
        .iter()
        .map(|p| distance_to_line(*p, from, tip))
        .fold(0.0, f32::max);
    let reach = head.iter().map(|p| (*p - tip).length()).fold(0.0, f32::max);
    if !(HEAD_MIN * length..=HEAD_MAX * length).contains(&head_length)
        || spread < HEAD_SPREAD * length
        || reach > HEAD_REACH * length
    {
        return None;
    }
    let back = (from - tip) / length;
    let wing = reach.clamp(WING_MIN * length, WING_MAX * length);
    let wings = [
        tip + rotate(back, WING_ANGLE) * wing,
        tip + rotate(back, -WING_ANGLE) * wing,
    ];
    Some(Shape::Arrow { from, tip, wings })
}

/// Every point hugs an edge of the bounding box, and every corner is visited.
fn is_rectangle(pts: &[Pos2], bbox: Rect) -> bool {
    let tol = RECT_TOL * bbox.width().min(bbox.height());
    let near_edge = pts.iter().all(|p| {
        let d = (p.x - bbox.min.x)
            .abs()
            .min((p.x - bbox.max.x).abs())
            .min((p.y - bbox.min.y).abs())
            .min((p.y - bbox.max.y).abs());
        d <= tol
    });
    let corners = [
        bbox.left_top(),
        bbox.right_top(),
        bbox.right_bottom(),
        bbox.left_bottom(),
    ];
    near_edge
        && corners
            .iter()
            .all(|c| pts.iter().any(|p| (*p - *c).length() <= tol))
}

/// Every point near the ellipse inscribed in the bounding box.
fn is_ellipse(pts: &[Pos2], bbox: Rect) -> bool {
    let (c, radii) = (bbox.center(), bbox.size() / 2.0);
    let errors: Vec<f32> = pts
        .iter()
        .map(|p| {
            let d = (*p - c) / radii;
            (d.length() - 1.0).abs()
        })
        .collect();
    let mean = errors.iter().sum::<f32>() / errors.len() as f32;
    mean <= ELLIPSE_MEAN_TOL && errors.iter().all(|e| *e <= ELLIPSE_MAX_TOL)
}

/// $1 step 1: `n` points evenly spaced along the path.
fn resample(points: &[Pos2], n: usize) -> Vec<Pos2> {
    let interval = path_length(points) / (n - 1) as f32;
    let mut out = Vec::with_capacity(n);
    out.push(points[0]);
    let mut prev = points[0];
    let mut acc = 0.0;
    for &next in &points[1..] {
        let mut seg = (next - prev).length();
        while acc + seg >= interval && out.len() < n {
            let q = prev + (next - prev) * ((interval - acc) / seg);
            out.push(q);
            prev = q;
            seg = (next - prev).length();
            acc = 0.0;
        }
        acc += seg;
        prev = next;
    }
    // Rounding can leave the last point out.
    while out.len() < n {
        out.push(points[points.len() - 1]);
    }
    out
}

fn path_length(points: &[Pos2]) -> f32 {
    points.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}

/// Distance from `p` to the infinite line through `a` and `b`.
fn distance_to_line(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len = ab.length();
    if len == 0.0 {
        return (p - a).length();
    }
    (ab.x * (p.y - a.y) - ab.y * (p.x - a.x)).abs() / len
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

#[cfg(test)]
pub(super) mod samples {
    //! Synthetic hand-drawn strokes, shared with the board's tests.

    use std::f32::consts::TAU;

    use egui::{pos2, Pos2};

    /// Deterministic jitter in -1..1, so the tests do not flake.
    pub(in crate::window::annotate) struct Wobble(u32);

    impl Wobble {
        pub(in crate::window::annotate) fn new() -> Self {
            Wobble(0x9E37_79B9)
        }

        pub(in crate::window::annotate) fn next(&mut self) -> f32 {
            // xorshift32
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
        }
    }

    /// A circle drawn by hand: radius off by up to 5%, overshooting the start.
    pub(in crate::window::annotate) fn noisy_circle(c: Pos2, r: f32) -> Vec<Pos2> {
        let mut w = Wobble::new();
        (0..90)
            .map(|i| {
                let a = 0.7 + i as f32 / 84.0 * TAU;
                let rr = r * (1.0 + 0.05 * w.next());
                pos2(c.x + rr * a.cos(), c.y + rr * a.sin())
            })
            .collect()
    }

    /// Straight segments from corner to corner, each point jittered.
    pub(in crate::window::annotate) fn jittered_path(
        corners: &[Pos2],
        per_side: usize,
        jitter: f32,
    ) -> Vec<Pos2> {
        let mut w = Wobble::new();
        let mut out = Vec::new();
        for pair in corners.windows(2) {
            for i in 0..per_side {
                let t = i as f32 / per_side as f32;
                let p = pair[0] + (pair[1] - pair[0]) * t;
                out.push(pos2(p.x + jitter * w.next(), p.y + jitter * w.next()));
            }
        }
        out.push(corners[corners.len() - 1]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;

    #[test]
    fn a_noisy_circle_becomes_an_ellipse_around_it() {
        let Some(Shape::Ellipse(r)) = recognise(&noisy_circle(pos2(300.0, 200.0), 100.0)) else {
            panic!("not an ellipse");
        };
        assert!((r.center() - pos2(300.0, 200.0)).length() < 8.0, "{r:?}");
        assert!((r.width() - 200.0).abs() < 15.0, "{r:?}");
        assert!((r.height() - 200.0).abs() < 15.0, "{r:?}");
    }

    #[test]
    fn a_hand_drawn_box_becomes_a_rectangle() {
        // Starts mid-edge, corners slightly off, overshoots at the end.
        let stroke = jittered_path(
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
        );
        let Some(Shape::Rectangle(r)) = recognise(&stroke) else {
            panic!("not a rectangle: {:?}", recognise(&stroke));
        };
        assert!((r.min - pos2(100.0, 100.0)).length() < 10.0, "{r:?}");
        assert!((r.max - pos2(400.0, 300.0)).length() < 10.0, "{r:?}");
    }

    #[test]
    fn a_wobbly_line_becomes_straight_between_its_ends() {
        let stroke: Vec<Pos2> = (0..=60)
            .map(|i| {
                let t = i as f32 / 60.0;
                let wobble = 6.0 * (t * 17.0).sin();
                pos2(50.0 + 400.0 * t, 50.0 + 200.0 * t + wobble)
            })
            .collect();
        let Some(Shape::Line(a, b)) = recognise(&stroke) else {
            panic!("not a line");
        };
        assert!((a - stroke[0]).length() < 1.0);
        assert!((b - stroke[60]).length() < 1.0);
    }

    #[test]
    fn a_line_with_a_head_becomes_an_arrow() {
        let stroke = jittered_path(
            &[
                pos2(50.0, 300.0),
                pos2(400.0, 300.0),
                pos2(355.0, 272.0),
                pos2(400.0, 300.0),
                pos2(355.0, 328.0),
            ],
            25,
            2.0,
        );
        let Some(Shape::Arrow { from, tip, wings }) = recognise(&stroke) else {
            panic!("not an arrow: {:?}", recognise(&stroke));
        };
        assert!((from - pos2(50.0, 300.0)).length() < 5.0);
        assert!((tip - pos2(400.0, 300.0)).length() < 8.0);
        // One wing each side of the shaft, both behind the tip.
        assert!(wings[0].x < tip.x && wings[1].x < tip.x);
        assert!(
            (wings[0].y - 300.0) * (wings[1].y - 300.0) < 0.0,
            "{wings:?}"
        );
    }

    #[test]
    fn scribbles_ticks_and_small_marks_are_left_as_drawn() {
        let mut w = Wobble::new();
        let scribble: Vec<Pos2> = (0..80)
            .map(|_| pos2(200.0 + 100.0 * w.next(), 200.0 + 100.0 * w.next()))
            .collect();
        assert_eq!(recognise(&scribble), None);

        let tick = jittered_path(
            &[pos2(100.0, 200.0), pos2(150.0, 260.0), pos2(300.0, 60.0)],
            20,
            1.0,
        );
        assert_eq!(recognise(&tick), None);

        let letter_l = jittered_path(
            &[pos2(100.0, 100.0), pos2(100.0, 300.0), pos2(220.0, 300.0)],
            20,
            1.0,
        );
        assert_eq!(recognise(&letter_l), None);

        // An open arc (a "C") is not closed, so not a circle.
        let arc: Vec<Pos2> = noisy_circle(pos2(300.0, 200.0), 100.0)[..50].to_vec();
        assert_eq!(recognise(&arc), None);

        assert_eq!(recognise(&[pos2(10.0, 10.0), pos2(15.0, 12.0)]), None);
        assert_eq!(recognise(&[pos2(10.0, 10.0)]), None);
    }

    #[test]
    fn a_circle_is_not_a_rectangle_and_a_box_is_not_an_ellipse() {
        let circle = resample(&noisy_circle(pos2(300.0, 200.0), 100.0), SAMPLES);
        assert!(!is_rectangle(&circle, Rect::from_points(&circle)));
        let square = resample(
            &jittered_path(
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
            SAMPLES,
        );
        assert!(!is_ellipse(&square, Rect::from_points(&square)));
    }

    #[test]
    fn resampling_gives_evenly_spaced_points_from_end_to_end() {
        let pts = resample(&[pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(100.0, 0.0)], 11);
        assert_eq!(pts.len(), 11);
        for (i, p) in pts.iter().enumerate() {
            assert!((p.x - i as f32 * 10.0).abs() < 1e-3, "{pts:?}");
        }
    }
}
