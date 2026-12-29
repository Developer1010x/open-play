//! Keeps this computer awake while it casts. With nobody at the keyboard the
//! desktop would lock after a few minutes, and a locked GNOME stops every
//! screen capture, which ended the cast.
//!
//! Only the idle timer is held back. Locking by hand still works, and the
//! desktop's own settings are not changed: the request is dropped with the last
//! cast, or by the desktop itself when this program goes away.
//!
//! Linux asks `org.freedesktop.ScreenSaver`. macOS runs its own `caffeinate`
//! for as long as a cast runs. Windows uses `SetThreadExecutionState` (never
//! run on a Windows computer).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use tracing::{info, warn};

/// One system's way of staying awake. The calls may block (D-Bus), so they are
/// made on a thread of their own, never the window's.
trait KeepAwake: Send {
    fn hold(&mut self) -> Result<(), String>;
    fn release(&mut self) -> Result<(), String>;
}

/// Holds off the idle lock from the first cast to the last.
pub struct StayAwake {
    /// To the thread that talks to the system, in order. `None` when this
    /// system is unsupported.
    to_worker: Option<Sender<bool>>,
    worker: Option<JoinHandle<()>>,
    /// The last hold the worker tried failed.
    failed: Arc<AtomicBool>,
    /// Holding was asked for the current run of casts, so a failure is not
    /// retried, and warned about, on every frame.
    tried: bool,
}

impl StayAwake {
    /// Uses this system's way of staying awake, if it has one.
    pub fn for_this_system() -> Self {
        Self::with(this_system())
    }

    fn with(system: Option<Box<dyn KeepAwake>>) -> Self {
        let failed = Arc::new(AtomicBool::new(false));
        let (to_worker, worker) = match system.map(|system| {
            let (tx, rx) = channel();
            let failed = failed.clone();
            std::thread::Builder::new()
                .name("stay-awake".into())
                .spawn(move || run(system, rx, &failed))
                .map(|worker| (tx, worker))
        }) {
            Some(Ok((tx, worker))) => (Some(tx), Some(worker)),
            Some(Err(e)) => {
                warn!("Could not keep the screen awake: {e}");
                (None, None)
            }
            None => (None, None),
        };
        Self {
            to_worker,
            worker,
            failed,
            tried: false,
        }
    }

    /// Called with whether a cast runs now. Only a change does anything, and
    /// it returns at once: the system is told on the worker thread.
    pub fn set_casting(&mut self, casting: bool) {
        if casting == self.tried {
            return;
        }
        self.tried = casting;
        if let Some(tx) = &self.to_worker {
            if casting {
                self.failed.store(false, Ordering::Relaxed);
            }
            // Fails only if the worker panicked; nothing is held then.
            let _ = tx.send(casting);
        }
    }

    /// A cast runs and the screen may still lock by itself.
    pub(crate) fn may_lock(&self) -> bool {
        self.tried && (self.to_worker.is_none() || self.failed.load(Ordering::Relaxed))
    }
}

impl Drop for StayAwake {
    /// Releases before returning, so nothing is held after the app closes.
    fn drop(&mut self) {
        self.set_casting(false);
        self.to_worker = None; // ends the worker's loop
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                warn!("The keep-awake thread panicked");
            }
        }
    }
}

