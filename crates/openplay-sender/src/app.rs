use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use egui::{Color32, RichText, ScrollArea, Vec2};
use openplay_common::{AppConfig, MAX_SCREENS};
use openplay_discovery::{AirPlayBrowser, DiscoveryEvent, MiracastBrowser, ReceiverBrowser};
use openplay_pipeline::Crop;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::browser::{self, Prompt, WebShare};
use crate::casting::{
    start_airplay_cast, start_miracast_cast, start_openplay_cast, CastSettings, OpenPlayTarget,
};
use crate::control::{CastControl, CastStats};
use crate::receiver_list::{DiscoveredReceiver, MiracastMode, MiracastReceiver, Protocol};

// ─── App state ────────────────────────────────────────────────────────────────

pub struct SenderApp {
    // Config
    config: AppConfig,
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
    /// Set when we paused the Wi-Fi Direct Find scan, so that we resume only a
    /// scan which we paused. Linux only, same as `wifi_direct`, which controls
    /// wpa_supplicant over D-Bus.
    #[cfg(target_os = "linux")]
    p2p_discovery_paused: bool,

    // Cast options
    quality: Quality,
    share_audio: bool,
    limit_enabled: bool,
    limit_minutes: u32,
    crop: Crop,

    // Showing the screen in a web browser
    web: Option<WebShare>,
    web_error: Option<String>,
    /// For the key of each cast which a browser starts.
    browser_casts: u32,

    // "Add receiver" dialog
    show_add: bool,
    add_protocol: Protocol,
    add_name: String,
    add_address: String,
    add_port: String,
    add_p2p: bool,
    add_error: Option<&'static str>,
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
}

/// Why another cast cannot be started now, if it cannot.
///
/// AirPlay and Miracast listen on a fixed port of this computer, so only one of
/// each can run.
fn why_not(active: &[(&str, Protocol)], key: &str, protocol: Protocol) -> Option<&'static str> {
    if active.iter().any(|(k, _)| *k == key) {
        return Some("Already casting to this receiver");
    }
    if active.len() >= MAX_SCREENS as usize {
        return Some("That is the most receivers at one time");
    }
    if protocol != Protocol::OpenPlay && active.iter().any(|(_, p)| *p == protocol) {
        return Some("Only one AirPlay and one Miracast cast can run at a time");
    }
    None
}

/// Options for picture quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quality {
    /// As given in `config.toml`.
    Configured,
    /// For old or slow machines and slow Wi-Fi.
    Light,
    LowLatency,
    Balanced,
    Sharp,
}

impl Quality {
    const ALL: [Quality; 5] = [
        Quality::Configured,
        Quality::Light,
        Quality::LowLatency,
        Quality::Balanced,
        Quality::Sharp,
    ];

    fn label(self) -> &'static str {
        match self {
            Quality::Configured => "My config",
            Quality::Light => "Light",
            Quality::LowLatency => "Low latency",
            Quality::Balanced => "Balanced",
            Quality::Sharp => "Sharp",
        }
    }

    /// Returns bitrate (kbps) and frames per second.
    fn settings(self, config: &AppConfig) -> (u32, u32) {
        match self {
            Quality::Configured => (config.max_bitrate_kbps, config.framerate),
            Quality::Light => (2_000, 20),
            Quality::LowLatency => (5_000, 60),
            Quality::Balanced => (6_000, 30),
            Quality::Sharp => (15_000, 30),
        }
    }

    /// Scale down to this height, if any.
    fn max_height(self) -> Option<u32> {
        (self == Quality::Light).then_some(720)
    }
}

impl SenderApp {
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

