//! The app icon in its seven colours.
//!
//! The artwork is `data/icons/variants/*.svg`, one shape for all. Here the same
//! numbers are drawn twice: with egui shapes inside the window ([`paint`]) and as
//! pixels for the window and the tray ([`pixels`]). Tests compare both the numbers
//! and the colours with the SVG files.

use std::path::Path;
use std::sync::Arc;

use egui::{pos2, vec2, Color32, Mesh, Pos2, Rect, Shape, Stroke, Vec2};

/// Which colours the icon has. The app's own colours do not change with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconColour {
    #[default]
    Indigo,
    Blue,
    Teal,
    Lime,
    Sunset,
    Violet,
    Coral,
}

struct Palette {
    /// The tile, from its top left to its bottom right corner.
    tile: [Color32; 2],
    /// The screen and its stand.
    screen: Color32,
    arrow: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

impl IconColour {
    pub const ALL: [IconColour; 7] = [
        IconColour::Indigo,
        IconColour::Blue,
        IconColour::Teal,
        IconColour::Lime,
        IconColour::Sunset,
        IconColour::Violet,
        IconColour::Coral,
    ];

    /// The name in `config.toml`, and of the SVG file.
    pub fn id(self) -> &'static str {
        match self {
            IconColour::Indigo => "indigo",
            IconColour::Blue => "blue",
            IconColour::Teal => "teal",
            IconColour::Lime => "lime",
            IconColour::Sunset => "sunset",
            IconColour::Violet => "violet",
            IconColour::Coral => "coral",
        }
    }

    /// The colour with this `config.toml` name, if there is one.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// The name shown to people.
    pub fn label(self) -> &'static str {
        match self {
            IconColour::Indigo => "Indigo and amber",
            IconColour::Blue => "Blue",
            IconColour::Teal => "Teal to blue",
            IconColour::Lime => "Deep teal and lime",
            IconColour::Sunset => "Sunset",
            IconColour::Violet => "Violet and mint",
            IconColour::Coral => "Coral and navy",
        }
    }

    /// The artwork itself, for the launcher.
    pub fn svg(self) -> &'static str {
        macro_rules! art {
            ($name:literal) => {
                include_str!(concat!("../../../../data/icons/variants/", $name, ".svg"))
            };
        }
        match self {
            IconColour::Indigo => art!("indigo"),
            IconColour::Blue => art!("blue"),
            IconColour::Teal => art!("teal"),
            IconColour::Lime => art!("lime"),
            IconColour::Sunset => art!("sunset"),
            IconColour::Violet => art!("violet"),
            IconColour::Coral => art!("coral"),
        }
    }

    fn palette(self) -> Palette {
        let (from, to, screen, arrow) = match self {
            IconColour::Indigo => (0x4a5be6, 0x2b2f9c, 0xffffff, 0xffc146),
            IconColour::Blue => (0x6a9bff, 0x3458d8, 0xffffff, 0xffffff),
            IconColour::Teal => (0x0fa08f, 0x1553c4, 0xffffff, 0xffffff),
            IconColour::Lime => (0x138a78, 0x06504f, 0xffffff, 0xc5f24d),
            IconColour::Sunset => (0xf2552c, 0xb81e66, 0xffffff, 0xffffff),
            IconColour::Violet => (0x7c47e8, 0x451fa3, 0xffffff, 0x6df2c3),
            IconColour::Coral => (0xff8a5c, 0xf45f3d, 0x1b1f4c, 0x1b1f4c),
        };
        Palette {
            tile: [hex(from), hex(to)],
            screen: hex(screen),
            arrow: hex(arrow),
        }
    }
}

// The shared shape, in the units of the SVG files (512 x 512).
const SIZE: f32 = 512.0;
const TILE_ROUNDING: f32 = 114.0;
/// The faint light edge inside the tile.
const EDGE_INSET: f32 = 3.0;
const EDGE_WIDTH: f32 = 6.0;
const EDGE_ROUNDING: f32 = 111.0;
const EDGE_OPACITY: f32 = 0.22;
/// Left, top, width, height, corner radius.
const SCREEN: [f32; 5] = [66.0, 86.0, 314.0, 260.0, 60.0];
const SCREEN_LINE: f32 = 40.5;
const STAND: [f32; 5] = [130.0, 397.0, 187.0, 41.0, 20.5];
const ARROW: [Pos2; 3] = [pos2(250.0, 146.0), pos2(451.0, 217.0), pos2(250.0, 288.0)];
/// Width of the line around the arrow, and of the gap it cuts in the screen.
const ARROW_LINE: f32 = 28.0;
const GAP_LINE: f32 = 70.0;

