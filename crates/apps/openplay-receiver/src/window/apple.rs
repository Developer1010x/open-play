//! "Receive from iPhone or Mac": the switch and status for the vendored UxPlay.
//!
//! Off at every start. The page is only drawn where a UxPlay binary exists. It
//! says plainly that this is a PIN checked by UxPlay and not OpenPlay's Allow. See
//! `crate::uxplay` and `docs/uxplay-wiring.md`.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::RichText;
use openplay_ui as theme;
use tracing::{info, warn};

use super::page::{question_window, sized};
use crate::firewall::{self, Firewall, Helper, Local};
use crate::uxplay::{self, Confirmation, Event, Phase, Pin, PinFile, Rotation, Seen, Supervisor};

/// Environment variable holding an explicit path to the UxPlay binary.
const BINARY_ENV: &str = "OPENPLAY_UXPLAY";

/// State of the switch and of the child it controls.
pub(super) struct ApplePanel {
    binary: Option<PathBuf>,
    /// The switch. Stays on while UxPlay is stopped for wrong codes.
    on: bool,
    running: Option<Supervisor>,
    /// The code of the running UxPlay. Shown only once UxPlay confirmed it.
    code: Option<Pin>,
    /// The same code, in a file only this user can read, while UxPlay runs.
    code_file: Option<PinFile>,
    /// When the running UxPlay was started, for [`uxplay::READY_TIMEOUT`].
    started: Option<Instant>,
    rotation: Rotation,
    /// The name UxPlay was started with, for a restart with a new code.
    name: String,
    seen: Seen,
    error: Option<String>,
    /// Kept when the switch is turned off, so a running job is not dropped
    /// and Undo stays reachable. Only drawn while the switch is on.
    help: Option<Helper>,
    /// The first look at the firewall, on a worker thread.
    looking: Option<Receiver<(Firewall, Local)>>,
}

