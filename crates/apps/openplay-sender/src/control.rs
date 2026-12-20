//! Things shared between the UI and a running cast: Stop button, time limit,
//! approval code and live figures.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Live figures of a running cast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CastStats {
    pub encoder: &'static str,
    pub fps: f32,
    pub video_kbps: f32,
    pub audio_kbps: f32,
    /// Signaling round trip time. It shows how far the receiver is on the network,
    /// it is not the screen-to-screen delay.
    pub round_trip_ms: Option<u64>,
}

#[derive(Debug, Default)]
enum Code {
    #[default]
    NotNeeded,
    Wanted,
    Typed(String),
}

/// Where sending files to this cast's receiver stands (Quick Send).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FileSend {
    /// Nothing is being sent.
    #[default]
    Idle,
    /// The files are being read once, to get their checksums.
    Preparing,
    /// Waiting for "Allow this device to send you files?" on the receiver.
    AskingReceiver,
    /// Waiting for "Accept these files?" on the receiver.
    WaitingForAccept,
    /// `sent` of `total` bytes are confirmed by the receiver.
    Sending {
        sent: u64,
        total: u64,
    },
    Sent {
        files: usize,
    },
    /// Not sent, or not all of it, with a sentence for the person.
    NotSent(String),
}

impl FileSend {
    /// Whether a transfer is under way, so a new one cannot start.
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::Idle | Self::Sent { .. } | Self::NotSent(_))
    }
}

#[derive(Debug, Default)]
struct Files {
    /// Files and folders the user chose, until the cast takes them.
    request: Option<Vec<PathBuf>>,
    cancel: bool,
    status: FileSend,
    /// The cast is live and both ends carry data channels.
    possible: bool,
}

#[derive(Debug, Default)]
struct Live {
    files: Files,
    code: Code,
    stats: Option<CastStats>,
    limit: Option<Duration>,
    deadline: Option<Instant>,
}

/// Handle of one cast. All clones point to the same cast.
#[derive(Clone, Default)]
pub struct CastControl {
    stop: Arc<AtomicBool>,
    expired: Arc<AtomicBool>,
    live: Arc<Mutex<Live>>,
}

impl CastControl {
    /// Creates a cast which stops by itself after `limit` of sharing. With `None` it
    /// runs till somebody stops it.
    pub fn new(limit: Option<Duration>) -> Self {
        let control = Self::default();
        control.live().limit = limit;
        control
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Tells if the time limit stopped this cast.
    pub fn is_expired(&self) -> bool {
        self.expired.load(Ordering::Relaxed)
    }

    /// Call this when the screen starts going out. Only the first call starts the
    /// clock, so a reconnect does not give extra time.
    ///
    /// A separate thread tracks the time, because the UI is not redrawn when the
    /// window is minimised.
    pub fn mark_streaming(&self) {
        let deadline = {
            let mut live = self.live();
            let Some(limit) = live.limit else { return };
            if live.deadline.is_some() {
                return;
            }
            let deadline = Instant::now() + limit;
            live.deadline = Some(deadline);
            deadline
        };

        let control = self.clone();
        std::thread::spawn(move || {
            while !control.is_stopped() {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    control.expired.store(true, Ordering::Relaxed);
                    control.stop();
                    break;
                }
                std::thread::sleep(left.min(Duration::from_millis(250)));
            }
        });
    }

    /// Time remaining, once the clock has started.
    pub fn time_left(&self) -> Option<Duration> {
        let deadline = self.live().deadline?;
        Some(deadline.saturating_duration_since(Instant::now()))
    }

    /// Cast asks the user to enter the code shown on the receiver.
    pub fn request_code(&self) {
        self.live().code = Code::Wanted;
    }

    pub fn wants_code(&self) -> bool {
        matches!(self.live().code, Code::Wanted)
    }

    pub fn submit_code(&self, code: String) {
        let mut live = self.live();
        if matches!(live.code, Code::Wanted) {
            live.code = Code::Typed(code);
        }
    }

    /// Gives the typed code, only once.
    pub fn take_code(&self) -> Option<String> {
        let mut live = self.live();
        match std::mem::take(&mut live.code) {
            Code::Typed(code) => Some(code),
            other => {
                live.code = other;
                None
            }
        }
    }

    pub fn clear_code(&self) {
        self.live().code = Code::NotNeeded;
    }

    /// Asks the cast to send these files and folders. Does nothing while a
    /// transfer is under way, or when this cast cannot carry files.
    pub fn send_files(&self, paths: Vec<PathBuf>) {
        let mut live = self.live();
        if paths.is_empty() || !live.files.possible || live.files.status.is_active() {
            return;
        }
        live.files.status = FileSend::Preparing;
        live.files.cancel = false;
        live.files.request = Some(paths);
    }

