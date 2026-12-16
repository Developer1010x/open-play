//! "Receive from iPhone or Mac": the switch and status for the vendored UxPlay.
//!
//! Off at every start. The page is only drawn where a UxPlay binary exists. It
//! says plainly that this is UxPlay's own PIN and not OpenPlay's Allow. See
//! `crate::uxplay` and `docs/uxplay-wiring.md`.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use egui::RichText;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::firewall::{self, Firewall, Helper, Local};
use crate::uxplay::{self, Event, Phase, Seen, Supervisor};

/// Environment variable holding an explicit path to the UxPlay binary.
const BINARY_ENV: &str = "OPENPLAY_UXPLAY";

/// State of the switch and of the child it controls.
pub(super) struct ApplePanel {
    binary: Option<PathBuf>,
    running: Option<Supervisor>,
    seen: Seen,
    error: Option<String>,
    /// Kept when the switch is turned off, so a running job is not dropped
    /// and Undo stays reachable. Only drawn while the switch is on.
    help: Option<Helper>,
    /// The first look at the firewall, on a worker thread.
    looking: Option<Receiver<(Firewall, Local)>>,
}

/// The firewall buttons. Reads the explanation and state from
/// `firewall::Helper`; this part only draws.
fn firewall_ui(help: &mut Helper, ui: &mut egui::Ui) {
    if help.poll() {
        ui.ctx().request_repaint();
    }
    let small = |text: String, colour| RichText::new(text).small().color(colour);
    let ports = uxplay::PORT_RANGE;
    let Some(plan) = help.plan() else {
        let why = match help.local() {
            Local::Several => "This computer has more than one private network address.",
            _ => "OpenPlay could not tell which network this computer is on.",
        };
        ui.label(small(
            format!(
                "A firewall seems to be running. If a device stays on \"connecting\" or the \
                 picture freezes, it may be blocking it: allow TCP and UDP ports {ports} from \
                 your own network only. {why} Use your own range in the rule."
            ),
            theme::MUTED,
        ));
        return;
    };
    let Local::One(lan) = help.local() else {
        return;
    };
    let name = match help.firewall() {
        Firewall::Ufw => "ufw",
        _ => "firewalld",
    };
    ui.label(small(
        format!(
            "A firewall ({name}) seems to be running. If a device stays on \"connecting\" or \
             the picture freezes, it may be blocking it. The button below opens TCP and UDP \
             ports {ports} for the network {} ({}) only, nothing else. {} It asks for your \
             administrator password in the system's own window, and OpenPlay never sees it. \
             {} Undo removes the rule with the same words, and only after Open worked here. It \
             runs only when you press a button.",
            lan.net,
            lan.iface.as_str(),
            plan.scope,
            plan.lasts
        ),
        theme::MUTED,
    ));
    ui.label(
        RichText::new(plan.copy_text())
            .monospace()
            .small()
            .color(theme::MUTED),
    );
    let (can_open, can_undo) = (help.can_open(), help.can_undo());
    let button = |ui: &mut egui::Ui, enabled: bool, text: &str| {
        let size = theme::touch_size(ui, egui::vec2(0.0, 0.0));
        ui.add_enabled(enabled, egui::Button::new(text).min_size(size))
    };
    ui.horizontal_wrapped(|ui| {
        if button(ui, true, "Copy command").clicked() {
            ui.ctx().copy_text(plan.copy_text());
        }
        if button(ui, can_open, "Open the firewall for me").clicked() {
            let ctx = ui.ctx().clone();
            help.open(move || ctx.request_repaint());
        }
        if button(ui, can_undo, "Undo").clicked() {
            let ctx = ui.ctx().clone();
            help.undo(move || ctx.request_repaint());
        }
    });
    if help.busy() {
        ui.label(small(
            "Waiting for the password window...".into(),
            theme::MUTED,
        ));
    }
    if let Some(result) = help.result() {
        ui.label(small(result.to_string(), theme::TEXT));
    }
}

