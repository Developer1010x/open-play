//! Quick Send without a cast, with no window: sends the files named on the
//! command line to one OpenPlay receiver, through the same code as the app's
//! "Send files..." button. For trying it between two machines.
//!
//! `cargo run -p openplay-sender --example quick_send_probe -- 192.168.1.20:7290 photo.jpg`
//!
//! `--compress` anywhere after the address offers the receiver compressed
//! files, as "Compress files while sending" does in the app.
//!
//! The receiver is given by address, so its certificate is not pinned and the
//! code it shows, typed here, is what proves who it is.

use std::io::BufRead as _;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{bail, Context as _};
use openplay_pipeline::Crop;
use openplay_sender::{start_openplay_cast, CastControl, CastSettings, OpenPlayTarget};

fn main() -> anyhow::Result<()> {
    openplay_common::init_logging_to_stderr("info");
    openplay_pipeline::init().context("GStreamer could not start")?;
    let mut args = std::env::args().skip(1);
    let to: SocketAddr = args
        .next()
        .context("Usage: quick_send_probe <address:port> [--compress] <file>...")?
        .parse()
        .context("The receiver must be an address and a port")?;
    let (switches, files): (Vec<String>, Vec<String>) = args.partition(|arg| arg == "--compress");
    let files: Vec<PathBuf> = files
        .into_iter()
        .map(|file| std::path::absolute(&file).with_context(|| format!("Not a path: {file}")))
        .collect::<Result<_, _>>()?;
    if files.is_empty() {
        bail!("Name at least one file");
    }

    let control = CastControl::new(None);
    control.set_compress_files(!switches.is_empty());
    control.queue_files(files);
    let codes = control.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            codes.submit_code(line.trim().to_string());
        }
    });

    let settings = CastSettings {
        bitrate_kbps: 0,
        framerate: 30,
        force_sw_encode: false,
        display_name: "Quick Send probe".to_string(),
        share_audio: false,
        crop: Crop::default(),
        max_height: None,
        second_screen: false,
        second_screen_size: None,
        sound_only: false,
        files_only: true,
    };
    let target = OpenPlayTarget {
        addrs: vec![to],
        fingerprint: None,
    };
    let rt = tokio::runtime::Runtime::new()?;
    let handle = rt.handle().clone();
    rt.block_on(start_openplay_cast(
        target,
        settings,
        handle,
        control,
        |status| println!("{status}"),
    ));
    Ok(())
}