        Self {
            config,
            tokio_rt,
            event_rx,
            receivers: HashMap::new(),
            receiver_keys: Vec::new(),
            selected_key: None,
            status: "Searching for receivers...".to_string(),
            casts: Vec::new(),
            #[cfg(target_os = "linux")]
            p2p_discovery_paused: false,
            quality: Quality::Configured,
            // Off by default, since sound can carry private things.
            share_audio: false,
            limit_enabled: false,
            limit_minutes: 60,
            crop: Crop::default(),
            web: None,
            web_error: None,
            browser_casts: 0,
            show_add: false,
            add_protocol: Protocol::OpenPlay,
            add_name: String::new(),
            add_address: String::new(),
            add_port: DEFAULT_PORT.to_string(),
            add_p2p: false,
            add_error: None,
        }
    }

    fn poll_discovery(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                DiscoveryEvent::ReceiverFound(info) => {
                    let r = DiscoveredReceiver::OpenPlay(info);
                    self.add_receiver(r);
                }
                DiscoveryEvent::ReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::AirPlayReceiverFound(info) => {
                    let r = DiscoveredReceiver::AirPlay(info);
                    self.add_receiver(r);
                }
                DiscoveryEvent::AirPlayReceiverLost { name } => self.remove_receiver(&name),
                DiscoveryEvent::MiracastReceiverFound(info) => {
                    let addr = info
                        .addresses
                        .first()
                        .copied()
                        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
                    // device_info is a MAC for Wi-Fi Direct, else it is an IP
                    let mode = if info.device_info.contains(':') && info.device_info.len() == 17 {
                        MiracastMode::WifiDirect {
                            device_address: info.device_info.clone(),
                        }
                    } else {
                        MiracastMode::Infrastructure {
                            addr,
                            port: info.port,
                        }
                    };
                    let r = DiscoveredReceiver::Miracast(MiracastReceiver {
                        display_name: info.display_name,
                        mode,
                    });
                    self.add_receiver(r);
                }
                DiscoveryEvent::MiracastReceiverLost { name } => self.remove_receiver(&name),
            }
        }
    }

    /// Takes in what the discovery and cast threads have sent. The combined app
    /// calls this even when the sharing page is not on screen.
    pub fn poll(&mut self) {
        self.poll_discovery();
        self.poll_status();
        self.poll_web();
    }

    /// Settings of the next cast, from what is chosen in the window.
    fn cast_settings(&self) -> CastSettings {
        let (bitrate, fps) = self.quality.settings(&self.config);
        CastSettings {
            bitrate_kbps: bitrate,
            framerate: fps,
            force_sw_encode: self.config.force_sw_encode,
            display_name: self.config.display_name.clone(),
            share_audio: self.share_audio,
            crop: self.crop,
            max_height: self.quality.max_height(),
        }
    }

    fn time_limit(&self) -> Option<Duration> {
        self.limit_enabled
            .then(|| Duration::from_secs(u64::from(self.limit_minutes) * 60))
    }

    fn web_options(&self) -> browser::Options {
        browser::Options {
            settings: self.cast_settings(),
            limit: self.time_limit(),
            room: (MAX_SCREENS as usize).saturating_sub(self.casts.len()),
        }
    }

    /// Passes the current choices to the browser page, and takes in the casts
    /// which browsers have started.
    fn poll_web(&mut self) {
        let Some(web) = &self.web else { return };
        web.set_options(self.web_options());
        for new in web.take_new_casts() {
            // Window and the page can disagree for a moment about the room left.
            if self.casts.len() >= MAX_SCREENS as usize {
                new.control.stop();
                continue;
            }
            self.browser_casts += 1;
            self.casts.push(Cast {
                key: format!("browser-{}", self.browser_casts),
                name: new.name,
                protocol: Protocol::OpenPlay,
                control: new.control,
                status: "Starting capture...".to_string(),
                status_rx: new.status,
                code_input: String::new(),
            });
        }
    }

    /// Tells if anything is being shared now.
    pub fn is_casting(&self) -> bool {
        !self.casts.is_empty()
    }

    fn poll_status(&mut self) {
        let mut finished = Vec::new();
        for (index, cast) in self.casts.iter_mut().enumerate() {
            while let Ok(msg) = cast.status_rx.try_recv() {
                let lower = msg.to_lowercase();
                let done = ["ended", "failed", "stopped", "error"]
                    .iter()
                    .any(|word| lower.contains(word));
                cast.status = msg;
                if done {
                    if cast.control.is_expired() {
                        cast.status = "Casting ended: time limit reached".to_string();
                    }
                    finished.push(index);
                    break;
                }
            }
        }
        for index in finished.into_iter().rev() {
            let cast = self.casts.remove(index);
            self.status = format!("{}: {}", cast.name, cast.status);
        }
        #[cfg(target_os = "linux")]
        if self.casts.is_empty() {
            self.resume_p2p_discovery();
        }
    }

    /// Records a discovered receiver and replaces the older information.
    ///
    /// Replacing is important. mDNS resolves addresses bit by bit, so the first
    /// event often has only link-local addresses and the routable ones come in later
    /// events with the same name. Earlier we kept the first event and dropped all
    /// updates. The sender was left with only `fe80::` addresses, which cannot be
    /// dialled: no zone index is advertised and we cannot work it out, so every
    /// connect failed with `EINVAL`.
    ///
    /// Every event carries the full address set which `ServiceInfo::get_addresses`
    /// knows at that time, not only the changes. So the latest event is the most
    /// complete one. The key is the service fullname and does not change, so the row
    /// stays in the same place and remains selected.
    fn add_receiver(&mut self, r: DiscoveredReceiver) {
        let key = r.key();
        if self.receivers.insert(key.clone(), r).is_none() {
            self.receiver_keys.push(key);
        }
    }

    fn remove_receiver(&mut self, key: &str) {
        if self.receivers.remove(key).is_some() {
            self.receiver_keys.retain(|k| k != key);
            if self.selected_key.as_deref() == Some(key) {
                self.selected_key = None;
            }
        }
    }

    /// Pauses the Wi-Fi Direct Find scan during a cast which does not need it.
    ///
    /// Find takes the radio away from its channel. On the LAN this shows as latency
    /// spikes, and during connect as `No route to host`. All protocols other than
    /// Wi-Fi Direct P2P use the same interface, so all of them need the scan off.
    #[cfg(target_os = "linux")]
    fn pause_p2p_discovery(&mut self) {
        if self.p2p_discovery_paused {
            return;
        }
        self.p2p_discovery_paused = true;
        self.tokio_rt.spawn(async {
            if let Err(e) = openplay_miracast::wifi_direct::pause_discovery().await {
                warn!("Could not pause Wi-Fi Direct discovery: {e}");
            }
        });
    }

    /// Restarts the Find scan paused by [`Self::pause_p2p_discovery`], so that
    /// peers show up again after the cast.
    #[cfg(target_os = "linux")]
    fn resume_p2p_discovery(&mut self) {
        if !self.p2p_discovery_paused {
            return;
        }
        self.p2p_discovery_paused = false;
        self.tokio_rt.spawn(async {
            if let Err(e) = openplay_miracast::wifi_direct::resume_discovery().await {
                warn!("Could not resume Wi-Fi Direct discovery: {e}");
            }
        });
    }

    fn start_cast(&mut self, receiver: DiscoveredReceiver) {
        // P2P cast needs Find running for GO negotiation, all other casts get
        // disturbed by it. So decide before building any pipeline.
        #[cfg(target_os = "linux")]
        if !receiver.is_wifi_direct() {
            self.pause_p2p_discovery();
        }

        let key = receiver.key();
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        if let Some(reason) = why_not(&active, &key, receiver.protocol()) {
            self.status = reason.to_string();
            return;
        }

        let settings = self.cast_settings();
        let (bitrate, fps) = (settings.bitrate_kbps, settings.framerate);
        let force_sw = settings.force_sw_encode;
        // All casts must run on the app's own runtime, never one per cast. ashpd
        // caches its D-Bus connection for the whole process, and the task which reads
        // it dies with the runtime which created it. The next portal request would
        // then wait forever.
        let handle = self.tokio_rt.handle().clone();
        let control = CastControl::new(self.time_limit());
        // Unbounded, so a cast thread never waits for the window to be drawn.
        let (tx, status_rx) = std_mpsc::channel::<String>();
        self.casts.push(Cast {
            key,
            name: receiver.display_name().to_string(),
            protocol: receiver.protocol(),
            control: control.clone(),
            status: "Starting capture...".to_string(),
            status_rx,
            code_input: String::new(),
        });
        self.status.clear();

        let status_cb = move |msg: &str| {
            let _ = tx.send(msg.to_string());
        };

        match receiver.protocol() {
            Protocol::AirPlay => {
                let Some(addr) = receiver.addr() else {
                    self.fail_cast("Receiver has no reachable address");
                    return;
                };
                let rt_handle = handle.clone();
                std::thread::spawn(move || {
                    rt_handle.block_on(start_airplay_cast(
                        addr, settings, handle, control, status_cb,
                    ));
                });
            }
            Protocol::Miracast => {
                if receiver.is_wifi_direct() {
                    #[cfg(target_os = "linux")]
                    if let Some(mac) = receiver.wifi_direct_address() {
                        let mac = mac.to_string();
                        let rt_handle = handle.clone();
                        std::thread::spawn(move || {
                            rt_handle.block_on(crate::casting::start_miracast_p2p_cast(
                                &mac, bitrate, fps, force_sw, handle, control, status_cb,
                            ));
                        });
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        self.fail_cast("Wi-Fi Direct P2P is only available on Linux");
                    }
                } else if let Some(addr) = receiver.addr() {
                    let rt_handle = handle.clone();
                    std::thread::spawn(move || {
                        rt_handle.block_on(start_miracast_cast(
                            addr, bitrate, fps, force_sw, handle, control, status_cb,
                        ));
                    });
                } else {
                    self.fail_cast("Receiver has no reachable address");
                }
            }
            Protocol::OpenPlay => {
                let addrs = receiver.addrs();
                if addrs.is_empty() {
                    self.fail_cast("Receiver has no reachable address");
                    return;
                }
                // A discovered receiver must publish its fingerprint. Only one added by
                // hand can connect without pinning.
                let fingerprint = match &receiver {
                    DiscoveredReceiver::ManualOpenPlay { .. } => None,
                    _ => match receiver.fingerprint().filter(|f| !f.is_empty()) {
                        Some(fingerprint) => Some(fingerprint.to_string()),
                        None => {
                            self.fail_cast(
                                "Receiver did not publish a certificate fingerprint, cannot connect safely",
                            );
                            return;
                        }
                    },
                };
                let target = OpenPlayTarget { addrs, fingerprint };
                let rt_handle = handle.clone();
                std::thread::spawn(move || {
                    rt_handle.block_on(start_openplay_cast(
                        target, settings, handle, control, status_cb,
                    ));
                });
            }
        }
    }

    /// Drops the cast just added, which never got a thread.
    ///
    /// Without this the window would show a cast which sends no status, with a
    /// Stop button which does nothing.
    fn fail_cast(&mut self, reason: &str) {
        if let Some(cast) = self.casts.pop() {
            self.status = format!("{}: {reason}", cast.name);
        }
        #[cfg(target_os = "linux")]
        if self.casts.is_empty() {
            self.resume_p2p_discovery();
        }
    }

    fn stop_cast(&mut self, index: usize) {
        if let Some(cast) = self.casts.get_mut(index) {
            cast.control.stop();
            cast.status = "Stopping...".to_string();
        }
    }
}