impl ApplePanel {
    pub(super) fn new() -> Self {
        let explicit = std::env::var_os(BINARY_ENV).map(PathBuf::from);
        Self {
            // Without `stdbuf` no event arrives in time: do not offer it.
            binary: uxplay::available()
                .then(|| uxplay::locate(explicit.as_deref()))
                .flatten(),
            running: None,
            seen: Seen::default(),
            error: None,
            help: None,
            looking: None,
        }
    }

    /// Reads what UxPlay reported since the last frame.
    fn poll(&mut self) {
        let Some(running) = &mut self.running else {
            return;
        };
        for event in running.poll() {
            let exited = event == Event::Exited;
            self.seen.apply(event);
            if exited {
                self.running = None;
                self.error = Some("The iPhone and Mac receiver stopped.".into());
                return;
            }
        }
    }

    fn turn_on(&mut self, ctx: &egui::Context, display_name: &str) {
        let Some(binary) = &self.binary else { return };
        self.error = None;
        // Reads only, and off the window thread. A rule already added in this
        // run is kept, so its Undo is not lost by switching off and on.
        if self.help.is_none() && self.looking.is_none() {
            let ctx = ctx.clone();
            self.looking = Some(firewall::look_in_background(move || ctx.request_repaint()));
        }
        let args = uxplay::build_args(display_name, true);
        match Supervisor::start(binary, &args, uxplay::STOP_GRACE) {
            Ok(sup) => {
                info!("Receiving from iPhone and Mac turned on");
                self.seen = Seen::default();
                self.running = Some(sup);
            }
            Err(e) => {
                warn!(%e, "Could not start UxPlay");
                self.error = Some(format!("Could not start the receiver: {e}"));
            }
        }
    }

    fn turn_off(&mut self) {
        if let Some(mut sup) = self.running.take() {
            sup.stop();
            info!("Receiving from iPhone and Mac turned off");
        }
        self.seen = Seen::default();
    }

    /// The switch and its status, for the waiting page. Draws nothing where
    /// there is no UxPlay binary.
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, display_name: &str) {
        if self.binary.is_none() {
            return;
        }
        self.poll();
        if let Some(rx) = &self.looking {
            if let Ok((firewall, local)) = rx.try_recv() {
                self.looking = None;
                self.help = (firewall != Firewall::None)
                    .then(|| Helper::new(firewall, local, Arc::new(firewall::Pkexec)));
            }
        }
        // A job started before the switch was turned off still finishes.
        if let Some(help) = &mut self.help {
            help.poll();
        }
        let mut on = self.running.is_some();
        ui.add_space(8.0);
        if ui
            .checkbox(&mut on, "Receive from iPhone or Mac (AirPlay)")
            .changed()
        {
            if on {
                self.turn_on(ui.ctx(), display_name);
            } else {
                self.turn_off();
            }
        }
        if on {
            // Events come from another thread, so look again soon.
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            ui.label(
                RichText::new(
                    "This is not the OpenPlay Allow prompt. Anyone on this network can \
                     reach it while it is on. A new device should type the PIN shown \
                     here, and devices are forgotten when you switch it off, but that \
                     has not been shown to be enforced with a real iPhone or Mac.",
                )
                .small()
                .color(theme::WARNING),
            );
            if let Some(help) = &mut self.help {
                firewall_ui(help, ui);
            }
            // What UxPlay printed last, not a live state: it does not always
            // say when a device leaves.
            match &self.seen.phase {
                Phase::Idle => {
                    ui.label(RichText::new("No Apple device seen yet.").color(theme::MUTED));
                }
                Phase::Requested(name) => {
                    ui.label(format!("Last seen: {name} asked to connect."));
                }
                Phase::Mirroring => {
                    ui.label(
                        RichText::new(
                            "Last seen: an Apple device started mirroring. It may have left since.",
                        )
                        .color(theme::MUTED),
                    );
                }
            }
            if let Some(pin) = &self.seen.pin {
                ui.label(
                    RichText::new(format!("Type this PIN on the device: {}", pin.digits()))
                        .size(24.0)
                        .strong(),
                );
            }
        }
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(theme::WARNING));
        }
    }
}
