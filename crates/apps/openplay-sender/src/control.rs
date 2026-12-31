//! Things shared between the UI and a running cast: Stop button, time limit,
//! approval code and live figures.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use openplay_ui as theme;

use crate::pick_up::PickUp;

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

impl CastStats {
    /// What `encoder` says when no picture is sent.
    pub(crate) const SOUND_ONLY: &'static str = "Sound only";

    /// Whether only sound is sent, and no picture.
    pub fn sound_only(&self) -> bool {
        self.encoder == Self::SOUND_ONLY
    }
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
    /// Files and folders chosen before there was a session (Quick Send
    /// without a cast), until its link is up.
    queued: Option<Vec<PathBuf>>,
    cancel: bool,
    status: FileSend,
    /// Offer the receiver compressed files, from the next transfer on.
    compress: bool,
    /// The cast is live and both ends carry data channels.
    possible: bool,
}

/// How long a clipboard sentence stays on the cast card.
const CLIPBOARD_NOTE_TIME: Duration = Duration::from_secs(6);

/// Where sharing clipboards with this cast's receiver stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ClipboardShare {
    #[default]
    Off,
    /// Waiting for "Share clipboards with this device?" on the receiver.
    Asking,
    On,
    /// Not shared, with a sentence for the person.
    NotShared(String),
}

#[derive(Default)]
struct Clip {
    status: ClipboardShare,
    /// "Share clipboard" was pressed, until the cast takes it.
    start: bool,
    stop: bool,
    /// Text the window read after "Send clipboard", until the cast takes it.
    to_send: Option<String>,
    /// Text from the receiver, until the window puts it on the clipboard.
    arrived: Option<(String, Instant)>,
    /// A sentence to show for a short while, and when it was set.
    note: Option<(String, Instant)>,
    /// "Send clipboard" was pressed and the window asked the system for the
    /// clipboard's text, at this moment.
    reading: Option<Instant>,
}

impl Clip {
    /// Shared, and no Stop waits to be carried out.
    fn is_shared(&self) -> bool {
        self.status == ClipboardShare::On && !self.stop
    }
}

// By hand: two fields hold clipboard text.
impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clip")
            .field("status", &self.status)
            .field("to_send", &self.to_send.is_some())
            .field("arrived", &self.arrived.is_some())
            .finish()
    }
}

#[derive(Debug, Default)]
struct Live {
    clip: Clip,
    pick_up: PickUp,
    files: Files,
    code: Code,
    stats: Option<CastStats>,
    /// The screen or the sound went out at least once.
    streaming: bool,
    limit: Option<Duration>,
    deadline: Option<Instant>,
    /// The cast goes through a relay, so what it carries crosses the internet.
    via_internet: bool,
}

/// [`CastControl::pick_up`]'s view into the lock.
struct PickUpGuard<'a>(MutexGuard<'a, Live>);

impl std::ops::Deref for PickUpGuard<'_> {
    type Target = PickUp;
    fn deref(&self) -> &PickUp {
        &self.0.pick_up
    }
}

