//! The "Download model" step of live captions (slice 4 of #117): what the
//! window knows about getting the speech model, and the one download thread.
//!
//! Built only with the `captions` feature, and dormant: the window shows
//! nothing about it unless the app gave it a [`ModelInstaller`] **and** a
//! caption provider, which the real app does only in a `captions-whisper`
//! build.
//!
//! The rules, kept here so the window cannot break them:
//! - **Never by itself.** Nothing in this file starts a download except
//!   [`ModelSetup::start`], which the window calls from the "Download" button
//!   of the second step. Showing the offer, turning captions on and starting
//!   the app all leave the network alone.
//! - **One download at a time.** [`ModelSetup::start`] does nothing while one is
//!   running.
//! - **Its own thread.** The download never runs on the window's thread or a
//!   GStreamer thread; the window only reads a small shared state.
//! - **Plain text.** The failure sentence comes from the installer and carries
//!   no address, path or bytes; progress is numbers only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::captions::Repaint;

/// Gets the speech model onto this computer. The real one ([`crate::captions_download`])
/// fetches the pinned file; tests use a fake.
pub trait ModelInstaller: Send + Sync {
    /// Download size in whole megabytes, for the sentence the person reads first.
    fn megabytes(&self) -> u64;
    /// Where it comes from, as the person reads it ("Hugging Face").
    fn source(&self) -> &'static str;
    /// Whether the model file is already in place. Cheap: called every frame.
    fn installed(&self) -> bool;
    /// Fetches and checks the model, blocking. Checks `cancel` often and calls
    /// `progress(done, total)`. `Err` is one plain sentence for the window.
    fn download(
        &self,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String>;
}

/// Where the offer is. `Running` and `Cancelling` mean a thread is alive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// The one-line offer and the "Download model" button.
    Offer,
    /// Size and source shown, waiting for the second, explicit click.
    Confirm,
    Running {
        done: u64,
        total: u64,
    },
    Cancelling,
    /// It did not work; the sentence is plain. "Retry" starts again.
    Problem(String),
    /// The file is in place and checked. "OK" hides the line.
    Done,
}

struct Shared {
    stage: Stage,
    cancel: Arc<AtomicBool>,
}

/// The window's handle on the model download.
pub struct ModelSetup {
    installer: Arc<dyn ModelInstaller>,
    repaint: Repaint,
    shared: Arc<Mutex<Shared>>,
}

fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    // A panic in the download thread must not take the window down with it.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl ModelSetup {
    /// Starts at the offer: nothing is downloaded until the person asks.
    pub fn new(installer: Arc<dyn ModelInstaller>, repaint: Repaint) -> Self {
        Self {
            installer,
            repaint,
            shared: Arc::new(Mutex::new(Shared {
                stage: Stage::Offer,
                cancel: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    /// Whether the model file is already in place.
    pub fn installed(&self) -> bool {
        self.installer.installed()
    }

    /// Download size in whole megabytes.
    pub fn megabytes(&self) -> u64 {
        self.installer.megabytes()
    }

    /// Where the model comes from, as the person reads it.
    pub fn source(&self) -> &'static str {
        self.installer.source()
    }

    /// A copy of the step the download is at.
    pub fn stage(&self) -> Stage {
        lock(&self.shared).stage.clone()
    }

    /// First click: show the size and the source. Starts nothing.
    pub fn ask(&self) {
        let mut s = lock(&self.shared);
        if s.stage == Stage::Offer {
            s.stage = Stage::Confirm;
        }
    }

    /// "Not now" on the second step, or after a problem.
    pub fn back(&self) {
        let mut s = lock(&self.shared);
        if matches!(s.stage, Stage::Confirm | Stage::Problem(_)) {
            s.stage = Stage::Offer;
        }
    }

    /// "OK" after a finished download.
    pub fn dismiss(&self) {
        let mut s = lock(&self.shared);
        if s.stage == Stage::Done {
            s.stage = Stage::Offer;
        }
    }

    /// The explicit second click (or "Retry"): starts the one download thread.
    /// Does nothing unless the person has been shown the size and source (or a
    /// problem) and no download is running.
    pub fn start(&self) {
        let cancel = {
            let mut s = lock(&self.shared);
            if !matches!(s.stage, Stage::Confirm | Stage::Problem(_)) {
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            s.cancel = cancel.clone();
            s.stage = Stage::Running { done: 0, total: 0 };
            cancel
        };
        let installer = self.installer.clone();
        let shared = self.shared.clone();
        let repaint = self.repaint.clone();
        let spawned = std::thread::Builder::new()
            .name("model-download".into())
            .spawn(move || {
                let mut last = Instant::now();
                let result = installer.download(&cancel, &mut |done, total| {
                    let mut s = lock(&shared);
                    if matches!(s.stage, Stage::Running { .. }) {
                        s.stage = Stage::Running { done, total };
                    }
                    drop(s);
                    if last.elapsed() >= Duration::from_millis(100) {
                        last = Instant::now();
                        repaint();
                    }
                });
                let mut s = lock(&shared);
                s.stage = match result {
                    Ok(()) => Stage::Done,
                    Err(sentence) => Stage::Problem(sentence),
                };
                drop(s);
                repaint();
            });
        if spawned.is_err() {
            lock(&self.shared).stage =
                Stage::Problem("The download could not be started".to_string());
        }
    }

    /// Asks the running download to stop. It ends at its next check.
    pub fn cancel(&self) {
        let mut s = lock(&self.shared);
        if matches!(s.stage, Stage::Running { .. }) {
            s.cancel.store(true, Ordering::SeqCst);
            s.stage = Stage::Cancelling;
        }
    }

    /// Test helper: whether a download thread is alive.
    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        matches!(
            lock(&self.shared).stage,
            Stage::Running { .. } | Stage::Cancelling
        )
    }
}

impl Drop for ModelSetup {
    /// Closing the window stops a running download; nothing is left half done
    /// (the downloader removes its `.part`).
    fn drop(&mut self) {
        lock(&self.shared).cancel.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    /// Waits for `release`, reporting progress, then answers `outcome`.
    pub(crate) struct Fake {
        pub installed: AtomicBool,
        pub calls: AtomicUsize,
        pub gate: Mutex<Option<mpsc::Receiver<()>>>,
        pub outcome: Result<(), String>,
    }

    impl Fake {
        pub(crate) fn new(outcome: Result<(), String>) -> (Arc<Self>, mpsc::Sender<()>) {
            let (tx, rx) = mpsc::channel();
            (
                Arc::new(Self {
                    installed: AtomicBool::new(false),
                    calls: AtomicUsize::new(0),
                    gate: Mutex::new(Some(rx)),
                    outcome,
                }),
                tx,
            )
        }
    }

    impl ModelInstaller for Fake {
        fn megabytes(&self) -> u64 {
            78
        }
        fn source(&self) -> &'static str {
            "Hugging Face"
        }
        fn installed(&self) -> bool {
            self.installed.load(Ordering::SeqCst)
        }
        fn download(
            &self,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(u64, u64),
        ) -> Result<(), String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            progress(10, 100);
            let gate = self.gate.lock().unwrap().take();
            if let Some(rx) = gate {
                // Ends on a release, a dropped sender, or a cancel.
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("The download was cancelled".to_string());
                    }
                    match rx.recv_timeout(Duration::from_millis(10)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            }
            if self.outcome.is_ok() {
                self.installed.store(true, Ordering::SeqCst);
            }
            self.outcome.clone()
        }
    }

    fn setup(f: &Arc<Fake>) -> ModelSetup {
        ModelSetup::new(f.clone(), Arc::new(|| {}))
    }

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn nothing_starts_before_the_second_click() {
        let (f, _release) = Fake::new(Ok(()));
        let s = setup(&f);
        // Creating it, showing the offer and a stray start do not download.
        s.start();
        assert_eq!(s.stage(), Stage::Offer);
        s.ask();
        assert_eq!(s.stage(), Stage::Confirm);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        // "Not now" goes back and still downloads nothing.
        s.back();
        assert_eq!(s.stage(), Stage::Offer);
        s.start();
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_download_runs_off_the_calling_thread_and_one_at_a_time() {
        let (f, release) = Fake::new(Ok(()));
        let s = setup(&f);
        s.ask();
        s.start();
        // `start` returned while the installer is still blocked: another thread.
        assert!(s.is_running());
        wait_for("progress", || {
            s.stage()
                == Stage::Running {
                    done: 10,
                    total: 100,
                }
        });
        // A second start, and a second ask, change nothing.
        s.start();
        s.ask();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(f.calls.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        wait_for("done", || s.stage() == Stage::Done);
        assert!(s.installed() && !s.is_running());
        s.dismiss();
        assert_eq!(s.stage(), Stage::Offer);
    }

    #[test]
    fn cancel_stops_it_and_a_retry_is_possible() {
        let (f, _release) = Fake::new(Ok(()));
        let s = setup(&f);
        s.ask();
        s.start();
        wait_for("running", || matches!(s.stage(), Stage::Running { .. }));
        s.cancel();
        assert_eq!(s.stage(), Stage::Cancelling);
        wait_for("problem", || matches!(s.stage(), Stage::Problem(_)));
        assert!(!s.installed());
        // Retry starts a fresh download (the gate was used up, so it finishes).
        s.start();
        wait_for("done", || s.stage() == Stage::Done);
        assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_problem_keeps_the_plain_sentence() {
        let (f, release) = Fake::new(Err("Could not reach the download site".to_string()));
        let s = setup(&f);
        s.ask();
        s.start();
        release.send(()).unwrap();
        wait_for("problem", || {
            s.stage() == Stage::Problem("Could not reach the download site".to_string())
        });
        assert!(!s.installed());
    }

    #[test]
    fn dropping_the_setup_cancels_a_running_download() {
        let (f, _release) = Fake::new(Ok(()));
        let s = setup(&f);
        s.ask();
        s.start();
        wait_for("running", || matches!(s.stage(), Stage::Running { .. }));
        let shared = s.shared.clone();
        drop(s);
        wait_for("ended by drop", || {
            matches!(lock(&shared).stage, Stage::Problem(_))
        });
    }
}
