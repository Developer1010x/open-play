//! The sender's egui window, `SenderApp`.
//!
//! The parts of the window live in their own files: `list` (discovery and the
//! receiver list), `options` (quality and cast options), `casts` (starting and
//! stopping casts), `cast_view` (running casts and the footer), `add_dialog`
//! (adding a receiver by address) and `reach_dialog` (casting through a relay).
//! `actions` is what shortcuts and the tray do.

mod actions;
mod add_dialog;
mod cast_view;
mod casts;
mod clipboard;
#[cfg(windows)]
mod file_dialog;
#[cfg(target_os = "macos")]
mod file_dialog_macos;
mod files;
mod link;
mod list;
mod media;
mod options;
mod reach_dialog;

use std::collections::HashMap;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use egui::{RichText, ScrollArea};
use openplay_common::AppConfig;
use openplay_discovery::{AirPlayBrowser, DiscoveryEvent, MiracastBrowser, ReceiverBrowser};
use openplay_pipeline::Crop;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::awake::StayAwake;
use crate::control::CastControl;
use crate::dnd::DoNotDisturb;
use crate::receiver_list::{DiscoveredReceiver, Protocol};

use add_dialog::DEFAULT_PORT;
use options::{Quality, ScreenSize};

// ─── App state ────────────────────────────────────────────────────────────────

/// The sender's window and its state: the receivers found, the options and the running casts.
pub struct SenderApp {
    // Config
    config: AppConfig,
    /// Shortcuts, settings and opening animation; `None` inside the PC app.
    shell: Option<theme::Shell>,
    // Tokio runtime for async networking
    tokio_rt: tokio::runtime::Runtime,

    // Discovery
    event_rx: std_mpsc::Receiver<DiscoveryEvent>,
    receivers: HashMap<String, DiscoveredReceiver>,
    receiver_keys: Vec<String>, // ordered

    // Selection
    selected_key: Option<String>,

    // Casting state. One entry per receiver we are casting to.
    casts: Vec<Cast>,
    /// What happened last, shown above the Start button.
    status: String,
    /// Text from a receiver was put on the clipboard; shown above the status.
    clipboard_arrived: Option<theme::Notice>,
    /// Pick Up: which receiver's link is in view, and since when.
    link_card: link::LinkCard,
    /// Another device moves this computer's pointer now (`set_controlled`).
    controlled: bool,
    /// Set when we paused the Wi-Fi Direct Find scan, so that we resume only a
    /// scan which we paused. Linux only, same as `wifi_direct`, which controls
    /// wpa_supplicant over D-Bus.
    #[cfg(target_os = "linux")]
    p2p_discovery_paused: bool,

    /// Pauses notifications while casting, and restores them when dropped.
    dnd: DoNotDisturb,
    awake: StayAwake,

    // Cast options
    quality: Quality,
    share_audio: bool,
    /// Send only the sound, to an AirPlay receiver. Linux only.
    sound_only: bool,
    second_screen: bool,
    second_screen_size: ScreenSize,
    limit_enabled: bool,
    limit_minutes: u32,
    crop: Crop,

    // "Add receiver" dialog
    show_add: bool,
    add_protocol: Protocol,
    add_name: String,
    add_address: String,
    add_port: String,
    add_p2p: bool,
    add_error: Option<&'static str>,
    /// "Reach ID" dialog.
    reach: reach_dialog::ReachDialog,
    /// Where receivers added by address are remembered.
    remembered_path: std::path::PathBuf,

    // DLNA TVs ("Play a file")
    media: media::MediaState,

    /// What the file chooser of "Quick Send" gives back, for a receiver with
    /// no cast. The chooser runs on the runtime, the session starts here.
    quick_send_tx: std_mpsc::Sender<files::Chosen>,
    quick_send_rx: std_mpsc::Receiver<files::Chosen>,
}

/// One cast which is running or starting.
struct Cast {
    /// Key of the receiver in the list.
    key: String,
    name: String,
    protocol: Protocol,
    control: CastControl,
    status: String,
    status_rx: std_mpsc::Receiver<String>,
    /// Text typed so far in the approval code box.
    code_input: String,
    /// Quick Send without a cast: only files go, and nothing is shared.
    files_only: bool,
}