// ─── Screens ───────────────────────────────────────────────────────────────────

impl SenderApp {
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("OpenPlay").size(24.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                theme::badge(ui, &self.config.display_name, theme::MUTED);
            });
        });
    }

    fn receiver_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Receivers").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+ Add by address").clicked() {
                    self.show_add = true;
                    self.add_error = None;
                }
            });
        });

        if self.receiver_keys.is_empty() {
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label("Looking for receivers on this network...");
                    ui.label(
                        RichText::new("OpenPlay, AirPlay and Miracast")
                            .small()
                            .color(theme::MUTED),
                    );
                });
            });
            return;
        }

        let mut clicked = None;
        for key in &self.receiver_keys {
            let Some(receiver) = self.receivers.get(key) else {
                continue;
            };
            let selected = self.selected_key.as_deref() == Some(key);
            if receiver_row(ui, receiver, selected) {
                clicked = Some(key.clone());
            }
        }
        if clicked.is_some() {
            self.selected_key = clicked;
        }
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        let openplay = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key))
            .is_none_or(|r| r.protocol() == Protocol::OpenPlay);

        ui.label(RichText::new("Options").strong());
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for quality in Quality::ALL {
                    ui.selectable_value(&mut self.quality, quality, quality.label());
                }
            });
            let (bitrate, fps) = self.quality.settings(&self.config);
            ui.label(
                RichText::new(format!(
                    "{:.1} Mbps at {fps} frames per second",
                    bitrate as f32 / 1000.0
                ))
                .small()
                .color(theme::MUTED),
            );
            ui.separator();

            ui.add_enabled(
                openplay,
                egui::Checkbox::new(&mut self.share_audio, "Share computer sound"),
            )
            .on_disabled_hover_text("Only OpenPlay receivers can play sound");

            ui.horizontal(|ui| {
                ui.checkbox(&mut self.limit_enabled, "Stop after");
                ui.add_enabled(
                    self.limit_enabled,
                    egui::DragValue::new(&mut self.limit_minutes)
                        .range(1..=24 * 60)
                        .suffix(" min"),
                );
                if !self.limit_enabled {
                    ui.label(
                        RichText::new("runs till you stop it")
                            .small()
                            .color(theme::MUTED),
                    );
                }
            });
            ui.separator();

            if ui
                .button("Choose another screen or window")
                .on_hover_text("The desktop will ask again when the next cast starts")
                .clicked()
            {
                self.status = match openplay_capture::forget_screen_choice() {
                    Ok(_) => "You will be asked what to share at the next cast".to_string(),
                    Err(e) => format!("Could not forget the screen choice: {e}"),
                };
            }

            ui.add_enabled_ui(openplay, |ui| {
                ui.collapsing("Share only a part of it", |ui| {
                    ui.label(
                        RichText::new("Pixels to cut from each edge")
                            .small()
                            .color(theme::MUTED),
                    );
                    egui::Grid::new("crop").num_columns(4).show(ui, |ui| {
                        for (label, value) in [
                            ("Left", &mut self.crop.left),
                            ("Right", &mut self.crop.right),
                            ("Top", &mut self.crop.top),
                            ("Bottom", &mut self.crop.bottom),
                        ] {
                            ui.label(label);
                            ui.add(egui::DragValue::new(value).range(0..=8000).speed(4));
                            if label == "Right" {
                                ui.end_row();
                            }
                        }
                    });
                });
            });
        });
    }

    /// Input box for the code shown on the receiver of cast `index`.
    fn code_entry(&mut self, ui: &mut egui::Ui, index: usize, focus: bool) {
        let cast = &mut self.casts[index];
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(format!("Type the code shown on {}", cast.name)).strong());
                let field = ui.add(
                    egui::TextEdit::singleline(&mut cast.code_input)
                        .id_salt(&cast.key)
                        .font(egui::FontId::monospace(30.0))
                        .char_limit(CODE_DIGITS)
                        .desired_width(150.0)
                        .horizontal_align(egui::Align::Center),
                );
                cast.code_input.retain(|c| c.is_ascii_digit());
                let complete = cast.code_input.len() == CODE_DIGITS;
                // Enter takes the focus away, so check for that and not for focus.
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let clicked = theme::primary_button(
                    ui,
                    "Connect",
                    theme::ACCENT,
                    Vec2::new(150.0, 36.0),
                    complete,
                )
                .clicked();
                if complete && (clicked || entered) {
                    cast.control
                        .submit_code(std::mem::take(&mut cast.code_input));
                } else if focus && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
            });
        });
    }

    /// Showing the screen in a browser, for a board which cannot install an app.
    fn web_card(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Screen with only a web browser").strong());
        theme::card(ui, |ui| {
            let Some(web) = &self.web else {
                ui.label("For a smart board or TV which cannot install an app.");
                if ui.button("Start browser sharing").clicked() {
                    let options = self.web_options();
                    let name = self.config.display_name.clone();
                    match WebShare::start(self.tokio_rt.handle(), name, options) {
                        Ok(web) => {
                            self.web = Some(web);
                            self.web_error = None;
                        }
                        Err(e) => self.web_error = Some(format!("Could not start: {e:#}")),
                    }
                }
                if let Some(error) = &self.web_error {
                    ui.label(RichText::new(error).color(theme::DANGER));
                }
                return;
            };

            ui.label("On the board, open the web browser and type this address:");
            ui.label(RichText::new(web.url()).monospace().size(20.0).strong());
            ui.label(
                RichText::new(
                    "The browser will say the connection is not private, because this \
                     computer made its own certificate. Choose Advanced, then Continue.",
                )
                .small()
                .color(theme::MUTED),
            );

            match web.prompt() {
                Prompt::None => {}
                Prompt::Asking { id, peer } => {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("The browser at {peer} wants to see your screen."))
                            .strong(),
                    );
                    ui.horizontal(|ui| {
                        let size = Vec2::new(120.0, 40.0);
                        if theme::primary_button(ui, "Allow", theme::SUCCESS, size, true).clicked()
                        {
                            web.decide(id, true);
                        }
                        if theme::primary_button(ui, "Deny", theme::DANGER, size, true).clicked() {
                            web.decide(id, false);
                        }
                    });
                }
                Prompt::Code { peer, code, .. } => {
                    ui.separator();
                    ui.label(format!("Type this number in the browser at {peer}:"));
                    let (first, second) = code.split_at(code.len() / 2);
                    ui.label(
                        RichText::new(format!("{first} {second}"))
                            .monospace()
                            .size(44.0)
                            .strong(),
                    );
                }
            }

            if ui.button("Stop browser sharing").clicked() {
                self.web = None;
            }
        });
    }

    /// The running casts, each with its own Stop button.
    fn active_casts(&mut self, ui: &mut egui::Ui) {
        let mut stop = None;
        for (index, cast) in self.casts.iter().enumerate() {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(&cast.name).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Stop").clicked() {
                            stop = Some(index);
                        }
                        if let Some(left) = cast.control.time_left() {
                            let left = format!("{} left", clock(left));
                            theme::badge(ui, &left, theme::WARNING);
                        }
                    });
                });
                ui.label(RichText::new(&cast.status).small().color(theme::MUTED));
                if let Some(stats) = cast.control.stats() {
                    stats_row(ui, &stats);
                }
            });
        }
        if let Some(index) = stop {
            self.stop_cast(index);
        }
    }

    /// Bottom bar with the main button.
    fn footer(&mut self, ui: &mut egui::Ui) {
        let full_width = Vec2::new(ui.available_width(), 44.0);
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).small().color(theme::MUTED));
        }
        let selected = self
            .selected_key
            .as_ref()
            .and_then(|key| self.receivers.get(key))
            .cloned();
        let active: Vec<(&str, Protocol)> = self
            .casts
            .iter()
            .map(|c| (c.key.as_str(), c.protocol))
            .collect();
        let blocked = selected
            .as_ref()
            .and_then(|r| why_not(&active, &r.key(), r.protocol()));
        let text = match (&selected, blocked) {
            (None, _) => "Select a receiver",
            (Some(_), Some(reason)) => reason,
            (Some(_), None) if active.is_empty() => "Start casting",
            (Some(_), None) => "Cast to this one also",
        };
        let ready = selected.is_some() && blocked.is_none();
        if theme::primary_button(ui, text, theme::SUCCESS, full_width, ready).clicked() {
            if let Some(receiver) = selected {
                self.start_cast(receiver);
            }
        }
        let stop_all = match self.casts.len() {
            0 => return,
            1 => "Stop casting",
            _ => "Stop all",
        };
        if theme::primary_button(ui, stop_all, theme::DANGER, full_width, true).clicked() {
            for index in 0..self.casts.len() {
                self.stop_cast(index);
            }
        }
    }

    fn add_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Window::new("Add a receiver")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (protocol, port) in [
                        (Protocol::OpenPlay, DEFAULT_PORT),
                        (Protocol::AirPlay, DEFAULT_AIRPLAY_PORT),
                        (Protocol::Miracast, DEFAULT_MIRACAST_PORT),
                    ] {
                        if ui
                            .selectable_value(&mut self.add_protocol, protocol, protocol.label())
                            .clicked()
                        {
                            self.add_port = port.to_string();
                        }
                    }
                });

                let p2p = self.add_protocol == Protocol::Miracast && self.add_p2p;
                if self.add_protocol == Protocol::Miracast {
                    ui.checkbox(&mut self.add_p2p, "Wi-Fi Direct (MAC address)");
                }
                egui::Grid::new("add").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut self.add_name).hint_text("optional"));
                    ui.end_row();
                    ui.label(if p2p { "MAC address" } else { "IP address" });
                    ui.text_edit_singleline(&mut self.add_address);
                    ui.end_row();
                    // Wi-Fi Direct has no port, as the sink has no address till the P2P
                    // group is formed.
                    if !p2p {
                        ui.label("Port");
                        ui.text_edit_singleline(&mut self.add_port);
                        ui.end_row();
                    }
                });

                if let Some(error) = self.add_error {
                    ui.label(RichText::new(error).color(theme::DANGER));
                }
                if theme::primary_button(ui, "Add", theme::ACCENT, Vec2::new(100.0, 32.0), true)
                    .clicked()
                {
                    self.add_manual();
                }
            });
        self.show_add &= open;
    }

    /// Adds what is typed in the dialog. If something is wrong, the dialog stays
    /// open so the user can correct it.
    fn add_manual(&mut self) {
        let address = self.add_address.trim();
        let name = if self.add_name.trim().is_empty() {
            address.to_string()
        } else {
            self.add_name.trim().to_string()
        };

        let receiver = if self.add_protocol == Protocol::Miracast && self.add_p2p {
            if address.len() < 11 || !address.contains(':') {
                self.add_error = Some("Invalid MAC address");
                return;
            }
            DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: name,
                mode: MiracastMode::WifiDirect {
                    device_address: address.to_string(),
                },
            })
        } else {
            let Ok(ip) = IpAddr::from_str(address) else {
                self.add_error = Some("Invalid IP address");
                return;
            };
            let Some(port) = parse_port(&self.add_port) else {
                self.add_error = Some(INVALID_PORT_MSG);
                return;
            };
            match self.add_protocol {
                Protocol::OpenPlay => DiscoveredReceiver::ManualOpenPlay {
                    display_name: name,
                    addr: SocketAddr::new(ip, port),
                },
                Protocol::AirPlay => {
                    DiscoveredReceiver::AirPlay(openplay_discovery::AirPlayReceiverInfo {
                        name: format!("manual-airplay-{ip}"),
                        display_name: name,
                        addresses: vec![ip],
                        port,
                        device_id: String::new(),
                        features: String::new(),
                        model: "Manual".to_string(),
                    })
                }
                Protocol::Miracast => DiscoveredReceiver::Miracast(MiracastReceiver {
                    display_name: name,
                    mode: MiracastMode::Infrastructure { addr: ip, port },
                }),
            }
        };

        info!(key = %receiver.key(), "Added a receiver by hand");
        self.add_receiver(receiver);
        self.show_add = false;
        self.add_name.clear();
        self.add_address.clear();
        self.add_error = None;
    }
}

