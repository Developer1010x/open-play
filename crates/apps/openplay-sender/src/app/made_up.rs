//! The sharing window with made-up screens and casts, for the layout tests and the
//! picture example of the PC app. It looks for nothing on the network and connects
//! to nothing, and nothing it shows is about a real device or person.

use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use openplay_common::AppConfig;
use openplay_discovery::{MiracastReceiverInfo, ReceiverInfo};

use super::{errors, media, runtime, Cast, SenderApp};
use crate::control::{CastControl, CastStats, ClipboardShare};
use crate::receiver_list::{DiscoveredReceiver, Protocol};

/// What the made-up window shows.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct MadeUp {
    /// Screens in the list.
    pub screens: usize,
    /// With names as long as they can be.
    pub long_names: bool,
    /// One screen is chosen.
    pub chosen: bool,
    /// Screens shared to.
    pub casts: usize,
    /// The first of them waits for its code.
    pub code: bool,
    /// "More options" is open.
    pub options: bool,
    /// The "Not listed?" dialog is open.
    pub not_listed: bool,
    /// The same dialog, at "On another network".
    pub other_network: bool,
    /// The last try did not work.
    pub problem: bool,
}

const NAMES: [&str; 6] = [
    "Living room",
    "Meeting room",
    "Kitchen tablet",
    "Classroom board",
    "Hall display",
    "Studio",
];

fn name(n: usize, long: bool) -> String {
    let name = NAMES[n % NAMES.len()];
    let number = n / NAMES.len() + 1;
    let name = if number == 1 {
        name.to_string()
    } else {
        format!("{name} {number}")
    };
    if long {
        // One without a space, which cannot be broken between words.
        let filler = if n.is_multiple_of(2) {
            "W"
        } else {
            " wide name"
        };
        crate::receiver_list::clean_name(&format!("{name}{}", filler.repeat(64)))
    } else {
        name
    }
}

fn screen(n: usize, long: bool) -> DiscoveredReceiver {
    let addresses = vec![[192, 0, 2, 10].into()];
    let display_name = name(n, long);
    if n % 4 == 3 {
        let info = MiracastReceiverInfo {
            name: format!("made-up-{n}"),
            display_name,
            addresses,
            port: 7236,
            device_info: String::new(),
        };
        return DiscoveredReceiver::Miracast(crate::receiver_list::MiracastReceiver {
            display_name: info.display_name,
            mode: crate::receiver_list::MiracastMode::Infrastructure {
                addr: info.addresses[0],
                port: info.port,
            },
            discovered_name: Some(info.name),
        });
    }
    DiscoveredReceiver::OpenPlay(ReceiverInfo {
        name: format!("made-up-{n}"),
        display_name,
        addresses,
        port: 7290,
        fingerprint: "00".into(),
        video_codecs: vec![],
        resolution: String::new(),
        max_fps: 60,
    })
}

fn cast(n: usize, made_up: &MadeUp) -> Cast {
    let control = CastControl::new((n == 0).then(|| Duration::from_secs(45 * 60)));
    let (status_tx, status_rx) = std_mpsc::channel();
    // Never dropped: a cast whose sender is gone counts as over.
    std::mem::forget(status_tx);
    let status = if n == 0 && made_up.code {
        control.request_code();
        "Type the code shown on the receiver"
    } else {
        control.mark_streaming();
        control.set_files_possible(true);
        control.set_clipboard(if n == 0 {
            ClipboardShare::On
        } else {
            ClipboardShare::Off
        });
        control.set_stats(Some(CastStats {
            encoder: "x264 (Software)",
            fps: 30.0,
            video_kbps: 5_800.0,
            audio_kbps: 128.0,
            round_trip_ms: Some(4),
        }));
        "Casting"
    };
    Cast {
        key: format!("made-up-{n}"),
        name: name(n, made_up.long_names),
        protocol: Protocol::OpenPlay,
        control,
        status: status.to_string(),
        status_rx,
        code_input: if n == 0 && made_up.code { "4071" } else { "" }.to_string(),
        files_only: false,
    }
}

impl SenderApp {
    /// The window showing `made_up`, with no search and no network.
    #[doc(hidden)]
    pub fn made_up(config: AppConfig, made_up: &MadeUp) -> Self {
        let (_, event_rx) = std_mpsc::channel();
        let (_, found_rx) = std_mpsc::channel();
        let media = media::MediaState::with(Vec::new(), found_rx);
        // A file that is not there. Nothing here writes it.
        let remembered = std::env::temp_dir().join("openplay-made-up/none.json");
        let mut app = Self::with_parts(config, runtime(), event_rx, media, remembered);
        for n in 0..made_up.screens {
            app.add_receiver(screen(n, made_up.long_names));
        }
        app.casts = (0..made_up.casts).map(|n| cast(n, made_up)).collect();
        if made_up.chosen {
            app.selected_key = app.receiver_keys.get(made_up.casts).cloned();
        }
        // Long enough ago for the hint.
        app.empty_since = Instant::now().checked_sub(Duration::from_secs(60));
        app.options_open = Some(made_up.options);
        app.show_add = made_up.not_listed;
        if made_up.other_network {
            app.reach.open(&app.config);
        }
        if made_up.problem {
            let raw = "Casting failed: Wrong code. Cast again to get a new one";
            app.tell(errors::problem(&name(0, made_up.long_names), raw));
        }
        app
    }
}
