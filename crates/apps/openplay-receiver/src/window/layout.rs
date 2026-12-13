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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn spotlight_with_nothing_beside_it_is_the_grid() {
        let area = windows()[0];
        assert_eq!(spotlight(area, 1, 0), grid(area, 1));
        assert_eq!(spotlight(area, 3, 7), grid(area, 3));
    }
}