impl SenderApp {
    /// Builds the window: applies the theme, starts the async runtime and the discovery browsers.
    pub fn new(cc: &eframe::CreationContext<'_>, config: AppConfig) -> Self {
        theme::apply_theme(&cc.egui_ctx);

        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create tokio runtime");

        // All discovery events go into one sync channel
        let (event_tx, event_rx) = std_mpsc::sync_channel::<DiscoveryEvent>(128);

        // Start OpenPlay mDNS browser
        match ReceiverBrowser::start() {
            Ok((_browser, mut rx)) => {
                let tx = event_tx.clone();
                tokio_rt.spawn(async move {
                    while let Some(e) = rx.recv().await {
                        let _ = tx.send(e);
                    }
                });
                info!("OpenPlay browser started");
            }
            Err(e) => warn!("OpenPlay browser failed: {e}"),
        }

        // Start AirPlay mDNS browser
        if config.airplay_enabled {
            match AirPlayBrowser::start() {
                Ok((_browser, mut rx)) => {
                    let tx = event_tx.clone();
                    tokio_rt.spawn(async move {
                        while let Some(e) = rx.recv().await {
                            let _ = tx.send(e);
                        }
                    });
                    info!("AirPlay browser started");
                }
                Err(e) => warn!("AirPlay browser failed: {e}"),
            }
        }

        // Start Miracast mDNS browser
        if config.miracast_enabled {
            match MiracastBrowser::start() {
                Ok((_browser, mut rx)) => {
                    let tx = event_tx.clone();
                    tokio_rt.spawn(async move {
                        while let Some(e) = rx.recv().await {
                            let _ = tx.send(e);
                        }
                    });
                    info!("Miracast browser started (all service types)");
                }
                Err(e) => warn!("Miracast browser failed: {e}"),
            }
        }

        // Start Wi-Fi Direct discovery (Linux only)
        #[cfg(target_os = "linux")]
        if config.miracast_enabled {
            let tx = event_tx.clone();
            tokio_rt.spawn(async move {
                match openplay_miracast::wifi_direct::WifiDirectManager::start().await {
                    Ok((_mgr, mut events)) => {
                        info!("Wi-Fi Direct discovery started");
                        while let Some(ev) = events.recv().await {
                            use openplay_miracast::wifi_direct::WifiDirectEvent;
                            match ev {
                                WifiDirectEvent::PeerFound(peer) => {
                                    let _ = tx.send(DiscoveryEvent::MiracastReceiverFound(
                                        openplay_discovery::MiracastReceiverInfo {
                                            name: format!("miracast-p2p-{}", peer.device_address),
                                            display_name: peer.name.clone(),
                                            addresses: vec![],
                                            port: 7236,
                                            device_info: peer.device_address.clone(),
                                        },
                                    ));
                                }
                                WifiDirectEvent::PeerLost { device_address } => {
                                    let _ = tx.send(DiscoveryEvent::MiracastReceiverLost {
                                        name: format!("miracast-p2p-{device_address}"),
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(e) => warn!("Wi-Fi Direct not available: {e}"),
                }
            });
        }

        let media = media::MediaState::start(&tokio_rt);
        let (quick_send_tx, quick_send_rx) = std_mpsc::channel();

        let remembered_path = crate::remembered::default_path();
        let mut receivers = HashMap::new();
        let mut receiver_keys = Vec::new();
        for r in crate::remembered::load(&remembered_path) {
            receiver_keys.push(r.key());
            receivers.insert(r.key(), r);
        }
        Self {
            config,
            shell: None,
            tokio_rt,
            event_rx,
            receivers,
            receiver_keys,
            selected_key: None,
            status: "Searching for receivers...".to_string(),
            clipboard_arrived: None,
            link_card: Default::default(),
            controlled: false,
            casts: Vec::new(),
            #[cfg(target_os = "linux")]
            p2p_discovery_paused: false,
            dnd: DoNotDisturb::for_this_desktop(),
            awake: StayAwake::for_this_system(),
            quality: Quality::Configured,
            // Off by default, since sound can carry private things.
            share_audio: false,
            sound_only: false,
            second_screen: false,
            second_screen_size: ScreenSize::DEFAULT,
            limit_enabled: false,
            limit_minutes: 60,
            crop: Crop::default(),
            show_add: false,
            add_protocol: Protocol::OpenPlay,
            add_name: String::new(),
            add_address: String::new(),
            add_port: DEFAULT_PORT.to_string(),
            add_p2p: false,
            add_error: None,
            reach: Default::default(),
            remembered_path,
            media,
            quick_send_tx,
            quick_send_rx,
        }
    }
    /// Takes in what the discovery and cast threads have sent. The combined app
    /// calls this even when the sharing page is not on screen.
    pub fn poll(&mut self) {
        self.poll_discovery();
        self.poll_status();
        self.poll_quick_send();
        self.media.poll();
    }

    /// Says whether another device controls this computer now, as the
    /// receiver of the combined app knows. While it does, no link is opened
    /// or sent from this page: the click may be that device's.
    pub fn set_controlled(&mut self, controlled: bool) {
        self.controlled = controlled;
    }

    /// Tells if anything is being shared now. Sending files without a cast
    /// shares nothing.
    pub fn is_casting(&self) -> bool {
        self.casts.iter().any(|cast| !cast.files_only)
    }
}

// ─── Screens ───────────────────────────────────────────────────────────────────

impl SenderApp {
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            theme::icon::picture(ui, 28.0);
            ui.label(RichText::new("OpenPlay").size(24.0).strong());
            self.settings_button(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                theme::badge(ui, &self.config.display_name, theme::MUTED);
            });
        });
    }
}

// ─── egui App impl ─────────────────────────────────────────────────────────────

impl eframe::App for SenderApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.take_dropped_files(ctx);
        self.shell_actions(ctx);
        self.take_arrived_clipboard(ctx);
        self.send_pasted_clipboard(ctx);
        // A touch screen gets finger sized controls from its first touch on.
        theme::adapt_to_touch(ctx);

        // Discovery and status come from other threads, so we check again after
        // some time. Redrawing all the time would use up CPU and GPU which the
        // encoder needs.
        ctx.request_repaint_after(Duration::from_millis(if !self.casts.is_empty() {
            200
        } else {
            500
        }));

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            self.header(ui);
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(8.0);
            self.footer(ui);
            ui.add_space(8.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                self.link_card(ui);
                let waiting: Vec<usize> = (0..self.casts.len())
                    .filter(|&i| self.casts[i].control.wants_code())
                    .collect();
                for (nth, index) in waiting.into_iter().enumerate() {
                    self.code_entry(ui, index, nth == 0);
                }
                self.active_casts(ui);
                self.receiver_list(ui);
                ui.add_space(8.0);
                self.options(ui);
            });
        });

        if self.show_add {
            self.add_dialog(ctx);
        }
        self.reach_dialog(ctx);
        self.show_shell(ctx);
    }
}
