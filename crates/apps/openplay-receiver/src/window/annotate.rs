//! What the person at the board controls: which sender is shown large, and
//! the lines drawn over the video.
//!
//! All of it stays on this screen. Nothing is sent to a sender and nothing is
//! saved: strokes live in memory and go when they are cleared or when the
//! sender they were drawn on leaves.

use std::collections::HashMap;

use egui::{pos2, Color32, Pos2, Rect};
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use crate::net::Tile;

/// Pens to choose from. White first: it shows on most slides.
pub(super) const PENS: [Color32; 5] = [
    Color32::WHITE,
    theme::WARNING,
    theme::DANGER,
    theme::SUCCESS,
    theme::ACCENT,
];

const PEN_WIDTH: f32 = 4.0;

/// One line drawn without lifting the finger.
struct Stroke {
    colour: Color32,
    /// 0..1 across the picture it was drawn on, so it stays on the same spot
    /// of the picture when the tile is resized or moved.
    points: Vec<Pos2>,
}

/// State of the presenter controls, kept by the window.
#[derive(Default)]
pub(super) struct Board {
    /// Sender shown large, the others in a strip.
    pub spotlight: Option<ConnectionId>,
    /// Touch and mouse draw instead of pressing tiles.
    pub drawing: bool,
    /// Index into [`PENS`].
    pub pen: usize,
    strokes: HashMap<ConnectionId, Vec<Stroke>>,
    /// Which tile each stroke went to, oldest first, so undo removes the last
    /// one whichever tile it is on.
    history: Vec<ConnectionId>,
    /// Tile whose last stroke is still being drawn.
    active: Option<ConnectionId>,
}

impl Board {
    /// Forgets the strokes and spotlight of senders which left.
    pub(super) fn retain(&mut self, tiles: &[Tile]) {
        let present = |id: &ConnectionId| tiles.iter().any(|t| t.id == *id);
        self.strokes.retain(|id, _| present(id));
        self.history.retain(present);
        if !self.active.as_ref().is_some_and(present) {
            self.active = None;
        }
        if !self.spotlight.as_ref().is_some_and(present) {
            self.spotlight = None;
        }
    }

    /// Feeds one frame of pointer input on `tile`, whose picture is `picture`.
    pub(super) fn pointer(&mut self, tile: ConnectionId, picture: Rect, down_at: Option<Pos2>) {
        match down_at {
            Some(pos) => {
                let point = normalise(picture, pos);
                if self.active == Some(tile) {
                    self.extend(point);
                } else {
                    self.begin(tile, point);
                }
            }
            None if self.active == Some(tile) => self.active = None,
            None => {}
        }
    }

    fn begin(&mut self, tile: ConnectionId, point: Pos2) {
        let colour = PENS[self.pen.min(PENS.len() - 1)];
        self.strokes.entry(tile).or_default().push(Stroke {
            colour,
            points: vec![point],
        });
        self.history.push(tile);
        self.active = Some(tile);
    }

    fn extend(&mut self, point: Pos2) {
        let Some(tile) = self.active else { return };
        if let Some(stroke) = self.strokes.get_mut(&tile).and_then(|s| s.last_mut()) {
            if stroke.points.last() != Some(&point) {
                stroke.points.push(point);
            }
        }
    }

    /// Removes the last stroke drawn, on any tile.
    pub(super) fn undo(&mut self) {
        let Some(tile) = self.history.pop() else {
            return;
        };
        if let Some(strokes) = self.strokes.get_mut(&tile) {
            strokes.pop();
        }
        if self.active == Some(tile) {
            self.active = None;
        }
    }

    /// Removes every stroke on every tile.
    pub(super) fn clear(&mut self) {
        self.strokes.clear();
        self.history.clear();
        self.active = None;
    }

    pub(super) fn has_strokes(&self) -> bool {
        !self.history.is_empty()
    }

    /// Paints the strokes of `tile` over its `picture`.
    pub(super) fn paint(&self, painter: &egui::Painter, tile: ConnectionId, picture: Rect) {
        for stroke in self.strokes.get(&tile).into_iter().flatten() {
            let points: Vec<Pos2> = stroke
                .points
                .iter()
                .map(|p| denormalise(picture, *p))
                .collect();
            if let [dot] = points[..] {
                painter.circle_filled(dot, PEN_WIDTH / 2.0, stroke.colour);
            } else {
                painter.add(egui::Shape::line(
                    points,
                    egui::Stroke::new(PEN_WIDTH, stroke.colour),
                ));
            }
        }
    }
}

