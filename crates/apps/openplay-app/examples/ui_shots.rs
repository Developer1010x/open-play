//! Pictures of every page, with made-up data: `ui_shots 480x760 <folder> [compact]`.
//! The window closes by itself when the last picture is saved.

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

// The program itself has no library, so its files are taken in here.
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod app;
#[path = "../src/made_up.rs"]
mod made_up;

use app::{errors, local_send, App, Page};
use made_up::{window, Scene};
use openplay_ui as theme;

/// Frames drawn before the picture, so that sizes and pages have settled.
const SETTLE: u32 = 8;

struct Shots {
    app: App,
    /// The number of the page in [`Scene::ALL`].
    nth: usize,
    frames: u32,
    folder: PathBuf,
    settings: PathBuf,
}

impl Shots {
    fn next(&mut self, ctx: &egui::Context) {
        self.nth += 1;
        self.frames = 0;
        match Scene::ALL.get(self.nth) {
            Some(scene) => {
                // Nothing of the page before stays open or focused.
                ctx.memory_mut(|m| {
                    let options = std::mem::take(&mut m.options);
                    *m = egui::Memory::default();
                    m.options = options;
                });
                self.app = window(ctx, *scene, &self.settings);
            }
            None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }
}

impl eframe::App for Shots {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let picture = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(image), Some(scene)) = (picture, Scene::ALL.get(self.nth)) {
            let path = self
                .folder
                .join(format!("{:02}-{scene:?}.png", self.nth + 1));
            match write_png(&path, &image) {
                Ok(()) => println!("{} {:?}", path.display(), image.size),
                Err(e) => eprintln!("{}: {e}", path.display()),
            }
            self.next(ctx);
        }
        self.app.show(ctx, &mut |_, _| {});
        self.frames += 1;
        if self.frames == SETTLE {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        ctx.request_repaint();
    }
}

fn main() -> anyhow::Result<()> {
    let usage = "usage: ui_shots WIDTHxHEIGHT FOLDER [compact]";
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [size, folder, rest @ ..] = args.as_slice() else {
        anyhow::bail!(usage);
    };
    let size = size
        .split_once('x')
        .and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?]))
        .ok_or_else(|| anyhow::anyhow!(usage))?;
    let compact = rest.first().is_some_and(|word| word == "compact");
    let folder = PathBuf::from(folder);
    std::fs::create_dir_all(&folder)?;
    let settings = std::env::temp_dir().join(format!("openplay-shots-{}", std::process::id()));
    std::fs::create_dir_all(&settings)?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay pictures")
            .with_inner_size(size),
        ..Default::default()
    };
    let own = settings.clone();
    let result = eframe::run_native(
        "OpenPlay pictures",
        options,
        Box::new(move |cc| {
            theme::apply_theme(&cc.egui_ctx);
            // As the PC app does it.
            if !compact {
                theme::apply_touch_sizes(&cc.egui_ctx);
            }
            let app = window(&cc.egui_ctx, Scene::ALL[0], &own);
            Ok(Box::new(Shots {
                app,
                nth: 0,
                frames: 0,
                folder,
                settings: own,
            }))
        }),
    );
    std::fs::remove_dir_all(&settings)?;
    result.map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}

/// Writes `image` as a PNG file. The picture data is stored and not packed, which
/// needs no library: a PNG may hold it so.
fn write_png(path: &Path, image: &egui::ColorImage) -> std::io::Result<()> {
    let [width, height] = image.size;
    let mut rows = Vec::with_capacity(height * (width * 3 + 1));
    for row in image.pixels.chunks(width) {
        rows.push(0); // no filter
        for pixel in row {
            rows.extend([pixel.r(), pixel.g(), pixel.b()]);
        }
    }
    let mut packed = vec![0x78, 0x01];
    let mut blocks = rows.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let length = block.len() as u16;
        packed.push(u8::from(blocks.peek().is_none()));
        packed.extend(length.to_le_bytes());
        packed.extend((!length).to_le_bytes());
        packed.extend(block);
    }
    packed.extend(adler32(&rows).to_be_bytes());

    let mut header = Vec::new();
    header.extend((width as u32).to_be_bytes());
    header.extend((height as u32).to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8 bits each of red, green and blue

    let mut file = BufWriter::new(std::fs::File::create(path)?);
    file.write_all(b"\x89PNG\r\n\x1a\n")?;
    for (name, data) in [(b"IHDR", header), (b"IDAT", packed), (b"IEND", Vec::new())] {
        file.write_all(&(data.len() as u32).to_be_bytes())?;
        file.write_all(name)?;
        file.write_all(&data)?;
        file.write_all(&crc32(&[name, &data]).to_be_bytes())?;
    }
    file.flush()
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = u32::MAX;
    for byte in parts.iter().copied().flatten() {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