impl std::ops::DerefMut for PickUpGuard<'_> {
    fn deref_mut(&mut self) -> &mut PickUp {
        &mut self.0.pick_up
    }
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

    /// Pick Up of this cast. Holds the lock of the whole handle: let go of it
    /// before calling another method.
    pub(crate) fn pick_up(&self) -> impl std::ops::DerefMut<Target = PickUp> + '_ {
        PickUpGuard(self.live())
    }

    /// Whether `other` is a handle of the same cast.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.live, &other.live)
    }

    /// Asks the cast to stop.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Whether a stop was asked for.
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
            live.streaming = true;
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

    /// Whether the screen or the sound has gone out, by [`Self::mark_streaming`].
    pub fn is_streaming(&self) -> bool {
        self.live().streaming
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

    /// Whether the cast waits for the user to type the receiver's code.
    pub fn wants_code(&self) -> bool {
        matches!(self.live().code, Code::Wanted)
    }

    /// Hands over the typed code. Ignored unless a code is wanted.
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

    /// Marks that no code is needed.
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

    /// Keeps files and folders chosen before there is a session, for Quick
    /// Send without a cast, till [`Self::release_queued_files`].
    pub fn queue_files(&self, paths: Vec<PathBuf>) {
        let mut live = self.live();
        live.files.status = FileSend::Preparing;
        live.files.cancel = false;
        live.files.queued = Some(paths);
    }

    /// Set by the session when its link is up: the files chosen before it
    /// are now a request like one made during a cast. Dropped if a Cancel
    /// got there first, or if the session cannot carry files.
    pub fn release_queued_files(&self) {
        let mut live = self.live();
        let queued = live.files.queued.take();
        if live.files.possible && live.files.status == FileSend::Preparing {
            live.files.request = queued;
        }
    }

    /// The files chosen before the session, while they wait for its link.
    pub(crate) fn queued_files(&self) -> Option<Vec<PathBuf>> {
        self.live().files.queued.clone()
    }

    /// Files chosen before the session are still waiting for its link.
    pub fn files_queued(&self) -> bool {
        self.live().files.queued.is_some()
    }

    /// Set by the window: whether the next transfer offers compression.
    pub fn set_compress_files(&self, compress: bool) {
        self.live().files.compress = compress;
    }

    /// Whether the next transfer offers compression.
    pub fn compresses_files(&self) -> bool {
        self.live().files.compress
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

    /// Set by the cast: what the window shows about the file transfer.
    pub fn set_file_send(&self, status: FileSend) {
        self.live().files.status = status;
    }

    /// What the window shows about the file transfer.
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
            live.files.queued = None;
        }
    }

    /// Set by whoever starts the cast: it goes through a relay.
    pub fn set_via_internet(&self, via_internet: bool) {
        self.live().via_internet = via_internet;
    }

    /// Whether the cast goes through a relay.
    pub fn via_internet(&self) -> bool {
        self.live().via_internet
    }

    /// Whether files can be sent on this cast right now.
    pub fn files_possible(&self) -> bool {
        self.live().files.possible
    }

    /// Where sharing clipboards with the receiver stands.
    pub fn clipboard(&self) -> ClipboardShare {
        self.live().clip.status.clone()
    }

    /// When sharing is no longer on, for any reason, nothing that waits
    /// crosses: not text from the receiver, not text to send, not a read.
    pub fn set_clipboard(&self, status: ClipboardShare) {
        let mut live = self.live();
        if status != ClipboardShare::On {
            live.clip.to_send = None;
            live.clip.arrived = None;
            live.clip.reading = None;
        }
        live.clip.status = status;
    }

    /// "Share clipboard" was pressed. Only where the cast can carry data.
    pub fn start_clipboard(&self) {
        let mut live = self.live();
        if live.files.possible
            && !matches!(
                live.clip.status,
                ClipboardShare::Asking | ClipboardShare::On
            )
        {
            live.clip.start = true;
        }
    }

    /// Tells the cast that "Share clipboard" was pressed, only once.
    pub fn take_clipboard_start(&self) -> bool {
        std::mem::take(&mut self.live().clip.start)
    }

    /// "Stop" was pressed on the clipboard line. Nothing that waits crosses
    /// after it, in either direction.
    pub fn stop_clipboard(&self) {
        let mut live = self.live();
        live.clip.stop = true;
        live.clip.to_send = None;
        live.clip.arrived = None;
        live.clip.reading = None;
    }

    /// Tells the cast about a clipboard Stop, only once.
    pub fn take_clipboard_stop(&self) -> bool {
        std::mem::take(&mut self.live().clip.stop)
    }

    /// The window read this text because "Send clipboard" was pressed.
    pub fn send_clipboard(&self, text: String) {
        let mut live = self.live();
        if live.clip.is_shared() {
            live.clip.to_send = Some(text);
        }
    }

    /// Gives the text to send to the cast, only once.
    pub fn take_clipboard_to_send(&self) -> Option<String> {
        self.live().clip.to_send.take()
    }

    /// Keeps text from the receiver for the window. Dropped unless sharing is on.
    pub fn set_clipboard_arrived(&self, text: String) {
        let mut live = self.live();
        // The cast sees a Stop only on its next round.
        if live.clip.is_shared() {
            live.clip.arrived = Some((text, Instant::now()));
        }
    }

    /// Text from the receiver to put on the clipboard, only once.
    pub fn take_clipboard_arrived(&self) -> Option<String> {
        let mut live = self.live();
        let (text, at) = live.clip.arrived.take().filter(|_| live.clip.is_shared())?;
        if at.elapsed() >= theme::CLIPBOARD_MAX_WAIT {
            // Not written: it would replace what was copied since.
            live.clip.note = Some((
                "Text from the receiver waited too long and was not put on the clipboard."
                    .to_string(),
                Instant::now(),
            ));
            return None;
        }
        Some(text)
    }

    /// Sets the sentence about the clipboard to show for a short while.
    pub fn set_clipboard_note(&self, note: String) {
        self.live().clip.note = Some((note, Instant::now()));
    }

    /// The sentence to show, while it is fresh.
    pub fn clipboard_note(&self) -> Option<String> {
        let mut live = self.live();
        if live
            .clip
            .note
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= CLIPBOARD_NOTE_TIME)
        {
            live.clip.note = None;
        }
        live.clip.note.as_ref().map(|(text, _)| text.clone())
    }

    /// The window asked the system for the clipboard's text.
    pub fn begin_clipboard_read(&self) {
        self.live().clip.reading = Some(Instant::now());
    }

    /// Since when the window waits for the clipboard's text, if it does.
    pub fn clipboard_read_since(&self) -> Option<Instant> {
        self.live().clip.reading
    }

    /// The window no longer waits for the clipboard's text.
    pub fn end_clipboard_read(&self) {
        self.live().clip.reading = None;
    }

    /// The session is over: nothing is shared, and nothing waits.
    pub fn clipboard_session_ended(&self) {
        let mut live = self.live();
        if matches!(
            live.clip.status,
            ClipboardShare::Asking | ClipboardShare::On
        ) {
            live.clip.status = ClipboardShare::Off;
        }
        live.clip.start = false;
        live.clip.stop = false;
        live.clip.to_send = None;
        live.clip.arrived = None;
        live.clip.reading = None;
    }

    /// Set by the cast: its live figures, or `None` when there are none.
    pub fn set_stats(&self, stats: Option<CastStats>) {
        self.live().stats = stats;
    }

    /// The live figures of the cast, if any.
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

    /// Quick Send without a cast: the files are chosen first, so they wait
    /// for a session that does not exist yet.
    #[test]
    fn files_chosen_before_the_session_wait_for_it() {
        let control = CastControl::new(None);
        let files = || vec![PathBuf::from("/tmp/a.txt")];
        control.queue_files(files());
        assert!(!control.files_possible());
        assert!(control.file_send().is_active());
        // The receiver let us in, but the link is not up: not taken yet.
        control.set_files_possible(true);
        assert_eq!(control.take_file_request(), None);
        // The link is up: the session takes them, once.
        control.release_queued_files();
        assert_eq!(control.take_file_request(), Some(files()));
        control.release_queued_files();
        assert_eq!(control.take_file_request(), None);

        // A session that cannot carry files drops them.
        let control = CastControl::new(None);
        control.queue_files(files());
        control.set_files_possible(false);
        control.set_files_possible(true);
        control.release_queued_files();
        assert_eq!(control.take_file_request(), None);

        // Cancel before the link was up: they are not sent after all.
        let control = CastControl::new(None);
        control.queue_files(files());
        control.set_files_possible(true);
        control.cancel_files();
        assert!(control.take_files_cancel());
        control.set_file_send(FileSend::NotSent("Cancelled.".into()));
        control.release_queued_files();
        assert_eq!(control.take_file_request(), None);
    }

    #[test]
    fn the_clipboard_is_shared_only_where_the_cast_can_carry_it_and_text_is_taken_once() {
        let control = CastControl::new(None);
        control.start_clipboard();
        assert!(!control.take_clipboard_start(), "this cast carries no data");

        control.set_files_possible(true);
        control.start_clipboard();
        assert!(control.take_clipboard_start());
        assert!(!control.take_clipboard_start());

        // Text is taken for sending only while clipboards are shared.
        control.send_clipboard("early".to_string());
        assert_eq!(control.take_clipboard_to_send(), None);
        control.set_clipboard(ClipboardShare::On);
        control.start_clipboard();
        assert!(!control.take_clipboard_start(), "already shared");
        control.send_clipboard("copied".to_string());
        assert_eq!(control.take_clipboard_to_send().as_deref(), Some("copied"));
        assert_eq!(control.take_clipboard_to_send(), None);

        control.set_clipboard_arrived("from the receiver".to_string());
        assert_eq!(
            control.take_clipboard_arrived().as_deref(),
            Some("from the receiver")
        );
        assert_eq!(control.take_clipboard_arrived(), None);

        // The end of the session leaves nothing waiting, and no text shows
        // in Debug output on the way.
        control.send_clipboard("secret".to_string());
        control.set_clipboard_arrived("secret".to_string());
        control.begin_clipboard_read();
        assert!(!format!("{:?}", control.live()).contains("secret"));
        control.clipboard_session_ended();
        assert_eq!(control.clipboard(), ClipboardShare::Off);
        assert_eq!(control.take_clipboard_to_send(), None);
        assert_eq!(control.take_clipboard_arrived(), None);
        assert_eq!(control.clipboard_read_since(), None);
    }

    #[test]
    fn a_cast_knows_if_it_goes_through_a_relay() {
        let control = CastControl::new(None);
        assert!(!control.via_internet());
        control.set_via_internet(true);
        assert!(control.clone().via_internet());
    }

    /// Text that waited longer than the limit is dropped with a sentence, not
    /// written over what was copied since.
    #[test]
    fn clipboard_text_that_waited_too_long_is_dropped_and_the_person_told() {
        let control = CastControl::new(None);
        control.set_clipboard(ClipboardShare::On);
        control.set_clipboard_arrived("old".to_string());
        let old = Instant::now() - theme::CLIPBOARD_MAX_WAIT;
        control.live().clip.arrived = Some(("old".to_string(), old));
        assert_eq!(control.take_clipboard_arrived(), None);
        assert!(control
            .clipboard_note()
            .is_some_and(|note| note.contains("waited too long")));
        assert_eq!(control.take_clipboard_arrived(), None, "and not kept");

        control.set_clipboard_arrived("fresh".to_string());
        assert_eq!(control.take_clipboard_arrived().as_deref(), Some("fresh"));
    }

    /// The cast carries out a Stop a moment after it was pressed. Text that
    /// waits, or comes in that moment, must not cross.
    #[test]
    fn no_clipboard_text_crosses_after_stop_was_pressed() {
        let control = CastControl::new(None);
        control.set_clipboard_arrived("not shared".to_string());
        assert_eq!(control.take_clipboard_arrived(), None);

        control.set_clipboard(ClipboardShare::On);
        control.send_clipboard("waiting".to_string());
        control.set_clipboard_arrived("waiting".to_string());
        control.begin_clipboard_read();
        control.stop_clipboard();
        assert_eq!(control.take_clipboard_to_send(), None);
        assert_eq!(control.take_clipboard_arrived(), None);
        assert_eq!(control.clipboard_read_since(), None);

        control.send_clipboard("late".to_string());
        control.set_clipboard_arrived("late".to_string());
        assert_eq!(control.take_clipboard_to_send(), None);
        assert_eq!(control.take_clipboard_arrived(), None);
    }

    /// The receiver stopped, or the channel ended: a minimised window that
    /// runs its next frame later must not put the text on the clipboard.
    #[test]
    fn nothing_waits_once_sharing_ended_for_any_reason() {
        for ended in [
            ClipboardShare::NotShared("The receiver stopped sharing clipboards.".into()),
            ClipboardShare::Off,
            ClipboardShare::Asking,
        ] {
            let control = CastControl::new(None);
            control.set_clipboard(ClipboardShare::On);
            control.set_clipboard_arrived("from the receiver".to_string());
            control.send_clipboard("to send".to_string());
            control.begin_clipboard_read();
            control.set_clipboard(ended.clone());
            assert_eq!(control.take_clipboard_arrived(), None, "{ended:?}");
            assert_eq!(control.take_clipboard_to_send(), None, "{ended:?}");
            assert_eq!(control.clipboard_read_since(), None, "{ended:?}");
        }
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