/// Screen position to 0..1 across `picture`, kept on the picture.
fn normalise(picture: Rect, pos: Pos2) -> Pos2 {
    let size = picture.size().max(egui::Vec2::splat(1.0));
    let p = (pos - picture.min) / size;
    pos2(p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0))
}

fn denormalise(picture: Rect, p: Pos2) -> Pos2 {
    picture.min + p.to_vec2() * picture.size()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn tile(id: u64) -> Tile {
        Tile {
            id: ConnectionId::for_test(id),
            sender_name: format!("sender {id}"),
            connected: true,
            frame: Arc::new(Mutex::new(Default::default())),
            counters: None,
        }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), egui::vec2(w, h))
    }

    /// Draws one stroke on `id` through the same path the window uses.
    fn draw(board: &mut Board, id: u64, picture: Rect, points: &[Pos2]) {
        let id = ConnectionId::for_test(id);
        for p in points {
            board.pointer(id, picture, Some(*p));
        }
        board.pointer(id, picture, None);
    }

    fn points(board: &Board, id: u64) -> Vec<Vec<Pos2>> {
        board
            .strokes
            .get(&ConnectionId::for_test(id))
            .into_iter()
            .flatten()
            .map(|s| s.points.clone())
            .collect()
    }

    #[test]
    fn a_stroke_stays_on_the_same_spot_of_the_picture_when_resized() {
        let mut board = Board::default();
        let small = rect(100.0, 50.0, 400.0, 200.0);
        draw(
            &mut board,
            1,
            small,
            &[pos2(100.0, 50.0), pos2(300.0, 150.0), pos2(300.0, 150.0)],
        );
        // Repeated points are not stored twice.
        assert_eq!(
            points(&board, 1),
            vec![vec![pos2(0.0, 0.0), pos2(0.5, 0.5)]]
        );
        // Twice the size elsewhere on screen: the middle is still the middle.
        let large = rect(0.0, 0.0, 800.0, 400.0);
        assert_eq!(denormalise(large, pos2(0.5, 0.5)), pos2(400.0, 200.0));
    }

    #[test]
    fn a_stroke_off_the_picture_is_kept_on_its_edge() {
        let picture = rect(0.0, 0.0, 100.0, 100.0);
        assert_eq!(normalise(picture, pos2(-20.0, 250.0)), pos2(0.0, 1.0));
        // A picture with no size yet does not divide by zero.
        let empty = rect(5.0, 5.0, 0.0, 0.0);
        assert!(normalise(empty, pos2(9.0, 9.0)).x.is_finite());
    }

    #[test]
    fn undo_removes_the_last_stroke_on_any_tile_then_clear_removes_all() {
        let mut board = Board::default();
        let picture = rect(0.0, 0.0, 100.0, 100.0);
        draw(&mut board, 1, picture, &[pos2(10.0, 10.0)]);
        board.pen = 2;
        draw(
            &mut board,
            2,
            picture,
            &[pos2(20.0, 20.0), pos2(30.0, 30.0)],
        );
        draw(&mut board, 1, picture, &[pos2(40.0, 40.0)]);
        assert_eq!(points(&board, 1).len(), 2);
        assert_eq!(board.strokes[&ConnectionId::for_test(2)][0].colour, PENS[2]);

        board.undo();
        assert_eq!(points(&board, 1), vec![vec![pos2(0.1, 0.1)]]);
        assert_eq!(points(&board, 2).len(), 1);
        board.undo();
        assert!(points(&board, 2).is_empty());

        board.clear();
        assert!(!board.has_strokes());
        assert!(points(&board, 1).is_empty());
        board.undo(); // Nothing left: no panic.
    }

    #[test]
    fn a_sender_leaving_takes_its_strokes_and_spotlight_with_it() {
        let mut board = Board::default();
        let picture = rect(0.0, 0.0, 100.0, 100.0);
        draw(&mut board, 1, picture, &[pos2(10.0, 10.0)]);
        // Sender 2 leaves in the middle of a stroke.
        board.pointer(ConnectionId::for_test(2), picture, Some(pos2(5.0, 5.0)));
        board.spotlight = Some(ConnectionId::for_test(2));

        board.retain(&[tile(1)]);
        assert!(points(&board, 2).is_empty());
        assert_eq!(board.active, None);
        assert_eq!(board.spotlight, None);
        assert_eq!(points(&board, 1).len(), 1);
        // Undo now reaches sender 1's stroke, not the one which left.
        board.undo();
        assert!(!board.has_strokes());
    }
}