/// Shown when UxPlay did not confirm OpenPlay's code.
const NOT_CONFIRMED: &str = "The iPhone and Mac receiver was stopped: UxPlay did not confirm \
     that it uses OpenPlay's code. Build it again with scripts/build-uxplay, which applies \
     OpenPlay's patches.";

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
        // Code files of an OpenPlay that was killed before removing its own.
        PinFile::sweep_stale(&private_dir());
        Self {
            binary: uxplay::locate(explicit.as_deref()),
            on: false,
            running: None,
            code: None,
            code_file: None,
            started: None,
            rotation: Rotation::default(),
            name: String::new(),
            seen: Seen::default(),
            error: None,
            help: None,
            looking: None,
        }
    }

    /// Reads what UxPlay reported, stops it after too many wrong codes or
    /// when it does not confirm our code, and starts it with a new code when
    /// one is due. Called on every frame, whatever page is shown: see
    /// `ReceiverWindow::poll_background`.
    pub(super) fn poll(&mut self) {
        if !self.on {
            return;
        }
        let now = Instant::now();
        let Some(running) = &mut self.running else {
            if self.rotation.take_unlocked(now) {
                info!("Starting the iPhone and Mac receiver again with a new code");
                self.start_uxplay();
            }
            return;
        };
        let events = running.poll();
        let exited = events.contains(&Event::Exited);
        if exited {
            // Reaps it and waits for the reader to reach the end of the
            // events, so the last ones (a `refused`, a wrong code) are counted.
            running.stop();
        }
        // Read after the events: the count is never behind them.
        let failures = running.failures();
        let confirmed = running.confirmed();
        if confirmed == Confirmation::Ours {
            // UxPlay read the file at start and said so: the code need not
            // stay on disk while it runs.
            self.code_file = None;
        }
        for event in &events {
            self.rotation.apply(event);
            self.seen.apply(event, now);
        }
        if self.rotation.count(failures, now) {
            // The reader thread has already killed it; this reaps it.
            warn!("Too many wrong codes for iPhone and Mac: waiting for a new code");
            self.stop_uxplay();
            return;
        }
        let late = self
            .started
            .is_some_and(|at| now.saturating_duration_since(at) >= uxplay::READY_TIMEOUT);
        if confirmed == Confirmation::Wrong || (confirmed == Confirmation::Waiting && late) {
            warn!("UxPlay did not confirm OpenPlay's code: stopping it");
            self.turn_off();
            self.error = Some(NOT_CONFIRMED.into());
            return;
        }
        if exited {
            self.turn_off();
            self.error = Some("The iPhone and Mac receiver stopped.".into());
            return;
        }
        if self.rotation.take_left() {
            info!("A device left: making a new code for iPhone and Mac");
            if !self.stop_uxplay() {
                self.start_uxplay();
            }
        }
    }

    /// Starts UxPlay with a new code. If it cannot, the switch goes off.
    fn start_uxplay(&mut self) {
        let Some(binary) = self.binary.clone() else {
            return;
        };
        let pin = Pin::random();
        let file = match PinFile::create(&private_dir(), &pin) {
            Ok(file) => file,
            Err(e) => {
                warn!(%e, "Could not write the code for UxPlay");
                self.turn_off();
                self.error = Some(format!("Could not start the receiver: {e}"));
                return;
            }
        };
        let args = uxplay::build_args(&self.name, true, file.path());
        let tries = self.rotation.tries_left();
        match Supervisor::start(&binary, &args, uxplay::STOP_GRACE, &pin, tries) {
            Ok(sup) => {
                self.rotation.new_run();
                self.seen = Seen::default();
                self.running = Some(sup);
                self.code = Some(pin);
                self.code_file = Some(file);
                self.started = Some(Instant::now());
            }
            Err(e) => {
                warn!(%e, "Could not start UxPlay");
                self.turn_off();
                self.error = Some(format!("Could not start the receiver: {e}"));
            }
        }
    }

    /// Stops UxPlay, and counts the wrong codes it reported up to its end.
    /// True if those make the code's last allowed one: then a wait has begun.
    fn stop_uxplay(&mut self) -> bool {
        let mut locked = false;
        if let Some(mut sup) = self.running.take() {
            sup.stop();
            locked = self.rotation.count(sup.failures(), Instant::now());
        }
        // After the process is gone: it reads the file only at start.
        self.code = None;
        self.code_file = None;
        self.started = None;
        self.seen = Seen::default();
        locked
    }

    fn turn_on(&mut self, ctx: &egui::Context, display_name: &str) {
        if self.binary.is_none() {
            return;
        }
        self.error = None;
        // Reads only, and off the window thread. A rule already added in this
        // run is kept, so its Undo is not lost by switching off and on.
        if self.help.is_none() && self.looking.is_none() {
            let ctx = ctx.clone();
            self.looking = Some(firewall::look_in_background(move || ctx.request_repaint()));
        }
        self.name = display_name.to_string();
        self.on = true;
        // Switching off and on again does not end a wait for wrong codes, nor
        // forget them: `poll` starts UxPlay when the wait is over.
        if self.rotation.locked_for(Instant::now()).is_none() {
            self.start_uxplay();
        }
        if self.running.is_some() {
            info!("Receiving from iPhone and Mac turned on");
        }
    }

    /// Stops UxPlay: nothing starts it again until the switch is on. Wrong
    /// codes and a wait for them are kept, so switching off and on is not a
    /// way round the limit.
    fn turn_off(&mut self) {
        if self.on {
            info!("Receiving from iPhone and Mac turned off");
        }
        self.on = false;
        self.stop_uxplay();
        // A device leaving before now is no reason to restart later.
        self.rotation.take_left();
    }

    /// Whether the switch is on (also while waiting for a new code).
    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    /// Our code, once UxPlay confirmed that it serves with exactly this code.
    /// `None` at every other time: nothing else is ever shown as the code.
    fn confirmed_code(&self) -> Option<&Pin> {
        let running = self.running.as_ref()?;
        (running.confirmed() == Confirmation::Ours)
            .then_some(self.code.as_ref())
            .flatten()
    }

    /// Whether the big code is on screen now (a device asked for it).
    pub(super) fn showing_code(&self) -> bool {
        self.on && self.confirmed_code().is_some() && self.seen.asking(Instant::now())
    }

    /// The PIN, in the middle of the screen over the waiting page, while a
    /// device asks for it. It used to be the last line of that page, under the
    /// firewall help, where a laptop screen cut it off.
    pub(super) fn pin_window(&self, ctx: &egui::Context, room: bool) {
        if !self.showing_code() {
            return;
        }
        let Some(pin) = self.confirmed_code() else {
            return;
        };
        question_window(ctx, "apple-pin", room, |ui| {
            ui.label(
                RichText::new("Type this code on the iPhone or Mac")
                    .size(sized(ui, 22.0))
                    .strong(),
            );
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(pin.digits())
                            .size(sized(ui, 72.0))
                            .strong()
                            .monospace()
                            .color(theme::ACCENT),
                    );
                });
            });
            ui.label(
                RichText::new(format!(
                    "If it is refused, check the digits and try again. After {} wrong \
                     codes the receiver stops for a while and then makes a new code.",
                    uxplay::TRIES_PER_CODE
                ))
                .color(theme::MUTED),
            );
        });
    }

    /// Whether it stopped or did not start. What happened is in [`Self::ui`].
    pub(super) fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    /// For the waiting page while "More" is closed: the code, or why there is
    /// none now. That it is on, and that Allow is not asked, stays in sight.
    pub(super) fn state_ui(&self, ui: &mut egui::Ui) {
        if !self.on {
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        self.code_line(ui);
        ui.label(
            RichText::new(
                "Allow is not asked for iPhone and Mac: anyone who sees this code can connect.",
            )
            .small()
            .color(theme::WARNING),
        );
    }

    /// The code UxPlay confirmed, or why none is shown.
    fn code_line(&self, ui: &mut egui::Ui) {
        if let Some(wait) = self.rotation.locked_for(Instant::now()) {
            ui.label(
                RichText::new(format!(
                    "Too many wrong codes. A new code in {} s.",
                    uxplay::whole_seconds(wait).max(1)
                ))
                .size(sized(ui, 20.0))
                .color(theme::WARNING),
            );
        } else if let Some(pin) = self.confirmed_code() {
            ui.label(
                RichText::new(format!("Code for an iPhone or Mac: {}", pin.digits()))
                    .size(sized(ui, 24.0))
                    .strong(),
            );
        } else if self.running.is_some() {
            ui.label(
                RichText::new("Starting. The code for iPhone and Mac shows in a moment.")
                    .color(theme::MUTED),
            );
        }
    }

    /// The switch and its status, for the waiting page. Draws nothing where
    /// there is no UxPlay binary.
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, display_name: &str) {
        if self.binary.is_none() {
            return;
        }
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
        let mut on = self.on;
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
                     reach it while it is on, and anyone who can see this screen can \
                     read the code. A device that typed the code can connect again \
                     without it until the receiver restarts with a new code: when a \
                     mirroring device stops, after wrong codes, or when you switch \
                     this off.",
                )
                .small()
                .color(theme::WARNING),
            );
            if let Some(help) = &mut self.help {
                firewall_ui(help, ui);
            }
            self.code_line(ui);
            // From UxPlay's events, not its output. No device name is shown:
            // none reaches OpenPlay by a path a device cannot write to.
            let text = match self.seen.phase {
                Phase::Idle => "No Apple device has used this code yet.",
                Phase::Paired => "Last seen: a device typed the code.",
                Phase::Mirroring => "Last seen: an Apple device started mirroring.",
            };
            ui.label(RichText::new(text).color(theme::MUTED));
        }
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(theme::WARNING));
        }
    }

    /// Runs a fake UxPlay in `dir` which confirms code 1234 and has a device
    /// ask for it, and waits until the big code is up.
    #[cfg(test)]
    pub(super) fn show_code_for_test(&mut self, dir: &std::path::Path) {
        let body =
            "echo 'ready pin 1234' >&0\necho pin-requested >&0\nwhile :; do sleep 0.05; done";
        let binary = dir.join("fake-uxplay");
        std::fs::write(&binary, format!("#!/bin/sh\n{body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pin = uxplay::parse_event("ready pin 1234").and_then(|e| match e {
            Event::Ready(pin) => Some(pin),
            _ => None,
        });
        let pin = pin.expect("a pin");
        let sup = Supervisor::start(&binary, &[], uxplay::STOP_GRACE, &pin, 3).unwrap();
        self.on = true;
        self.code = Some(pin);
        self.running = Some(sup);
        self.started = Some(Instant::now());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.showing_code() {
            assert!(
                Instant::now() < deadline,
                "the fake never asked for the code"
            );
            self.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Where the code file goes: the user's own runtime directory (Linux keeps it
/// private and in memory), else the system's temporary directory.
fn private_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::*;

    /// A panel which runs `body` as its UxPlay, and does not look at the
    /// firewall. `$CODE` in the body is the code in the file UxPlay was given,
    /// as a patched UxPlay would read it.
    fn panel(dir: &Path, body: &str) -> ApplePanel {
        let binary = dir.join("fake-uxplay");
        let script = format!(
            "#!/bin/sh\nCODE=$(sed -n 's/^pin //p' \"$2\")\necho x >> '{}'\n{body}\n",
            dir.join("launches").display()
        );
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut panel = ApplePanel::new();
        panel.binary = Some(binary);
        // Pretend a look is under way, so `turn_on` starts none.
        let (_tx, rx) = std::sync::mpsc::channel();
        panel.looking = Some(rx);
        panel
    }

    fn poll_until(panel: &mut ApplePanel, secs: u64, done: impl Fn(&ApplePanel) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done(panel) {
            assert!(Instant::now() < deadline, "timed out");
            panel.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn launches(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("launches"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }

    const READY: &str = "echo \"ready pin $CODE\" >&0";
    const LOOP: &str = "while :; do sleep 0.05; done";

    #[test]
    fn wrong_codes_stop_uxplay_then_a_new_code_comes_and_switching_off_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!("{READY}\nfor i in 1 2 3; do echo pair-failed >&0; done\n{LOOP}");
        let mut panel = panel(dir.path(), &body);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        assert!(panel.is_on());
        // Stopped, still on, and counting down.
        poll_until(&mut panel, 5, |p| p.running.is_none());
        assert!(panel.is_on(), "the switch went off: {:?}", panel.error);
        let wait = panel.rotation.locked_for(Instant::now()).expect("a wait");
        assert!(wait <= Duration::from_secs(2));
        assert!(!panel.showing_code());
        assert_eq!(launches(dir.path()), 1);
        // After the wait: started again, with a new code file.
        poll_until(&mut panel, 5, |_| launches(dir.path()) == 2);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        // Off: nothing starts it again, even after the next wait would end.
        poll_until(&mut panel, 5, |p| p.running.is_none());
        panel.turn_off();
        std::thread::sleep(Duration::from_millis(4_100));
        panel.poll();
        assert_eq!(launches(dir.path()), 2);
        assert!(panel.running.is_none());
    }

    #[test]
    fn switching_off_and_on_neither_ends_a_wait_nor_forgets_wrong_codes() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!("{READY}\nfor i in 1 2 3; do echo pair-failed >&0; done\n{LOOP}");
        let mut panel = panel(dir.path(), &body);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        poll_until(&mut panel, 5, |p| p.running.is_none());
        panel.turn_off();
        panel.turn_on(&ctx, "Room 4");
        assert!(panel.running.is_none(), "switching on ended the wait");
        assert!(panel.rotation.locked_for(Instant::now()).is_some());
        assert_eq!(launches(dir.path()), 1);
        // Two wrong codes, off and on: the next run is allowed only one.
        let mut rotation = Rotation::default();
        rotation.count(2, Instant::now());
        panel.turn_off();
        panel.rotation = rotation;
        panel.turn_on(&ctx, "Room 4");
        assert_eq!(panel.rotation.tries_left(), 1, "off and on forgot them");
        panel.turn_off();
    }

    #[test]
    fn the_code_file_is_removed_once_uxplay_confirms_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = panel(dir.path(), &format!("{READY}\n{LOOP}"));
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        let path = panel.code_file.as_ref().unwrap().path().to_path_buf();
        poll_until(&mut panel, 5, |p| p.confirmed_code().is_some());
        panel.poll();
        assert!(panel.code_file.is_none());
        assert!(!path.exists(), "the code stayed on disk");
        panel.turn_off();
    }

    /// Every line the review showed a device can make UxPlay print.
    const INJECTED: &[&str] = &[
        "raop_rtp_mirror starting mirroring",
        "*** ERROR lost connection with client (network problem?)",
        "raop_rtp_mirror->running is no longer true",
        "*** CLIENT MUST NOW ENTER PIN = \"1234\" AS AIRPLAY PASSWORD",
        "connection request from Kim (Mac) with deviceID = 11:22",
        "UxPlay: reading configuration from  /tmp/x",
        "Client Authentication Failure (client proof not validated)",
        "ready pin 1234",
        "mirror-end",
        "pair-ok",
        "mirror-start",
    ];

    #[test]
    fn lines_a_device_makes_uxplay_print_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut printed = String::new();
        for line in INJECTED {
            printed.push_str(&format!("printf '%s\\n' '{line}'\n"));
            printed.push_str(&format!("printf '%s\\n' '{line}' >&2\n"));
        }
        // Two real wrong codes, then a flood of fake lines on stdout and stderr.
        let body = format!(
            "{READY}\necho pair-failed >&0\necho pair-failed >&0\n{printed}\
             echo done >> '{}'\n{LOOP}",
            dir.path().join("printed").display()
        );
        let mut panel = panel(dir.path(), &body);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        poll_until(&mut panel, 5, |p| {
            p.confirmed_code().is_some() && dir.path().join("printed").exists()
        });
        std::thread::sleep(Duration::from_millis(200));
        panel.poll();
        let code = panel.code.clone().unwrap();
        assert_eq!(panel.running.as_ref().unwrap().failures(), 2);
        assert_eq!(launches(dir.path()), 1, "a fake leave restarted UxPlay");
        assert_eq!(panel.rotation.tries_left(), 1, "the count moved");
        assert!(panel.rotation.locked_for(Instant::now()).is_none());
        assert_eq!(panel.seen.phase, Phase::Idle, "a fake line moved the phase");
        assert!(!panel.showing_code(), "a fake PIN line raised the code");
        assert_eq!(panel.confirmed_code(), Some(&code), "only our own code");
        panel.turn_off();
    }

    #[test]
    fn a_leave_keeps_the_count_for_the_code() {
        let dir = tempfile::tempdir().unwrap();
        // First run: two wrong codes, then a real mirror ends. Second run: one more.
        let body = format!(
            "{READY}\nif [ \"$(wc -l < '{0}')\" -eq 1 ]; then\n\
             echo pair-failed >&0\necho pair-failed >&0\necho mirror-start >&0\n\
             sleep 0.2\necho mirror-end >&0\nelse\necho pair-failed >&0\nfi\n{LOOP}",
            dir.path().join("launches").display()
        );
        let mut panel = panel(dir.path(), &body);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        poll_until(&mut panel, 5, |_| launches(dir.path()) == 2);
        // The third wrong code, in the second run, locks it out.
        poll_until(&mut panel, 5, |p| {
            p.rotation.locked_for(Instant::now()).is_some()
        });
        assert!(panel.running.is_none());
        panel.turn_off();
    }

    #[test]
    fn a_run_that_does_not_confirm_our_code_is_killed_and_shows_nothing() {
        for (what, body) in [
            ("another code", format!("echo 'ready pin 0000' >&0\n{LOOP}")),
            (
                "refused",
                "echo 'refused no-fixed-pin' >&0\nexit 1".to_string(),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut panel = panel(dir.path(), &body);
            let ctx = egui::Context::default();
            panel.turn_on(&ctx, "Room 4");
            assert!(panel.confirmed_code().is_none(), "{what}");
            poll_until(&mut panel, 5, |p| !p.is_on());
            assert_eq!(panel.error.as_deref(), Some(NOT_CONFIRMED), "{what}");
            assert!(panel.running.is_none(), "{what}");
        }
    }

    #[test]
    fn an_unpatched_uxplay_is_stopped_after_the_ready_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = panel(dir.path(), LOOP);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        panel.poll();
        assert!(panel.is_on() && panel.confirmed_code().is_none());
        // As if the time limit had passed.
        panel.started = Instant::now().checked_sub(uxplay::READY_TIMEOUT);
        panel.poll();
        assert!(!panel.is_on());
        assert_eq!(panel.error.as_deref(), Some(NOT_CONFIRMED));
    }

    #[test]
    fn a_crash_turns_the_switch_off_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = panel(dir.path(), &format!("{READY}\nexit 1"));
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        poll_until(&mut panel, 5, |p| !p.is_on());
        assert!(panel.error.is_some());
        assert!(panel.running.is_none());
    }

    #[test]
    fn the_big_code_shows_only_when_a_device_asks_and_only_our_confirmed_code() {
        let dir = tempfile::tempdir().unwrap();
        let body = format!(
            "{READY}\nsleep 0.3\necho pin-requested >&0\nsleep 0.3\necho pair-ok >&0\n{LOOP}"
        );
        let mut panel = panel(dir.path(), &body);
        let ctx = egui::Context::default();
        panel.turn_on(&ctx, "Room 4");
        poll_until(&mut panel, 5, |p| p.confirmed_code().is_some());
        assert!(!panel.showing_code(), "nobody asked yet");
        poll_until(&mut panel, 5, ApplePanel::showing_code);
        poll_until(&mut panel, 5, |p| p.seen.phase == Phase::Paired);
        assert!(!panel.showing_code(), "still shown after pairing");
        panel.turn_off();
    }
}