fn rect_of([x, y, w, h, _]: [f32; 5]) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

/// Outline of the shape with these corners (clockwise on screen), grown by `r`
/// with round corners.
fn rounded(corners: &[Pos2], r: f32) -> Vec<Pos2> {
    const STEPS: usize = 12;
    let n = corners.len();
    // The outward direction of the edge that starts at corner `i`.
    let outward = |i: usize| {
        let along = (corners[(i + 1) % n] - corners[i % n]).normalized();
        vec2(along.y, -along.x)
    };
    let mut points = Vec::with_capacity(n * (STEPS + 1));
    for (i, corner) in corners.iter().enumerate() {
        let from = outward(i + n - 1).angle();
        let turn = (outward(i).angle() - from).rem_euclid(std::f32::consts::TAU);
        for step in 0..=STEPS {
            let angle = from + turn * step as f32 / STEPS as f32;
            points.push(*corner + Vec2::angled(angle) * r);
        }
    }
    points
}

/// The corners [`rounded`] needs for a rectangle whose rounding is `r`.
fn corners(rect: Rect, r: f32) -> [Pos2; 4] {
    let r = rect.shrink(r);
    [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ]
}

/// Draws the icon in `rect`. `arrow_shift` moves the arrow to the left, in SVG
/// units, and `arrow_opacity` fades it; `0.0, 1.0` is the finished icon.
pub fn paint(
    painter: &egui::Painter,
    rect: Rect,
    colour: IconColour,
    arrow_shift: f32,
    arrow_opacity: f32,
) {
    let palette = colour.palette();
    let scale = rect.width() / SIZE;
    let at = |p: Pos2| rect.min + p.to_vec2() * scale;
    let place = |r: Rect| Rect::from_min_max(at(r.min), at(r.max));
    let whole = Rect::from_min_size(Pos2::ZERO, Vec2::splat(SIZE));
    // Half a pixel each side fades out, or the edges would be jagged.
    let soft = 0.5 / (scale * painter.ctx().pixels_per_point()).max(f32::EPSILON);

    // Any part of the tile, in the colour the tile has there.
    let tile = |corners: &[Pos2], r: f32| {
        // Straight between the two sRGB colours, as SVG does it.
        let shade = |p: Pos2| {
            let t = ((p.x + p.y) / (2.0 * SIZE)).clamp(0.0, 1.0);
            mix(palette.tile[0], palette.tile[1], t)
        };
        let inner = rounded(corners, r - soft);
        let outer = rounded(corners, r + soft);
        let n = inner.len() as u32;
        let mut mesh = Mesh::default();
        for p in inner.iter().chain(&outer) {
            mesh.colored_vertex(at(*p), shade(*p));
        }
        for v in &mut mesh.vertices[n as usize..] {
            v.color = Color32::TRANSPARENT;
        }
        for i in 1..n - 1 {
            mesh.add_triangle(0, i, i + 1);
        }
        for i in 0..n {
            let next = (i + 1) % n;
            mesh.add_triangle(i, next, n + i);
            mesh.add_triangle(next, n + next, n + i);
        }
        Shape::mesh(mesh)
    };

    painter.add(tile(&corners(whole, TILE_ROUNDING), TILE_ROUNDING));
    // egui strokes a rectangle outside its edge; SVG centres the line on it.
    let ring = |r: Rect, rounding: f32, width: f32, colour: Color32| {
        let half = width / 2.0;
        painter.rect_stroke(
            place(r.shrink(half)),
            (rounding - half) * scale,
            Stroke::new(width * scale, colour),
        );
    };
    ring(
        whole.shrink(EDGE_INSET),
        EDGE_ROUNDING,
        EDGE_WIDTH,
        Color32::WHITE.gamma_multiply(EDGE_OPACITY),
    );
    ring(rect_of(SCREEN), SCREEN[4], SCREEN_LINE, palette.screen);
    painter.rect_filled(place(rect_of(STAND)), STAND[4] * scale, palette.screen);
    if arrow_opacity > 0.0 {
        let arrow = ARROW.map(|p| p - vec2(arrow_shift, 0.0));
        painter.add(tile(&arrow, GAP_LINE / 2.0));
        let points = rounded(&arrow, ARROW_LINE / 2.0)
            .into_iter()
            .map(at)
            .collect();
        painter.add(Shape::convex_polygon(
            points,
            palette.arrow.gamma_multiply(arrow_opacity),
            Stroke::NONE,
        ));
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |a: u8, b: u8| egui::lerp(f32::from(a)..=f32::from(b), t).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// Signed distance from `p` to a rounded rectangle; negative inside.
fn rect_distance(p: Pos2, rect: Rect, rounding: f32) -> f32 {
    let q = (p - rect.center()).abs() - rect.size() / 2.0 + Vec2::splat(rounding);
    q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - rounding
}

/// Signed distance from `p` to the arrow's triangle; negative inside.
fn arrow_distance(p: Pos2) -> f32 {
    let mut nearest = f32::MAX;
    let mut inside = true;
    for i in 0..3 {
        let (a, b) = (ARROW[i], ARROW[(i + 1) % 3]);
        let (edge, to) = (b - a, p - a);
        let along = (to.dot(edge) / edge.length_sq()).clamp(0.0, 1.0);
        nearest = nearest.min((to - edge * along).length());
        inside &= edge.x * to.y - edge.y * to.x >= 0.0;
    }
    if inside {
        -nearest
    } else {
        nearest
    }
}

/// The icon as `size` x `size` pixels: red, green, blue, alpha, with the alpha
/// not multiplied in.
pub fn pixels(colour: IconColour, size: u32) -> Vec<u8> {
    let palette = colour.palette();
    let unit = SIZE / size as f32;
    let cover = |distance: f32| (0.5 - distance / unit).clamp(0.0, 1.0);
    let whole = Rect::from_min_size(Pos2::ZERO, Vec2::splat(SIZE));
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = pos2((x as f32 + 0.5) * unit, (y as f32 + 0.5) * unit);
            let tile = cover(rect_distance(p, whole, TILE_ROUNDING));
            let edge = rect_distance(p, whole.shrink(EDGE_INSET), EDGE_ROUNDING);
            let screen = rect_distance(p, rect_of(SCREEN), SCREEN[4]);
            let gap = cover(arrow_distance(p) - GAP_LINE / 2.0);
            let stand = rect_distance(p, rect_of(STAND), STAND[4]);

            let mut c = mix(palette.tile[0], palette.tile[1], (p.x + p.y) / (2.0 * SIZE));
            c = mix(
                c,
                Color32::WHITE,
                EDGE_OPACITY * cover(edge.abs() - EDGE_WIDTH / 2.0),
            );
            c = mix(
                c,
                palette.screen,
                cover(screen.abs() - SCREEN_LINE / 2.0) * (1.0 - gap),
            );
            c = mix(
                c,
                palette.arrow,
                cover(arrow_distance(p) - ARROW_LINE / 2.0),
            );
            c = mix(c, palette.screen, cover(stand));
            out.extend([c.r(), c.g(), c.b(), (tile * 255.0).round() as u8]);
        }
    }
    out
}

