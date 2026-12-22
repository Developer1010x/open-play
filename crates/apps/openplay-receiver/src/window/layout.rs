//! Where each sender's tile goes: an even grid, or one large tile with the
//! others in a strip below it. Pure maths, so it is tested without a GPU.

use egui::{pos2, vec2, Rect};
use openplay_ui as theme;

/// Space between two tiles.
const GAP: f32 = 4.0;
/// Share of the window height the strip takes under a large tile.
const STRIP_SHARE: f32 = 0.22;

/// Splits `area` into `count` tiles: side by side for two, then rows of two,
/// then rows of three. A tall window stacks two instead.
pub(super) fn grid(area: Rect, count: usize) -> Vec<Rect> {
    let columns = match count {
        0 | 1 => 1,
        2 if area.height() > area.width() => 1,
        2..=4 => 2,
        _ => 3,
    };
    let rows = count.div_ceil(columns).max(1);
    let size = vec2(
        (area.width() - GAP * (columns - 1) as f32) / columns as f32,
        (area.height() - GAP * (rows - 1) as f32) / rows as f32,
    );
    (0..count)
        .map(|i| {
            let step = vec2((i % columns) as f32, (i / columns) as f32);
            Rect::from_min_size(area.min + step * (size + vec2(GAP, GAP)), size)
        })
        .collect()
}

/// Tile `big` takes most of `area`; the others share a strip along the bottom,
/// in their usual order. Falls back to [`grid`] when there is nothing to put
/// beside the large tile.
pub(super) fn spotlight(area: Rect, count: usize, big: usize) -> Vec<Rect> {
    if count < 2 || big >= count {
        return grid(area, count);
    }
    // Tall enough to hold a button, never more than half the window.
    let strip_height = (area.height() * STRIP_SHARE)
        .max(theme::TOUCH_TARGET * 2.0)
        .min(area.height() / 2.0);
    let main = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - strip_height - GAP));
    let strip = Rect::from_min_max(pos2(area.min.x, area.max.y - strip_height), area.max);
    let small = count - 1;
    let width = (strip.width() - GAP * (small - 1) as f32) / small as f32;
    let mut rects: Vec<Rect> = (0..small)
        .map(|i| {
            Rect::from_min_size(
                strip.min + vec2(i as f32 * (width + GAP), 0.0),
                vec2(width, strip_height),
            )
        })
        .collect();
    rects.insert(big, main);
    rects
}

/// How much smaller than its area a picture may be and still be drawn 1:1, to
/// absorb rounding between pixels and points.
const SNAP: f32 = 0.01;

/// Where a picture goes in `area`: pixel for pixel when its size matches,
/// else as large as fits, keeping its shape. `image` is in physical pixels;
/// `pixels_per_point` is the screen's scale, so a 4K picture on a 4K screen at
/// 200% is still 1:1. Both corners are put on whole pixels: a 1:1 picture is
/// then not blurred across two, and the edges of a scaled one are sharp.
pub(super) fn picture_rect(area: Rect, image: egui::Vec2, pixels_per_point: f32) -> Rect {
    if image.x <= 0.0 || image.y <= 0.0 || pixels_per_point <= 0.0 {
        return area;
    }
    // Worked in physical pixels, within the whole ones inside the area, so
    // rounding never takes the picture past an edge.
    let lo = (area.min.to_vec2() * pixels_per_point).ceil();
    let room = (area.max.to_vec2() * pixels_per_point).floor() - lo;
    if room.x <= 0.0 || room.y <= 0.0 {
        return area;
    }
    let mut scale = (room.x / image.x).min(room.y / image.y);
    // Only when it fits: snapping a picture a little larger than the area
    // would cut off its edges.
    if (1.0..=1.0 + SNAP).contains(&scale) {
        scale = 1.0;
    }
    let size = (image * scale).round().min(room);
    let min = lo + ((room - size) / 2.0).floor();
    Rect::from_min_size((min / pixels_per_point).to_pos2(), size / pixels_per_point)
}

/// Width of the Disconnect and Make large buttons, and the space at the edge.
const BUTTON_W: f32 = 142.0;
const EDGE: f32 = 8.0;

/// Where the per-tile buttons go in `tile`: Disconnect, then Make large to its
/// left. A button which does not fit inside its own tile is left out, so that
/// buttons of neighbouring tiles never overlap and a tap cannot reach the
/// wrong sender. (A tile too small for Disconnect can still be made full
/// window by a double tap.)
pub(super) fn tile_buttons(tile: Rect) -> (Option<Rect>, Option<Rect>) {
    let at = |right: f32| {
        Rect::from_min_size(
            tile.right_top() + vec2(-right, EDGE),
            vec2(BUTTON_W, theme::TOUCH_TARGET),
        )
    };
    let fits = |r: Rect| r.min.x >= tile.min.x + EDGE && r.max.y <= tile.max.y - EDGE;
    let disconnect = at(BUTTON_W + EDGE);
    let large = at(2.0 * BUTTON_W + 2.0 * EDGE);
    let first = fits(disconnect).then_some(disconnect);
    let second = (first.is_some() && fits(large)).then_some(large);
    (first, second)
}