/// Applies each change in the order it was asked, until `StayAwake` drops.
fn run(mut system: Box<dyn KeepAwake>, changes: Receiver<bool>, failed: &AtomicBool) {
    let mut held = false;
    for casting in changes {
        if casting {
            match system.hold() {
                Ok(()) => {
                    held = true;
                    failed.store(false, Ordering::Relaxed);
                    info!("Keeping the screen awake while casting");
                }
                Err(e) => {
                    failed.store(true, Ordering::Relaxed);
                    warn!("Could not keep the screen awake: {e}");
                }
            }
        } else if held {
            held = false;
            match system.release() {
                Ok(()) => info!("The screen may sleep again"),
                Err(e) => warn!("Could not tell the desktop the cast is over: {e}"),
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn this_system() -> Option<Box<dyn KeepAwake>> {
    info!("Keeping the screen awake while casting is not supported on this system");
    None
}

#[cfg(target_os = "linux")]
fn this_system() -> Option<Box<dyn KeepAwake>> {
    Some(Box::new(linux::ScreenSaver::default()))
}

#[cfg(target_os = "macos")]
fn this_system() -> Option<Box<dyn KeepAwake>> {
    Some(Box::new(macos::Caffeinate::default()))
}

#[cfg(target_os = "windows")]
fn this_system() -> Option<Box<dyn KeepAwake>> {
    Some(Box::new(windows::ExecutionState))
}

#[cfg(target_os = "macos")]
mod macos {
    use super::KeepAwake;
    use std::process::{Child, Command, Stdio};

    /// macOS's own `caffeinate`, run for as long as a cast runs. `-d` keeps
    /// the display on and `-i` the computer from idle sleep; `-w` with our
    /// process id makes it leave when this program goes away for any reason,
    /// so nothing is held after a crash. The full path is used, never `PATH`.
    #[derive(Default)]
    pub(super) struct Caffeinate {
        held: Option<Child>,
    }

    impl KeepAwake for Caffeinate {
        fn hold(&mut self) -> Result<(), String> {
            if self.held.is_some() {
                return Ok(());
            }
            let child = Command::new("/usr/bin/caffeinate")
                .args(["-d", "-i", "-w", &std::process::id().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("caffeinate: {e}"))?;
            self.held = Some(child);
            Ok(())
        }

        fn release(&mut self) -> Result<(), String> {
            let Some(mut child) = self.held.take() else {
                return Ok(());
            };
            // Already gone is fine: the wait below still collects it.
            let killed = child.kill();
            child.wait().map_err(|e| format!("caffeinate: {e}"))?;
            killed.map_err(|e| format!("caffeinate: {e}"))
        }
    }

    impl Drop for Caffeinate {
        fn drop(&mut self) {
            let _ = self.release();
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::KeepAwake;
    use ::windows::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        EXECUTION_STATE,
    };

    /// `SetThreadExecutionState`. The request belongs to the calling thread
    /// and ends with it, so both calls are made on the one keep-awake thread,
    /// and Windows drops the request by itself if this program goes away.
    /// Never run on a Windows computer.
    pub(super) struct ExecutionState;

    fn set(flags: u32) -> Result<(), String> {
        // SAFETY: the call takes a plain flag value and touches no memory of ours.
        let before = unsafe { SetThreadExecutionState(EXECUTION_STATE(flags)) };
        if before.0 == 0 {
            return Err("SetThreadExecutionState failed".into());
        }
        Ok(())
    }

    impl KeepAwake for ExecutionState {
        fn hold(&mut self) -> Result<(), String> {
            set(ES_CONTINUOUS.0 | ES_DISPLAY_REQUIRED.0 | ES_SYSTEM_REQUIRED.0)
        }

        fn release(&mut self) -> Result<(), String> {
            set(ES_CONTINUOUS.0)
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::KeepAwake;

    /// `org.freedesktop.ScreenSaver`, which GNOME and KDE Plasma both answer.
    /// The desktop drops the request when our connection closes, so the
    /// connection is held for as long as the cookie.
    #[derive(Default)]
    pub(super) struct ScreenSaver {
        held: Option<(zbus::blocking::Connection, u32)>,
    }

    fn proxy(conn: &zbus::blocking::Connection) -> zbus::Result<zbus::blocking::Proxy<'static>> {
        zbus::blocking::Proxy::new(
            conn,
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
        )
    }

    impl KeepAwake for ScreenSaver {
        fn hold(&mut self) -> Result<(), String> {
            let inhibit = || -> zbus::Result<_> {
                let conn = zbus::blocking::Connection::session()?;
                let cookie: u32 =
                    proxy(&conn)?.call("Inhibit", &("OpenPlay", "Casting the screen"))?;
                Ok((conn, cookie))
            };
            self.held = Some(inhibit().map_err(|e| e.to_string())?);
            Ok(())
        }

        fn release(&mut self) -> Result<(), String> {
            let Some((conn, cookie)) = self.held.take() else {
                return Ok(());
            };
            // If this fails, dropping `conn` below still ends the request.
            proxy(&conn)
                .and_then(|p| p.call_method("UnInhibit", &(cookie,)))
                .map(drop)
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real macOS way: while held there is a `caffeinate` that watches
    /// this process, and after release there is none.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_holds_with_a_caffeinate_that_watches_this_process() {
        let ours = || {
            let out = std::process::Command::new("/bin/ps")
                .args(["-axo", "ppid=,command="])
                .output()
                .unwrap();
            let me = std::process::id().to_string();
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|line| {
                    let mut words = line.split_whitespace();
                    words.next() == Some(me.as_str())
                        && line.contains("/usr/bin/caffeinate -d -i -w")
                        && line.trim_end().ends_with(&me)
                })
                .count()
        };
        let mut system = macos::Caffeinate::default();
        assert_eq!(ours(), 0);
        system.hold().unwrap();
        system.hold().unwrap();
        assert_eq!(ours(), 1, "one helper, also when asked twice");
        system.release().unwrap();
        assert_eq!(ours(), 0);
        system.release().unwrap();
    }

    /// The real Windows call is accepted, to hold and to release.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_takes_the_hold_and_the_release() {
        let mut system = windows::ExecutionState;
        system.hold().unwrap();
        system.release().unwrap();
    }
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Calls {
        log: Mutex<Vec<&'static str>>,
        broken: AtomicBool,
        /// When set, `hold` waits for a message here, like a slow desktop.
        gate: Mutex<Option<Receiver<()>>>,
    }

    impl Calls {
        fn log(&self) -> Vec<&'static str> {
            self.log.lock().unwrap().clone()
        }
    }

    struct Fake(Arc<Calls>);

    impl KeepAwake for Fake {
        fn hold(&mut self) -> Result<(), String> {
            if let Some(gate) = self.0.gate.lock().unwrap().as_ref() {
                let _ = gate.recv_timeout(Duration::from_secs(10));
            }
            self.0.log.lock().unwrap().push("hold");
            if self.0.broken.load(Ordering::Relaxed) {
                return Err("no desktop".into());
            }
            Ok(())
        }
        fn release(&mut self) -> Result<(), String> {
            self.0.log.lock().unwrap().push("release");
            Ok(())
        }
    }

    fn fake() -> (StayAwake, Arc<Calls>) {
        let calls = Arc::new(Calls::default());
        (StayAwake::with(Some(Box::new(Fake(calls.clone())))), calls)
    }

    fn wait_for(what: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn held_once_from_the_first_cast_to_the_last() {
        let (mut awake, calls) = fake();
        awake.set_casting(true);
        awake.set_casting(true); // a second cast, or the next frame
        assert!(!awake.may_lock());
        awake.set_casting(false);
        awake.set_casting(false);
        awake.set_casting(true);
        wait_for(|| calls.log().len() == 3);
        assert_eq!(calls.log(), ["hold", "release", "hold"]);
        drop(awake);
        assert_eq!(calls.log(), ["hold", "release", "hold", "release"]);
    }

    #[test]
    fn closing_the_app_during_a_cast_releases() {
        let (mut awake, calls) = fake();
        awake.set_casting(true);
        drop(awake);
        assert_eq!(calls.log(), ["hold", "release"]);

        let (awake, calls) = fake();
        drop(awake);
        assert!(calls.log().is_empty());
    }

    #[test]
    fn a_slow_desktop_does_not_hold_up_the_window() {
        let (open, gate) = channel();
        let (mut awake, calls) = fake();
        *calls.gate.lock().unwrap() = Some(gate);
        let start = Instant::now();
        awake.set_casting(true);
        awake.set_casting(false);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(calls.log().is_empty(), "hold must still be waiting");
        open.send(()).unwrap();
        drop(awake);
        assert_eq!(calls.log(), ["hold", "release"]);
    }

    #[test]
    fn a_failure_is_tried_once_per_cast_and_never_released() {
        let (mut awake, calls) = fake();
        calls.broken.store(true, Ordering::Relaxed);
        awake.set_casting(true);
        awake.set_casting(true);
        wait_for(|| awake.may_lock());
        awake.set_casting(false);
        assert!(!awake.may_lock());
        drop(awake);
        assert_eq!(calls.log(), ["hold"]);
    }

    #[test]
    fn an_unsupported_system_says_the_screen_may_lock() {
        let mut awake = StayAwake::with(None);
        awake.set_casting(true);
        assert!(awake.may_lock());
    }

    /// Inside Flatpak the sandbox drops calls to `org.freedesktop.ScreenSaver`
    /// unless the manifest lets the app talk to it.
    #[test]
    fn the_flatpak_may_talk_to_the_screensaver() {
        let manifest = include_str!("../../../../flatpak/org.openplay.OpenPlay.yml");
        assert!(
            manifest
                .lines()
                .any(|l| l.trim() == "- --talk-name=org.freedesktop.ScreenSaver"),
            "finish-args lacks --talk-name=org.freedesktop.ScreenSaver"
        );
    }
}