// ─── egui App impl ─────────────────────────────────────────────────────────────

impl eframe::App for SenderApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();

        // Discovery and status come from other threads, so we check again after
        // some time. Redrawing all the time would use up CPU and GPU which the
        // encoder needs.
        ctx.request_repaint_after(Duration::from_millis(if self.is_casting() {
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
                let waiting: Vec<usize> = (0..self.casts.len())
                    .filter(|&i| self.casts[i].control.wants_code())
                    .collect();
                for (nth, index) in waiting.into_iter().enumerate() {
                    self.code_entry(ui, index, nth == 0);
                }
                self.active_casts(ui);
                self.receiver_list(ui);
                ui.add_space(8.0);
                self.web_card(ui);
                ui.add_space(8.0);
                self.options(ui);
            });
        });

        if self.show_add {
            self.add_dialog(ctx);
        }
    }
}

/// One row in the receiver list. Returns `true` if clicked.
fn receiver_row(ui: &mut egui::Ui, receiver: &DiscoveredReceiver, selected: bool) -> bool {
    let (label, colour) = protocol_badge(receiver.protocol());
    let (fill, border) = if selected {
        (theme::ACCENT.gamma_multiply(0.22), theme::ACCENT)
    } else {
        (theme::SURFACE, theme::BORDER)
    };

    let row = egui::Frame::none()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(receiver.display_name()).strong());
                    ui.label(
                        RichText::new(receiver_subtitle(receiver))
                            .small()
                            .color(theme::MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::badge(ui, label, colour);
                });
            });
        });

    row.response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn stats_row(ui: &mut egui::Ui, stats: &CastStats) {
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            theme::stat(ui, &format!("{:.0}", stats.fps), "frames / s");
            theme::stat(
                ui,
                &format!("{:.1}", stats.video_kbps / 1000.0),
                "video Mbps",
            );
            if stats.audio_kbps > 0.0 {
                theme::stat(ui, &format!("{:.0}", stats.audio_kbps), "audio kbps");
            }
            let round_trip = stats
                .round_trip_ms
                .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"));
            theme::stat(ui, &round_trip, "round trip");
        });
        ui.label(RichText::new(stats.encoder).small().color(theme::MUTED));
    });
}