/// Width of the Mute button and of the volume slider in a video tile.
const MUTE_W: f32 = 84.0;
const VOLUME_W: f32 = 150.0;

/// Where the volume controls of a video tile go: the Mute button and the
/// slider to its right, at the top right of `tile`, below the tile's own
/// buttons when `below_buttons`. `None` if they do not fit inside the tile, so
/// they can never reach into a neighbour. Returns `(mute, slider)`.
pub(super) fn audio_controls(tile: Rect, below_buttons: bool) -> Option<(Rect, Rect)> {
    let top = if below_buttons {
        2.0 * EDGE + theme::TOUCH_TARGET
    } else {
        EDGE
    };
    let size = |w: f32| vec2(w, theme::TOUCH_TARGET);
    let slider = Rect::from_min_size(
        pos2(tile.right() - EDGE - VOLUME_W, tile.top() + top),
        size(VOLUME_W),
    );
    let mute = Rect::from_min_size(
        pos2(slider.left() - EDGE - MUTE_W, slider.top()),
        size(MUTE_W),
    );
    let fits = mute.min.x >= tile.min.x + EDGE && slider.max.y <= tile.max.y - EDGE;
    fits.then_some((mute, slider))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_volume_controls_stay_inside_their_tile_or_are_left_out() {
        let big = Rect::from_min_size(pos2(100.0, 50.0), vec2(600.0, 300.0));
        for below in [false, true] {
            let (mute, slider) = audio_controls(big, below).expect("fits");
            assert!(big.contains_rect(mute) && big.contains_rect(slider));
            assert!(!mute.intersects(slider));
        }
        // Below the tile's buttons, so no overlap with Disconnect.
        let (buttons, _) = tile_buttons(big);
        let (mute, _) = audio_controls(big, true).unwrap();
        assert!(!buttons.unwrap().intersects(mute));
        let narrow = Rect::from_min_size(pos2(100.0, 50.0), vec2(200.0, 300.0));
        assert_eq!(audio_controls(narrow, false), None);
        let short = Rect::from_min_size(pos2(100.0, 50.0), vec2(600.0, 60.0));
        assert_eq!(audio_controls(short, false), None);
    }

    fn assert_fits(area: Rect, tiles: &[Rect], what: &str) {
        for (i, a) in tiles.iter().enumerate() {
            assert!(a.width() > 0.0 && a.height() > 0.0, "{what}: {a:?}");
            assert!(area.expand(0.5).contains_rect(*a), "{what}: {a:?}");
            for b in &tiles[i + 1..] {
                assert!(!a.shrink(1.0).intersects(*b), "{what}: {a:?} {b:?}");
            }
        }
    }

    fn windows() -> [Rect; 3] {
        [
            Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0)),
            Rect::from_min_size(pos2(10.0, 20.0), vec2(1080.0, 1920.0)),
            Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 360.0)),
        ]
    }

    #[test]
    fn tiles_never_overlap_and_stay_inside_the_window() {
        for area in windows() {
            for count in 1..=6 {
                let tiles = grid(area, count);
                assert_eq!(tiles.len(), count);
                assert_fits(area, &tiles, &format!("grid {count}"));
            }
        }
    }

    #[test]
    fn spotlight_tiles_never_overlap_and_stay_inside_the_window() {
        for area in windows() {
            for count in 2..=6 {
                for big in 0..count {
                    let tiles = spotlight(area, count, big);
                    assert_eq!(tiles.len(), count);
                    assert_fits(area, &tiles, &format!("spotlight {count}/{big}"));
                    // The chosen one is the largest, and keeps its place.
                    let largest = tiles
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.area().total_cmp(&b.1.area()))
                        .map(|(i, _)| i);
                    assert_eq!(largest, Some(big), "{count}/{big}");
                    // The strip stays tall enough to tap.
                    for (i, small) in tiles.iter().enumerate() {
                        if i != big {
                            assert!(small.height() >= theme::TOUCH_TARGET, "{small:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tile_buttons_stay_inside_their_own_tile_and_never_overlap() {
        let areas = [
            vec2(639.0, 359.0),
            vec2(500.0, 300.0),
            vec2(320.0, 240.0),
            vec2(200.0, 200.0),
            vec2(640.0, 360.0) - vec2(1.0, 0.0),
        ];
        for size in areas {
            let area = Rect::from_min_size(pos2(3.0, 4.0), size);
            for count in 1..=5 {
                let mut layouts = vec![grid(area, count)];
                if count >= 2 {
                    layouts.extend((0..count).map(|big| spotlight(area, count, big)));
                }
                for tiles in layouts {
                    let mut buttons = Vec::new();
                    for (i, tile) in tiles.iter().enumerate() {
                        let (a, b) = tile_buttons(*tile);
                        for r in a.into_iter().chain(b) {
                            assert!(tile.contains_rect(r), "{size:?} {count}: {r:?} {tile:?}");
                            buttons.push((i, r));
                        }
                    }
                    for (n, (_, a)) in buttons.iter().enumerate() {
                        for (_, b) in &buttons[n + 1..] {
                            assert!(!a.intersects(*b), "{size:?} {count}: {a:?} {b:?}");
                        }
                    }
                }
            }
        }
        // A roomy tile gets both buttons.
        let roomy = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0));
        let (a, b) = tile_buttons(roomy);
        assert!(a.is_some() && b.is_some());
    }

    #[test]
    fn a_matching_second_screen_is_drawn_pixel_for_pixel() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0));
        assert_eq!(picture_rect(screen, vec2(1920.0, 1080.0), 1.0), screen);
        // A 4K screen at 200%: 3840x2160 pixels are 1920x1080 points.
        assert_eq!(picture_rect(screen, vec2(3840.0, 2160.0), 2.0), screen);
        // Off by a pixel or two (an odd screen, even video) is still 1:1.
        let odd = Rect::from_min_size(egui::Pos2::ZERO, vec2(1366.0, 768.0));
        let r = picture_rect(odd, vec2(1364.0, 768.0), 1.0);
        assert_eq!(r.size(), vec2(1364.0, 768.0));
        assert_eq!(r.min, pos2(1.0, 0.0));
    }

    #[test]
    fn a_second_screen_of_another_size_fills_the_screen_keeping_its_shape() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0));
        // Smaller: scaled up, never left as a small box in the middle.
        assert_eq!(picture_rect(screen, vec2(1280.0, 720.0), 1.0), screen);
        // Larger: scaled down.
        assert_eq!(picture_rect(screen, vec2(3840.0, 2160.0), 1.0), screen);
        // Another shape: as large as fits, centred, on whole pixels.
        let r = picture_rect(screen, vec2(1600.0, 1200.0), 1.0);
        assert_eq!(r.size(), vec2(1440.0, 1080.0));
        assert_eq!(r.min, pos2(240.0, 0.0));
        let r = picture_rect(screen, vec2(1001.0, 1000.0), 1.5);
        assert_eq!(r.min.x * 1.5, (r.min.x * 1.5).round());
        assert!(screen.contains_rect(r), "{r:?}");
    }

    /// Areas on fractional points (a split between tiles, a 125 % screen):
    /// the snapped corners stay inside, on whole pixels. Before 22 Dec 2026
    /// (round 3) the end was rounded outwards, up to half a pixel past.
    #[test]
    fn snapping_never_leaves_the_area() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            for offset in [0.0, 0.3, 0.5, 0.7] {
                for (w, h) in [(1000.4, 700.6), (1440.0, 900.0), (961.5, 540.5)] {
                    let area = Rect::from_min_size(pos2(offset, offset * 2.0), vec2(w, h));
                    for image in [
                        vec2(1920.0, 1080.0),
                        vec2(1001.0, 999.0),
                        vec2(1440.0, 900.0),
                    ] {
                        let r = picture_rect(area, image, ppp);
                        assert!(area.contains_rect(r), "{ppp} {area:?} {image:?}: {r:?}");
                        for v in [r.min.x, r.min.y, r.max.x, r.max.y] {
                            let p = v * ppp;
                            assert!(
                                (p - p.round()).abs() < 1e-3,
                                "{ppp} {area:?} {image:?}: {r:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_picture_slightly_larger_than_the_area_is_shrunk_not_cut() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(1440.0, 900.0));
        let r = picture_rect(area, vec2(1450.0, 905.0), 1.0);
        assert!(area.contains_rect(r), "{r:?} spills out of {area:?}");
        // Slightly smaller is still drawn 1:1.
        let r = picture_rect(area, vec2(1432.0, 895.0), 1.0);
        assert_eq!(r.size(), vec2(1432.0, 895.0));
    }

    #[test]
    fn a_second_screen_without_a_size_takes_the_area() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        assert_eq!(picture_rect(screen, vec2(0.0, 0.0), 1.0), screen);
        assert_eq!(picture_rect(screen, vec2(10.0, 10.0), 0.0), screen);
    }

    #[test]
    fn spotlight_with_nothing_beside_it_is_the_grid() {
        let area = windows()[0];
        assert_eq!(spotlight(area, 1, 0), grid(area, 1));
        assert_eq!(spotlight(area, 3, 7), grid(area, 3));
    }
}
