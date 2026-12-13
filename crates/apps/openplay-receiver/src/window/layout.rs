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
    fn spotlight_with_nothing_beside_it_is_the_grid() {
        let area = windows()[0];
        assert_eq!(spotlight(area, 1, 0), grid(area, 1));
        assert_eq!(spotlight(area, 3, 7), grid(area, 3));
    }
}
