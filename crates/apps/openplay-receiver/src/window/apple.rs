//! "Receive from iPhone or Mac": the switch and status for the vendored UxPlay.
//!
//! Off at every start. The page is only drawn where a UxPlay binary exists. It
//! says plainly that this is UxPlay's own PIN and not OpenPlay's Allow. See
//! `crate::uxplay` and `docs/uxplay-wiring.md`.

use std::path::PathBuf;
use std::time::Duration;

use egui::RichText;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::uxplay::{self, Event, Phase, Seen, Supervisor};

/// Environment variable holding an explicit path to the UxPlay binary.
const BINARY_ENV: &str = "OPENPLAY_UXPLAY";

/// State of the switch and of the child it controls.
pub(super) struct ApplePanel {
    binary: Option<PathBuf>,
    running: Option<Supervisor>,
    seen: Seen,
    error: Option<String>,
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

    fn turn_on(&mut self, display_name: &str) {
        let Some(binary) = &self.binary else { return };
        self.error = None;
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
        let mut on = self.running.is_some();
        ui.add_space(8.0);
        if ui
            .checkbox(&mut on, "Receive from iPhone or Mac (AirPlay)")
            .changed()
        {
            if on {
                self.turn_on(display_name);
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
            ui.label(
                RichText::new(format!(
                    "If a device stays on \"connecting\" or the picture freezes, a firewall \
                     may be blocking it. Allow TCP and UDP ports {} from your home network.",
                    uxplay::PORT_RANGE
                ))
                .small()
                .color(theme::MUTED),
            );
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
