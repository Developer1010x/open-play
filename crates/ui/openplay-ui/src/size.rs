//! How large everything is drawn: the text size the person chose, and the window's
//! own size, through egui's zoom factor. One factor for all of it, so text, buttons
//! and gaps keep their proportions and nothing has to be laid out twice.

use egui::Vec2;

/// The text sizes a person can choose from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextSize {
    #[default]
    Normal,
    Large,
    ExtraLarge,
}

impl TextSize {
    pub const ALL: [TextSize; 3] = [TextSize::Normal, TextSize::Large, TextSize::ExtraLarge];

    /// The word it is remembered by.
    pub fn id(self) -> &'static str {
        match self {
            TextSize::Normal => "normal",
            TextSize::Large => "large",
            TextSize::ExtraLarge => "extra_large",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            TextSize::Normal => "Normal",
            TextSize::Large => "Large",
            TextSize::ExtraLarge => "Extra large",
        }
    }

    fn factor(self) -> f32 {
        match self {
            TextSize::Normal => 1.0,
            TextSize::Large => 1.25,
            TextSize::ExtraLarge => 1.5,
        }
    }

    /// The next one up or down, or the same at the end.
    pub(crate) fn step(self, up: bool) -> Self {
        match (self, up) {
            (TextSize::Normal, true) | (TextSize::ExtraLarge, false) => TextSize::Large,
            (TextSize::Large, true) | (TextSize::ExtraLarge, true) => TextSize::ExtraLarge,
            (TextSize::Large, false) | (TextSize::Normal, false) => TextSize::Normal,
        }
    }
}

/// Every page fits into this many points. Larger text never makes a window smaller
/// than this for the page: the main button must stay in sight.
pub const LEAST_PAGE: Vec2 = Vec2::new(360.0, 480.0);

/// A window larger than this is a large screen, and probably looked at from across
/// a room: everything grows with it.
const LARGE_WINDOW: Vec2 = Vec2::new(1400.0, 900.0);
/// It does not grow for ever.
const MOST_GROWTH: f32 = 2.0;

/// The zoom factor for a window of `window` points (measured at zoom 1). `grow` is
/// whether a large window also makes everything larger.
pub fn zoom_for(window: Vec2, size: TextSize, grow: bool) -> f32 {
    let far = if grow {
        (window / LARGE_WINDOW).min_elem().clamp(1.0, MOST_GROWTH)
    } else {
        1.0
    };
    let room = (window / LEAST_PAGE).min_elem();
    let zoom = (size.factor() * far).min(room).max(1.0);
    // In steps, or every pixel of a resize would draw all letters anew.
    (zoom * 20.0 + 0.001).floor() / 20.0
}

/// The widest a page's column of text and buttons gets, in points.
pub const COLUMN_WIDTH: f32 = 640.0;

/// Lays out `contents` in one column: as wide as the window while it is narrow, and
/// in the middle with at most [`COLUMN_WIDTH`] when it is wide.
pub fn column<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = ui.available_width().min(COLUMN_WIDTH);
    let side = ((ui.available_width() - width) / 2.0).floor();
    egui::Frame::none()
        .outer_margin(egui::Margin::symmetric(side, 0.0))
        .show(ui, |ui| {
            ui.set_width(width);
            contents(ui)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_text_is_larger_but_never_leaves_too_little_room() {
        let window = Vec2::new(1000.0, 800.0);
        assert_eq!(zoom_for(window, TextSize::Normal, true), 1.0);
        assert_eq!(zoom_for(window, TextSize::Large, true), 1.25);
        assert_eq!(zoom_for(window, TextSize::ExtraLarge, true), 1.5);
        for (w, h) in [
            (420.0, 560.0),
            (480.0, 760.0),
            (800.0, 600.0),
            (3840.0, 2160.0),
        ] {
            for size in TextSize::ALL {
                for grow in [false, true] {
                    let zoom = zoom_for(Vec2::new(w, h), size, grow);
                    assert!(zoom >= 1.0);
                    assert!(w / zoom >= LEAST_PAGE.x - 0.01, "{w}x{h} {size:?}");
                    assert!(h / zoom >= LEAST_PAGE.y - 0.01, "{w}x{h} {size:?}");
                }
            }
        }
        // Smaller than any window we open: not shrunk, the page scrolls.
        assert_eq!(
            zoom_for(Vec2::new(200.0, 200.0), TextSize::Large, true),
            1.0
        );
    }

    #[test]
    fn a_large_window_makes_everything_larger() {
        let zoom = |w, h| zoom_for(Vec2::new(w, h), TextSize::Normal, true);
        assert_eq!(zoom(1280.0, 720.0), 1.0);
        assert!(zoom(1920.0, 1080.0) > 1.1);
        assert_eq!(zoom(3840.0, 2160.0), 2.0);
        assert_eq!(
            zoom_for(Vec2::new(3840.0, 2160.0), TextSize::Normal, false),
            1.0
        );
    }

    #[test]
    fn each_size_has_a_word_of_its_own_and_steps_stop_at_the_ends() {
        for size in TextSize::ALL {
            assert_eq!(TextSize::from_id(size.id()), Some(size));
        }
        assert_eq!(TextSize::from_id("huge"), None);
        assert_eq!(TextSize::Normal.step(true), TextSize::Large);
        assert_eq!(TextSize::Large.step(true), TextSize::ExtraLarge);
        assert_eq!(TextSize::ExtraLarge.step(true), TextSize::ExtraLarge);
        assert_eq!(TextSize::ExtraLarge.step(false), TextSize::Large);
        assert_eq!(TextSize::Normal.step(false), TextSize::Normal);
    }
}