/// The icon for a window: its title bar, and the Dock or task bar where eframe
/// sets those from it.
pub fn window_icon(colour: IconColour) -> Arc<egui::IconData> {
    const SIDE: u32 = 256;
    Arc::new(egui::IconData {
        rgba: pixels(colour, SIDE),
        width: SIDE,
        height: SIDE,
    })
}

fn current_id() -> egui::Id {
    egui::Id::new("openplay-ui-icon-colour")
}

/// Sets the colour [`picture`] uses.
pub(crate) fn set_current(ctx: &egui::Context, colour: IconColour) {
    ctx.data_mut(|d| d.insert_temp(current_id(), colour));
}

/// The app icon as a small picture in the window, in the user's colour.
pub fn picture(ui: &mut egui::Ui, size: f32) {
    let colour = ui
        .ctx()
        .data(|d| d.get_temp::<IconColour>(current_id()))
        .unwrap_or_default();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint(ui.painter(), rect, colour, 0.0, 1.0);
}

/// What [`set_launcher_icon`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherIcon {
    Written,
    Removed,
    /// There was nothing to do.
    Unchanged,
    /// A file that is not ours is there. It was left alone.
    NotOurs,
    /// A folder on the way is a link, which OpenPlay did not make. Nothing was
    /// written.
    LinkedFolder,
}