/// `1:05:09` or `4:30`.
fn clock(left: Duration) -> String {
    let seconds = left.as_secs();
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ─── Helpers ──────────────────────────────────────────────────────────────────

/// Default signaling port of an OpenPlay receiver.
const DEFAULT_PORT: u16 = openplay_common::DEFAULT_PORT;

/// Number of digits in the approval code.
const CODE_DIGITS: usize = openplay_crypto::pairing::CODE_DIGITS;

/// Default port of an AirPlay receiver.
const DEFAULT_AIRPLAY_PORT: u16 = 7000;

/// Default RTSP port for Wi-Fi Display. In Miracast OpenPlay is the RTSP
/// *server*, but a manually added sink may listen on another port.
const DEFAULT_MIRACAST_PORT: u16 = 7236;

/// Error shown when the typed port cannot be parsed.
const INVALID_PORT_MSG: &str = "Invalid port — expected 1-65535";

/// Parses the port typed by the user and rejects unusable values.
///
/// Earlier we used `parse().unwrap_or(7000)`, which hid typing mistakes. `70000`
/// does not fit in a `u16` and `abc` is not a number, and both became 7000. The
/// dialog showed success and then the cast failed on a port which the user never
/// chose. Port 0 is also rejected. It parses fine but asks the OS for a random
/// port, which makes no sense for a destination.
fn parse_port(raw: &str) -> Option<u16> {
    match raw.trim().parse::<u16>() {
        Ok(0) | Err(_) => None,
        Ok(port) => Some(port),
    }
}

fn protocol_badge(protocol: Protocol) -> (&'static str, Color32) {
    let color = match protocol {
        Protocol::OpenPlay => Color32::from_rgb(80, 160, 255),
        Protocol::AirPlay => Color32::from_rgb(80, 200, 120),
        Protocol::Miracast => Color32::from_rgb(255, 180, 60),
    };
    (protocol.label(), color)
}

fn receiver_subtitle(receiver: &DiscoveredReceiver) -> String {
    match receiver {
        DiscoveredReceiver::ManualOpenPlay { addr, .. } => format!("{addr} (added by hand)"),
        DiscoveredReceiver::OpenPlay(r) => {
            let addr = r
                .addresses
                .first()
                .map(|a| a.to_string())
                .unwrap_or_default();
            format!("{addr}:{}", r.port)
        }
        DiscoveredReceiver::AirPlay(r) => {
            let addr = r
                .addresses
                .first()
                .map(|a| a.to_string())
                .unwrap_or_default();
            if r.model.is_empty() || r.model == "Manual" {
                addr
            } else {
                format!("{} — {addr}:{}", r.model, r.port)
            }
        }
        DiscoveredReceiver::Miracast(r) => match &r.mode {
            MiracastMode::Infrastructure { addr, port } => format!("{addr}:{port}"),
            MiracastMode::WifiDirect { device_address } => format!("P2P {device_address}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_openplay_receivers_but_one_of_each_other_kind() {
        let one = [("a", Protocol::OpenPlay), ("b", Protocol::AirPlay)];
        assert_eq!(why_not(&one, "c", Protocol::OpenPlay), None);
        assert_eq!(why_not(&one, "c", Protocol::Miracast), None);
        assert!(why_not(&one, "c", Protocol::AirPlay).is_some());
        assert!(why_not(&one, "a", Protocol::OpenPlay).is_some());

        let full: Vec<(&str, Protocol)> = ["1", "2", "3", "4", "5"]
            .map(|k| (k, Protocol::OpenPlay))
            .to_vec();
        assert!(why_not(&full, "6", Protocol::OpenPlay).is_some());
    }

    #[test]
    fn parses_ordinary_ports() {
        assert_eq!(parse_port("7000"), Some(7000));
        assert_eq!(parse_port("7236"), Some(7236));
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
    }

    #[test]
    fn tolerates_surrounding_whitespace() {
        assert_eq!(parse_port("  7000 "), Some(7000));
        assert_eq!(parse_port("\t7236\n"), Some(7236));
    }

    /// This helper was added for this bug: `parse().unwrap_or(7000)` made all of
    /// these 7000 and reported success.
    #[test]
    fn rejects_what_unwrap_or_used_to_swallow() {
        assert_eq!(parse_port("70000"), None, "overflows u16");
        assert_eq!(parse_port("abc"), None, "not a number");
        assert_eq!(parse_port(""), None, "empty");
        assert_eq!(parse_port("   "), None, "whitespace only");
        assert_eq!(parse_port("-1"), None, "negative");
        assert_eq!(parse_port("70.00"), None, "not an integer");
    }

    #[test]
    fn rejects_port_zero() {
        // It parses as u16, but port 0 asks the OS for a random port. That has no
        // meaning for a destination.
        assert_eq!(parse_port("0"), None);
    }

    /// The typed port must reach the socket. Earlier it was stored correctly in
    /// `MiracastMode::Infrastructure` but lost at the call site, which passed
    /// `addr.ip()` to a function that added a hardcoded 7236.
    #[test]
    fn a_custom_miracast_port_survives_into_the_socket_address() {
        let r = DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: "linux box".to_string(),
            mode: MiracastMode::Infrastructure {
                addr: "192.168.0.105".parse().unwrap(),
                port: 7290,
            },
        });

        let addr = r.addr().expect("infrastructure mode always has an address");
        assert_eq!(addr.port(), 7290, "the entered port must not be replaced");
        assert_eq!(addr.to_string(), "192.168.0.105:7290");
    }

    #[test]
    fn time_left_reads_like_a_clock() {
        assert_eq!(clock(Duration::from_secs(270)), "4:30");
        assert_eq!(clock(Duration::from_secs(3909)), "1:05:09");
    }

    #[test]
    fn defaults_are_the_documented_protocol_ports() {
        assert_eq!(DEFAULT_AIRPLAY_PORT, 7000);
        assert_eq!(DEFAULT_MIRACAST_PORT, 7236);
        assert_eq!(parse_port(&DEFAULT_AIRPLAY_PORT.to_string()), Some(7000));
        assert_eq!(parse_port(&DEFAULT_MIRACAST_PORT.to_string()), Some(7236));
    }
}