    /// Gives the chosen files to the cast, only once.
    pub fn take_file_request(&self) -> Option<Vec<PathBuf>> {
        self.live().files.request.take()
    }

    /// Cancel was pressed on the transfer under way.
    pub fn cancel_files(&self) {
        let mut live = self.live();
        if live.files.status.is_active() {
            live.files.cancel = true;
        }
    }

    /// Tells the cast about a Cancel, only once.
    pub fn take_files_cancel(&self) -> bool {
        std::mem::take(&mut self.live().files.cancel)
    }

    pub fn set_file_send(&self, status: FileSend) {
        self.live().files.status = status;
    }

    pub fn file_send(&self) -> FileSend {
        self.live().files.status.clone()
    }

    /// Takes a result (sent, or why not) off the screen.
    pub fn dismiss_file_send(&self) {
        let mut live = self.live();
        if !live.files.status.is_active() {
            live.files.status = FileSend::Idle;
        }
    }

    /// Set by the cast: whether files can be sent on it right now.
    pub fn set_files_possible(&self, possible: bool) {
        let mut live = self.live();
        live.files.possible = possible;
        if !possible {
            live.files.request = None;
        }
    }

    pub fn files_possible(&self) -> bool {
        self.live().files.possible
    }

    pub fn set_stats(&self, stats: Option<CastStats>) {
        self.live().stats = stats;
    }

    pub fn stats(&self) -> Option<CastStats> {
        self.live().stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_is_seen_by_every_clone() {
        let control = CastControl::new(None);
        let other = control.clone();
        assert!(!other.is_stopped());
        control.stop();
        assert!(other.is_stopped());
        assert!(!other.is_expired());
    }

    #[test]
    fn without_a_limit_the_cast_never_expires() {
        let control = CastControl::new(None);
        control.mark_streaming();
        assert_eq!(control.time_left(), None);
        assert!(!control.is_stopped());
    }

    #[test]
    fn the_limit_stops_the_cast() {
        let control = CastControl::new(Some(Duration::from_millis(20)));
        assert_eq!(control.time_left(), None, "clock starts with streaming");
        control.mark_streaming();
        std::thread::sleep(Duration::from_millis(600));
        assert!(control.is_stopped());
        assert!(control.is_expired());
    }

    #[test]
    fn files_are_taken_once_and_only_when_the_cast_can_carry_them() {
        let control = CastControl::new(None);
        let files = || vec![PathBuf::from("/tmp/a.txt")];

        control.send_files(files());
        assert_eq!(control.take_file_request(), None, "not possible yet");
        assert_eq!(control.file_send(), FileSend::Idle);

        control.set_files_possible(true);
        control.send_files(Vec::new());
        assert_eq!(control.take_file_request(), None, "nothing chosen");
        control.send_files(files());
        assert_eq!(control.file_send(), FileSend::Preparing);
        // A second choice while one is under way is ignored.
        control.send_files(vec![PathBuf::from("/tmp/other.txt")]);
        assert_eq!(control.take_file_request(), Some(files()));
        assert_eq!(control.take_file_request(), None);

        // Cancel is seen once, and only while something is under way.
        control.cancel_files();
        assert!(control.take_files_cancel());
        assert!(!control.take_files_cancel());
        control.set_file_send(FileSend::Sent { files: 1 });
        control.cancel_files();
        assert!(!control.take_files_cancel());

        // A result is dismissed; a running transfer is not.
        control.dismiss_file_send();
        assert_eq!(control.file_send(), FileSend::Idle);
        control.set_file_send(FileSend::Sending { sent: 1, total: 2 });
        control.dismiss_file_send();
        assert_eq!(control.file_send(), FileSend::Sending { sent: 1, total: 2 });

        // When the cast can no longer carry files, a waiting choice is dropped.
        control.set_file_send(FileSend::Idle);
        control.send_files(files());
        control.set_files_possible(false);
        assert_eq!(control.take_file_request(), None);
    }

    #[test]
    fn a_code_is_taken_only_once_and_only_when_asked_for() {
        let control = CastControl::new(None);
        control.submit_code("111111".to_string());
        assert_eq!(control.take_code(), None);
        control.request_code();
        assert_eq!(control.take_code(), None);
        assert!(control.wants_code());
        control.submit_code("222222".to_string());
        assert_eq!(control.take_code().as_deref(), Some("222222"));
        assert_eq!(control.take_code(), None);
    }
}