/// SHA-256 of every launcher icon any OpenPlay version has written. When an
/// SVG changes, add its new sum and keep the old ones: a file an older version
/// wrote is still ours, and may be replaced or removed.
const SHIPPED: [&str; 7] = [
    "cc4b91ff55bb87e6f62d7ff2f90c80bf63174c91fe6579a317d76b27e318a05f", // indigo
    "ee55aa8a07ca9abcc276b54af292d4c43073329afe23171d07c851a108d2d271", // blue
    "bd6875b2e368f0623c23ad9de12f8f6ea3e111a5c3c082fe4deefde4b107d39e", // teal
    "c4bf73f603706d813dba9df1fcd36737a5f30f350051bfe140df1afeef16d505", // lime
    "9a5e3e09c207ebeb6717b8f065cb226841b74e4fe5e734589474201f9952a412", // sunset
    "a03eb762ee281b8359b3e813a9dfb528eed47ef82ea937fc22e2d4177e78ed38", // violet
    "8c197494868b6d280cf98dd57ed1e5aac0656dcc74ddf17cb8b542240f5888ec", // coral
];

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn is_ours(bytes: &[u8]) -> bool {
    SHIPPED.contains(&sha256_hex(bytes).as_str())
}

/// The folders between the user's data folder and the icon:
/// `icons/hicolor/scalable/apps`.
const OWN_FOLDERS: usize = 4;

