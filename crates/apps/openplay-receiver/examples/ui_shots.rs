//! Saves pictures of the receiver's pages, drawn with made-up data.
//!
//! ```sh
//! cargo run -p openplay-receiver --features probe --example ui_shots -- 1280 720 /tmp/shots
//! ```
//!
//! With names after the folder only those pages are drawn (see
//! `window/scenes.rs` for the list). The window opens for a few seconds. It
//! opens no socket and shows no name or address of this computer. A picture has
//! one pixel for each point of the asked size, whatever the screen's own scale.

use std::path::PathBuf;

use eframe::icon_data::IconDataExt;
use openplay_receiver::scenes::{scene, Scene, NAMES};

/// Frames drawn before the picture: egui windows find their size and fade in.
const SETTLE: u32 = 30;

struct Shots {
    size: egui::Vec2,
    folder: PathBuf,
    /// Pages still to draw, the next one last.
    names: Vec<String>,
    now: Option<(String, Scene, u32)>,
    failed: bool,
}

impl Shots {
    fn next_scene(&mut self, ctx: &egui::Context) {
        self.now = self.names.pop().and_then(|name| {
            // Nothing of the last page stays: open sections, scrolling, sizes.
            ctx.memory_mut(|m| *m = egui::Memory::default());
            let scene = scene(ctx, &name)?;
            Some((name, scene, 0))
        });
        if self.now.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn save(&mut self, name: &str, image: &egui::ColorImage) {
        let icon = egui::IconData {
            rgba: image.as_raw().to_vec(),
            width: image.width() as u32,
            height: image.height() as u32,
        };
        let path = self.folder.join(format!(
            "{name}-{}x{}.png",
            self.size.x as u32, self.size.y as u32
        ));
        let saved = icon
            .to_png_bytes()
            .and_then(|png| std::fs::write(&path, png).map_err(|e| e.to_string()));
        match saved {
            Ok(()) => println!("{} ({}x{})", path.display(), icon.width, icon.height),
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                self.failed = true;
            }
        }
    }
}

impl eframe::App for Shots {
    /// A locked room screen asks for fullscreen while it is told that it is
    /// not; the picture keeps the asked size.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        for viewport in input.viewports.values_mut() {
            viewport.fullscreen = None;
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_pixels_per_point(1.0);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(self.size));
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(image), Some((name, ..))) = (shot, &self.now) {
            let name = name.clone();
            self.save(&name, &image);
            self.now = None;
        }
        if self.now.is_none() {
            self.next_scene(ctx);
        }
        if let Some((_, scene, frames)) = &mut self.now {
            scene.draw(ctx);
            *frames += 1;
            if *frames == SETTLE {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
        }
        ctx.request_repaint();
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut next = || {
        args.next()
            .ok_or("usage: ui_shots WIDTH HEIGHT FOLDER [PAGE...]")
    };
    let size = egui::vec2(next()?.parse()?, next()?.parse()?);
    let folder = PathBuf::from(next()?);
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = NAMES.iter().map(|n| n.to_string()).collect();
    }
    if let Some(unknown) = names.iter().find(|n| !NAMES.contains(&n.as_str())) {
        return Err(format!("no page {unknown:?}; there are {}", NAMES.join(", ")).into());
    }
    names.reverse();
    std::fs::create_dir_all(&folder)?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenPlay pictures")
            .with_inner_size([480.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "openplay-ui-shots",
        options,
        Box::new(move |_| {
            Ok(Box::new(Shots {
                size,
                folder,
                names,
                now: None,
                failed: false,
            }))
        }),
    )?;
    Ok(())
}