/// Makes the desktop's launcher show `colour`, through the user's own icon file
/// at `path`, which wins over the installed icon. The default colour needs no
/// file. Only a file that is exactly one of our own is ever replaced or removed,
/// and nothing is written through a folder that is a link.
pub fn set_launcher_icon(path: &Path, colour: IconColour) -> std::io::Result<LauncherIcon> {
    for folder in path.ancestors().skip(1).take(OWN_FOLDERS) {
        if std::fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_symlink()) {
            return Ok(LauncherIcon::LinkedFolder);
        }
    }
    let old = match std::fs::symlink_metadata(path) {
        // A link or a folder was made by somebody else.
        Ok(meta) if !meta.is_file() => return Ok(LauncherIcon::NotOurs),
        Ok(_) => Some(std::fs::read(path)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old.as_deref().is_some_and(|old| !is_ours(old)) {
        return Ok(LauncherIcon::NotOurs);
    }
    if colour == IconColour::default() {
        if old.is_none() {
            return Ok(LauncherIcon::Unchanged);
        }
        std::fs::remove_file(path)?;
        return Ok(LauncherIcon::Removed);
    }
    if old.as_deref() == Some(colour.svg().as_bytes()) {
        return Ok(LauncherIcon::Unchanged);
    }
    let Some(folder) = path.parent() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    std::fs::create_dir_all(folder)?;
    // Made again after creating them: one may have been swapped for a link.
    for folder in path.ancestors().skip(1).take(OWN_FOLDERS) {
        if std::fs::symlink_metadata(folder).is_ok_and(|m| m.file_type().is_symlink()) {
            return Ok(LauncherIcon::LinkedFolder);
        }
    }
    let temp = folder.join(format!(".org.openplay.OpenPlay.{}.new", std::process::id()));
    // Fails, and removes nothing, if something is at that name already.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        use std::io::Write;
        file.write_all(colour.svg().as_bytes())?;
        file.sync_all()?;
        if old.is_some() {
            // Ours, checked above: replaced in one step.
            std::fs::rename(&temp, path)
        } else {
            // A link fails if a file appeared meanwhile, so nothing is replaced.
            std::fs::hard_link(&temp, path)
        }
    })();
    drop(file);
    // Made above, so ours; after a rename the name is gone already.
    if old.is_none() || result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    match result {
        Ok(()) => Ok(LauncherIcon::Written),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(LauncherIcon::NotOurs),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything between `start` and the next `"`, for each place it occurs.
    fn all_after<'a>(text: &'a str, start: &str) -> Vec<&'a str> {
        text.split(start)
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect()
    }

    fn colour_of(text: &str) -> Color32 {
        hex(u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap())
    }

    #[test]
    fn every_variant_is_there_with_its_own_name() {
        for c in IconColour::ALL {
            assert_eq!(IconColour::from_id(c.id()), Some(c));
            assert!(
                c.svg()
                    .contains(&format!("<title>OpenPlay ({})</title>", c.label())),
                "{c:?}: the title in the SVG is not {:?}",
                c.label()
            );
        }
        assert_eq!(IconColour::default().id(), "indigo");
        assert_eq!(IconColour::from_id("Teal"), None);
        assert_eq!(IconColour::from_id(""), None);
        // No file is without a variant.
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../data/icons/variants");
        let svgs = std::fs::read_dir(folder)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension() == Some("svg".as_ref()))
            .count();
        assert_eq!(svgs, IconColour::ALL.len());
        // Every variant is in the list of files the launcher may own.
        for c in IconColour::ALL {
            assert!(
                is_ours(c.svg().as_bytes()),
                "add the SHA-256 of {c:?} to SHIPPED"
            );
        }
    }

    #[test]
    fn the_colours_are_those_of_the_svg_files() {
        for c in IconColour::ALL {
            let palette = c.palette();
            let stops = all_after(c.svg(), "stop-color=\"");
            assert_eq!(stops.len(), 2);
            assert_eq!([colour_of(stops[0]), colour_of(stops[1])], palette.tile);
            let line = |marker: &str| {
                let line = c.svg().lines().find(|l| l.contains(marker)).unwrap();
                line.to_string()
            };
            let screen = line("mask=\"url(#gap)\"");
            assert_eq!(
                colour_of(all_after(&screen, " stroke=\"")[0]),
                palette.screen
            );
            let stand = line("rx=\"20.5\"");
            assert_eq!(colour_of(all_after(&stand, "fill=\"")[0]), palette.screen);
            let arrow = line("stroke-width=\"28\"");
            assert_eq!(colour_of(all_after(&arrow, "fill=\"")[0]), palette.arrow);
            assert_eq!(colour_of(all_after(&arrow, " stroke=\"")[0]), palette.arrow);
        }
    }

    #[test]
    fn the_shape_is_that_of_the_svg_files() {
        let [a, b, c] = ARROW;
        let arrow = format!("M{} {} L{} {} L{} {} Z", a.x, a.y, b.x, b.y, c.x, c.y);
        let rect = |[x, y, w, h, r]: [f32; 5]| {
            format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{r}\"")
        };
        let edge = SIZE - 2.0 * EDGE_INSET;
        let expected = [
            format!("viewBox=\"0 0 {SIZE} {SIZE}\""),
            "x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\"".to_string(),
            format!("<rect width=\"{SIZE}\" height=\"{SIZE}\" rx=\"{TILE_ROUNDING}\""),
            rect([EDGE_INSET, EDGE_INSET, edge, edge, EDGE_ROUNDING]),
            format!("stroke-opacity=\".22\" stroke-width=\"{EDGE_WIDTH}\""),
            rect(SCREEN),
            format!("stroke-width=\"{SCREEN_LINE}\" mask=\"url(#gap)\""),
            rect(STAND),
            format!("<path d=\"{arrow}\" fill=\"#000\" stroke=\"#000\" stroke-width=\"{GAP_LINE}\" stroke-linejoin=\"round\""),
            format!("stroke-width=\"{ARROW_LINE}\" stroke-linejoin=\"round\"/>\n  <rect"),
        ];
        assert_eq!(EDGE_OPACITY, 0.22);
        for c in IconColour::ALL {
            for text in &expected {
                assert!(c.svg().contains(text), "{c:?} has no {text}");
            }
        }
    }

    #[test]
    fn the_installed_icon_is_the_default_one() {
        let installed =
            include_str!("../../../../data/icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg");
        assert_eq!(installed, IconColour::default().svg());
    }

    #[test]
    fn the_pixels_have_the_right_colour_in_each_part() {
        const SIDE: u32 = 512;
        for c in IconColour::ALL {
            let data = pixels(c, SIDE);
            assert_eq!(data.len(), (SIDE * SIDE * 4) as usize);
            let at = |x: u32, y: u32| {
                let i = ((y * SIDE + x) * 4) as usize;
                [data[i], data[i + 1], data[i + 2], data[i + 3]]
            };
            let rgb = |c: Color32| [c.r(), c.g(), c.b(), 255];
            let palette = c.palette();
            assert_eq!(at(0, 0)[3], 0, "the corner is clear");
            assert_eq!(at(66, 216), rgb(palette.screen), "left of the screen");
            assert_eq!(at(220, 417), rgb(palette.screen), "stand");
            assert_eq!(at(300, 217), rgb(palette.arrow), "arrow");
            // The gap around the arrow and the inside of the screen show the tile.
            for (x, y) in [(380, 165), (160, 216)] {
                let tile = mix(
                    palette.tile[0],
                    palette.tile[1],
                    (x + y + 1) as f32 / 1024.0,
                );
                assert_eq!(at(x, y), rgb(tile), "{c:?} at {x}, {y}");
            }
        }
    }

    #[test]
    fn the_drawn_outline_is_round_and_the_right_way_out() {
        let whole = Rect::from_min_size(Pos2::ZERO, Vec2::splat(SIZE));
        for p in rounded(&corners(whole, TILE_ROUNDING), TILE_ROUNDING) {
            assert!(rect_distance(p, whole, TILE_ROUNDING).abs() < 0.1, "{p:?}");
        }
        for p in rounded(&ARROW, 14.0) {
            assert!((arrow_distance(p) - 14.0).abs() < 0.1, "{p:?}");
        }
    }

    #[test]
    fn the_launcher_file_follows_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icons/apps/org.openplay.OpenPlay.svg");
        let set = |c| set_launcher_icon(&path, c).unwrap();
        assert_eq!(set(IconColour::Indigo), LauncherIcon::Unchanged);
        assert!(
            !path.parent().unwrap().exists(),
            "the default writes nothing"
        );

        assert_eq!(set(IconColour::Teal), LauncherIcon::Written);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            IconColour::Teal.svg()
        );
        assert_eq!(set(IconColour::Teal), LauncherIcon::Unchanged);
        assert_eq!(set(IconColour::Coral), LauncherIcon::Written);
        // Nothing beside it.
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        assert_eq!(set(IconColour::Indigo), LauncherIcon::Removed);
        assert!(!path.exists());
        assert!(path.parent().unwrap().exists());
    }

    #[test]
    fn a_launcher_file_of_somebody_else_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.openplay.OpenPlay.svg");
        // One byte more than ours is already not ours.
        for theirs in ["<svg/>".to_string(), format!("{} ", IconColour::Teal.svg())] {
            std::fs::write(&path, &theirs).unwrap();
            for c in [IconColour::Indigo, IconColour::Teal] {
                assert_eq!(set_launcher_icon(&path, c).unwrap(), LauncherIcon::NotOurs);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), theirs);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_linked_folder() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let icons = dir.path().join("share/icons");
        std::fs::create_dir_all(icons.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &icons).unwrap();
        let path = icons.join("hicolor/scalable/apps/org.openplay.OpenPlay.svg");
        assert_eq!(
            set_launcher_icon(&path, IconColour::Teal).unwrap(),
            LauncherIcon::LinkedFolder
        );
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn a_file_at_the_temporary_name_is_not_ours_to_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.openplay.OpenPlay.svg");
        let temp = dir
            .path()
            .join(format!(".org.openplay.OpenPlay.{}.new", std::process::id()));
        std::fs::write(&temp, "somebody's").unwrap();
        let result = set_launcher_icon(&path, IconColour::Teal);
        assert!(result.is_err(), "{result:?}");
        assert_eq!(std::fs::read_to_string(&temp).unwrap(), "somebody's");
        assert!(!path.exists());
    }

    #[test]
    fn a_file_an_older_version_wrote_is_still_ours() {
        assert!(is_ours(IconColour::Lime.svg().as_bytes()));
        assert!(!is_ours(b"<svg/>"));
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.svg");
        let path = dir.path().join("org.openplay.OpenPlay.svg");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        // First dangling, then pointing at one of our own.
        for exists in [false, true] {
            if exists {
                std::fs::write(&target, IconColour::Blue.svg()).unwrap();
            }
            assert_eq!(
                set_launcher_icon(&path, IconColour::Teal).unwrap(),
                LauncherIcon::NotOurs
            );
            assert_eq!(target.exists(), exists);
        }
    }

    /// The icon drawn by [`paint`] at `side` pixels, as the window would show it:
    /// egui's own tessellator, with its anti-aliasing, over `crate::BACKGROUND`.
    /// Each triangle is filled at the pixel centres with its vertex colours.
    fn painted(colour: IconColour, side: u32) -> Vec<[f32; 3]> {
        let ctx = egui::Context::default();
        let n = side as usize;
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::splat(side as f32));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("icon"));
            paint(&ctx.layer_painter(layer), screen, colour, 0.0, 1.0);
        });
        let bg = crate::BACKGROUND;
        let mut image = vec![[f32::from(bg.r()), f32::from(bg.g()), f32::from(bg.b())]; n * n];
        for clipped in ctx.tessellate(out.shapes, out.pixels_per_point) {
            let egui::epaint::Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };
            for t in mesh.indices.chunks(3) {
                let v = [0, 1, 2].map(|i| mesh.vertices[t[i] as usize]);
                let [a, b, c] = v.map(|v| v.pos);
                let area = (b - a).x * (c - a).y - (b - a).y * (c - a).x;
                if area.abs() < 1e-9 {
                    continue;
                }
                let lo = a.min(b).min(c);
                let hi = a.max(b).max(c);
                let range = |lo: f32, hi: f32| {
                    (lo.floor().max(0.0) as usize)..=(hi.ceil().max(0.0) as usize).min(n - 1)
                };
                for y in range(lo.y, hi.y) {
                    for x in range(lo.x, hi.x) {
                        let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                        let edge = |a: Pos2, b: Pos2| {
                            ((b - a).x * (p - a).y - (b - a).y * (p - a).x) / area
                        };
                        let w = [edge(b, c), edge(c, a), edge(a, b)];
                        if w.iter().any(|w| *w < 0.0) {
                            continue;
                        }
                        let channel = |k: usize| -> f32 {
                            (0..3)
                                .map(|i| w[i] * f32::from(v[i].color.to_array()[k]))
                                .sum()
                        };
                        // Premultiplied, as egui's colours are.
                        let alpha = channel(3) / 255.0;
                        let px = &mut image[y * n + x];
                        for (k, value) in px.iter_mut().enumerate() {
                            *value = channel(k) + *value * (1.0 - alpha);
                        }
                    }
                }
            }
        }
        image
    }

    /// [`pixels`], which matches the SVG, over the same background.
    fn reference(colour: IconColour, side: u32) -> Vec<[f32; 3]> {
        let bg = crate::BACKGROUND;
        pixels(colour, side)
            .chunks(4)
            .map(|p| {
                let a = f32::from(p[3]) / 255.0;
                let over = |c: u8, b: u8| f32::from(c) * a + f32::from(b) * (1.0 - a);
                [over(p[0], bg.r()), over(p[1], bg.g()), over(p[2], bg.b())]
            })
            .collect()
    }

    /// Mean difference per channel, and the share of pixels with a channel off
    /// by more than 60.
    fn difference(colour: IconColour, side: u32) -> (f32, f32) {
        let (got, want) = (painted(colour, side), reference(colour, side));
        let mut total = 0.0;
        let mut off = 0;
        for (g, w) in got.iter().zip(&want) {
            let d = (0..3).map(|k| (g[k] - w[k]).abs());
            total += d.clone().sum::<f32>() / 3.0;
            off += usize::from(d.fold(0.0, f32::max) > 60.0);
        }
        (total / got.len() as f32, off as f32 / got.len() as f32)
    }

    #[test]
    fn the_drawn_icon_looks_like_the_svg() {
        let mut bad = Vec::new();
        for colour in [IconColour::Indigo, IconColour::Coral, IconColour::Lime] {
            for side in [32, 56, 128, 256] {
                let (mean, off) = difference(colour, side);
                let line = format!(
                    "{colour:?} {side} px: mean {mean:.2}, off {:.2}%",
                    off * 100.0
                );
                println!("{line}");
                if mean >= 2.0 || off >= 0.005 {
                    bad.push(line);
                }
            }
        }
        assert!(bad.is_empty(), "unlike the SVG: {bad:#?}");
    }
}
