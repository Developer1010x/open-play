//! Casting to an OpenPlay receiver.
//!
//! - `connect`: reaching the receiver over TLS, pinned or not
//! - `handshake`: the Allow wait and the code / remembered-device proof
//! - `session`: the media pipeline and the WebRTC offer/ICE loop
//! - `files`: Quick Send, sending files to the receiver of a live cast, or of
//!   a session for files only (`CastSettings::files_only`)
//! - `reach`: a receiver on another network, through a relay (EXPERIMENTAL)
//! - `clipboard`: Shared Clipboard with the receiver of a live cast
//! - `link`: Pick Up, web links to and from the receiver of a live cast
//! - `identity`: this sender's name and id, and where pairings are remembered
//!
//! This file holds the cast loop which reconnects when a session is lost. A
//! session for files only is never reconnected.

mod clipboard;
mod connect;
mod files;
mod handshake;
mod identity;
mod link;
mod reach;
mod session;

use super::*;

use session::run_openplay_pipeline;

pub(crate) use handshake::told_wait;
pub use reach::{CastRoute, ReachTarget};

// ─── OpenPlay (WebRTC) ────────────────────────────────────────────────────────

/// Where to cast.
#[derive(Debug, Clone)]
pub struct OpenPlayTarget {
    /// All addresses advertised by the receiver, best one first.
    ///
    /// We keep all of them because mDNS gives every interface of the receiver. On a
    /// machine with Docker, the bridge addresses come before the real one. So we try
    /// one by one till one answers as the receiver.
    pub addrs: Vec<SocketAddr>,
    /// Certificate fingerprint from mDNS. The connection is pinned to it.
    ///
    /// It is `None` only for a receiver added by address. In that case we accept
    /// whatever certificate comes, and the approval code (tied to that certificate)
    /// proves who is on the other side.
    pub fingerprint: Option<String>,
}

/// Status lines shown while an OpenPlay cast is running.
///
/// The UI takes any status having "ended", "failed", "stopped" or "error" as end
/// of cast. So these lines must not have those words.
const STATUS_CONNECTING: &str = "Connecting to OpenPlay receiver...";
const STATUS_AWAITING_CONSENT: &str = "Waiting for Allow to be pressed on the receiver...";
const STATUS_ENTER_CODE: &str = "Type the code shown on the receiver";
const STATUS_CHECKING_CODE: &str = "Checking the code...";
const STATUS_STREAMING: &str = "Casting";
/// The screen gave no picture for a while, so nothing could be offered to the
/// receiver. The cast goes on waiting: a picture may still come, and Stop works.
const STATUS_NO_PICTURE: &str = "No picture of this computer's screen yet...";
/// Quick Send without a cast: nothing is cast, so the card must not say so.
const STATUS_FILES_CONNECTED: &str = "Connected, for files only";
const STATUS_RECONNECTING: &str = "Connection lost — reconnecting...";

/// Result of one session attempt, when it is not a final error.
#[derive(Debug)]
enum SessionOutcome {
    /// Receiver ended the cast on purpose.
    Ended,
    /// Could not reach the receiver, or it was busy. Media pipeline was not built,
    /// so the screen capture is still unused.
    NotStarted(String),
    /// Reach only: the relay did not connect us. No receiver has heard of us.
    NotReached(String),
    /// Session was approved and then lost. The capture is already used up.
    Lost(String),
    /// A Sound Only session was approved and then lost before any sound had
    /// flowed, such as a missing audio source. See [`EarlyFailures`].
    LostEarly(String),
}

/// How many Sound Only sessions in a row may be lost before any sound flowed.
/// After that the cast ends and the receiver is not asked again: each retry
/// would put an Allow prompt on its screen for a source which cannot work.
const MAX_EARLY_FAILURES: u32 = 3;

/// Counts consecutive Sound Only sessions lost before any media flowed.
#[derive(Debug, Default)]
struct EarlyFailures(u32);

impl EarlyFailures {
    /// Records one. Returns `true` when it is time to give up.
    fn record_early_loss(&mut self) -> bool {
        self.0 = self.0.saturating_add(1);
        self.0 >= MAX_EARLY_FAILURES
    }

    /// Sound did flow, so the source works: start counting again.
    fn reset(&mut self) {
        self.0 = 0;
    }
}

/// Wait time before the next reconnect, after `failures` failures in a row.
///
/// Retries are unlimited because a cast lasts till somebody ends it. Only Stop,
/// a refusal, or the receiver ending the cast will stop the retries.
fn reconnect_delay(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((1u64 << failures.min(4)).min(10))
}

/// Makes every end of a files-only session the last one. A reconnect would
/// put Allow on the receiver's screen again and send the files again, with
/// nobody at this end having asked for it.
fn only_once(
    files_only: bool,
    outcome: anyhow::Result<SessionOutcome>,
) -> anyhow::Result<SessionOutcome> {
    if !files_only {
        return outcome;
    }
    match outcome {
        Ok(
            SessionOutcome::NotStarted(reason)
            | SessionOutcome::Lost(reason)
            | SessionOutcome::LostEarly(reason),
        ) => Err(anyhow::anyhow!(reason)),
        other => other,
    }
}

/// The final status line of a files-only session. Like every final line it
/// contains "ended", "failed" or "stopped", and it does not call it a cast.
fn files_final_status(result: &anyhow::Result<()>, files: &FileSend) -> String {
    match (result, files) {
        (Err(e), _) if e.to_string().contains("stopped by user") => {
            "Quick Send stopped".to_string()
        }
        (Err(e), _) => format!("Quick Send failed: {e}"),
        (Ok(()), FileSend::Sent { files: 1 }) => "Quick Send ended: 1 file sent".to_string(),
        (Ok(()), FileSend::Sent { files }) => format!("Quick Send ended: {files} files sent"),
        (Ok(()), FileSend::NotSent(why)) => format!("Quick Send ended: {why}"),
        (Ok(()), _) => "Quick Send ended".to_string(),
    }
}

/// Sleeps for `delay`. Returns `false` immediately if Stop is pressed.
async fn sleep_unless_stopped(delay: std::time::Duration, control: &CastControl) -> bool {
    let deadline = tokio::time::Instant::now() + delay;
    while tokio::time::Instant::now() < deadline {
        if control.is_stopped() {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    !control.is_stopped()
}

/// Casts to an OpenPlay receiver over WebRTC and reconnects if the link drops.
///
/// A reconnect is a new session request, so Allow has to be pressed again on the
/// receiver. This is intentional. A remembered device skips only the code, never
/// the prompt.
///
/// A cast through a relay ([`ReachTarget`]) is never reconnected, because its ID
/// worked only once.
pub async fn start_openplay_cast(
    target: impl Into<CastRoute>,
    settings: CastSettings,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    let target = target.into();
    let settings = settings.effective();
    // Sound Only reads the sound from PulseAudio or PipeWire, which is Linux only.
    if settings.sound_only && !cfg!(target_os = "linux") {
        status_callback("Casting failed: Sound Only needs Linux");
        return;
    }

    // Files without a cast are for a receiver reached directly. A Reach ID
    // works once, and it was typed for a cast.
    if settings.files_only && target.is_reach() {
        status_callback("Quick Send failed: files cannot be sent through a relay without a cast");
        return;
    }

    // Files that cannot be sent are refused before the receiver asks anyone.
    if settings.files_only {
        // `why` may name a file: it is shown, and `check_queued` has logged.
        if let Err(why) = files::check_queued(&control).await {
            status_callback(&if control.is_stopped() {
                "Quick Send stopped".to_string()
            } else {
                format!("Quick Send failed: {why}")
            });
            return;
        }
    }

    // Sound Only has no screen, so no screen-sharing dialog and no capture.
    // The same for a files-only session.
    let mut capture = if settings.sound_only || settings.files_only {
        None
    } else {
        status_callback("Starting screen capture...");
        // The dialog can stay open for ever, so Stop must work there too.
        match unless_stopped(
            &control,
            start_capture(settings.second_screen, settings.virtual_size()),
        )
        .await
        {
            Ok(Ok(c)) => Some(c),
            Ok(Err(e)) => {
                error!(%e, "Screen capture failed");
                status_callback(&format!("Capture failed: {e}"));
                return;
            }
            Err(_) => {
                status_callback("Casting stopped");
                return;
            }
        }
    };
    status_callback(STATUS_CONNECTING);

    let mut reconnecting = false;
    let mut failures: u32 = 0;
    let mut early = EarlyFailures::default();

    let result: anyhow::Result<()> = loop {
        let mut capture_config = match &capture {
            Some(capture) => make_capture_config(capture, settings.framerate),
            None => sound_only_capture_config(settings.framerate),
        };
        capture_config.crop = settings.crop;
        capture_config.max_height = settings.max_height;
        // On a Mac the extra display was already made in that size, so there
        // is nothing to ask of the source.
        #[cfg(not(target_os = "macos"))]
        {
            capture_config.virtual_size = settings.virtual_size();
        }
        if capture.is_some() {
            info!(
                width = capture_config.width,
                height = capture_config.height,
                virtual_size = ?capture_config.virtual_size,
                "Capture session started"
            );
        }

        // `status_callback` is not `Send`, so the task sends status through this.
        let (status_tx, mut status_rx) = mpsc::unbounded_channel::<&'static str>();
        let task = tokio_handle.spawn(run_openplay_pipeline(
            target.clone(),
            capture_config,
            settings.clone(),
            control.clone(),
            status_tx,
        ));
        // The loop ends when the task finishes and drops its sender.
        while let Some(status) = status_rx.recv().await {
            status_callback(status);
        }

        let outcome = match task.await {
            Ok(outcome) => Ok(only_once(settings.files_only, target.last_word(outcome))),
            Err(e) => Err(e),
        };
        let capture_used = match outcome {
            Ok(Ok(SessionOutcome::NotReached(reason))) => break Err(anyhow::anyhow!(reason)),
            Ok(Ok(SessionOutcome::Ended)) => break Ok(()),
            Ok(Ok(SessionOutcome::NotStarted(reason))) if !reconnecting => {
                break Err(anyhow::anyhow!(reason))
            }
            Ok(Ok(SessionOutcome::NotStarted(reason))) => {
                failures = failures.saturating_add(1);
                info!(%reason, failures, "Reconnect did not succeed");
                false
            }
            Ok(Ok(SessionOutcome::LostEarly(reason))) => {
                warn!(%reason, "Sound Only session lost before any sound flowed");
                if early.record_early_loss() {
                    break Err(anyhow::anyhow!(
                        "Sound Only could not start, so it will not retry: {reason}"
                    ));
                }
                reconnecting = true;
                failures = 0;
                true
            }
            Ok(Ok(SessionOutcome::Lost(reason))) => {
                early.reset();
                warn!(%reason, "OpenPlay session lost");
                reconnecting = true;
                failures = 0;
                true
            }
            Ok(Err(e)) => break Err(e),
            Err(e) if e.is_cancelled() => break Err(anyhow::anyhow!("Casting stopped by user")),
            Err(e) => break Err(anyhow::anyhow!("internal error: {e}")),
        };

        status_callback(STATUS_RECONNECTING);
        if !sleep_unless_stopped(reconnect_delay(failures), &control).await {
            break Err(anyhow::anyhow!("Casting stopped by user"));
        }

        // One PipeWire connection of the portal serves only one pipeline, so take
        // a new one if it was used. The portal remembers the chosen screen, so
        // normally it does not ask again.
        // A Mac's Second Screen keeps its display: a new one would throw the
        // windows on it back to the main screen at every reconnect.
        #[cfg(target_os = "macos")]
        let capture_used = capture_used && !settings.second_screen;
        if capture_used && capture.is_some() {
            capture = match unless_stopped(
                &control,
                start_capture(settings.second_screen, settings.virtual_size()),
            )
            .await
            {
                Ok(Ok(c)) => Some(c),
                Ok(Err(e)) => break Err(anyhow::anyhow!("Screen capture: {e}")),
                Err(stopped) => break Err(stopped),
            };
        }
    };

    // Close the portal session before saying the cast is over, so that a
    // Second Screen's virtual monitor is gone, and its windows are back, by the
    // time the UI shows the cast as ended.
    if let Some(capture) = capture {
        capture.close().await;
    }

    // Every branch must end with a message having "ended", "failed", "stopped" or
    // "error". The UI uses that to know the cast is over. Without it the Stop
    // button never goes away.
    if settings.files_only {
        if let Err(e) = &result {
            info!(%e, "The files-only session did not finish");
        }
        status_callback(&files_final_status(&result, &control.file_send()));
        return;
    }
    // The reason is the last status, which the window and the command line
    // show to the person. Here it is only kept for the log, as the other two
    // protocols do: at "error" the command line printed it a second time.
    if let Err(e) = &result {
        if !e.to_string().contains("stopped by user") {
            info!(%e, "OpenPlay casting failed");
        }
    }
    status_callback(&cast_final_status(&result));
}

/// The final status line of a cast that was sent on its way.
const STATUS_RECEIVER_ENDED: &str = "The receiver ended the cast";

/// The final status line of a cast. Like every final line it contains
/// "ended", "failed" or "stopped".
///
/// A cast is over without an error only when the receiver sent `SessionEnd`
/// for it ([`SessionOutcome::Ended`]): somebody there pressed End, or the
/// receiver closed it. So that is what the line says.
fn cast_final_status(result: &anyhow::Result<()>) -> String {
    match result {
        Ok(()) => STATUS_RECEIVER_ENDED.to_string(),
        Err(e) if e.to_string().contains("stopped by user") => "Casting stopped".to_string(),
        Err(e) => format!("Casting failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cast the receiver ended says so, and is not told as a bare "ended".
    #[test]
    fn a_cast_the_receiver_ended_says_who_ended_it() {
        assert_eq!(cast_final_status(&Ok(())), "The receiver ended the cast");
        assert_eq!(
            cast_final_status(&Err(anyhow::anyhow!("Casting stopped by user"))),
            "Casting stopped"
        );
        assert_eq!(
            cast_final_status(&Err(anyhow::anyhow!("no way"))),
            "Casting failed: no way"
        );
        // Every final line has a word by which the window knows the cast is over.
        for result in [Ok(()), Err(anyhow::anyhow!("x"))] {
            let line = cast_final_status(&result).to_lowercase();
            assert!(
                ["ended", "failed", "stopped"]
                    .iter()
                    .any(|w| line.contains(w)),
                "{line}"
            );
        }
    }

    #[test]
    fn reconnecting_backs_off_but_never_gives_up() {
        let delays = [0, 1, 2, 3, 4, 1000, u32::MAX].map(|n| reconnect_delay(n).as_secs());
        assert_eq!(delays, [1, 2, 4, 8, 10, 10, 10]);
    }

    #[test]
    fn sound_only_gives_up_after_three_sessions_lost_before_any_sound() {
        let mut early = EarlyFailures::default();
        assert!(!early.record_early_loss());
        assert!(!early.record_early_loss());
        assert!(early.record_early_loss(), "the third one ends the cast");
    }

    #[test]
    fn a_session_with_sound_starts_the_count_again() {
        let mut early = EarlyFailures::default();
        early.record_early_loss();
        early.record_early_loss();
        early.reset();
        assert!(!early.record_early_loss());
        assert!(!early.record_early_loss());
        assert!(early.record_early_loss());
    }

    /// A reconnect is a new request: Allow again on the receiver, and the
    /// files again. A files-only session must end instead.
    #[test]
    fn a_files_only_session_does_not_reconnect() {
        let ends = || {
            [
                SessionOutcome::NotStarted("busy".into()),
                SessionOutcome::Lost("gone".into()),
                SessionOutcome::LostEarly("gone early".into()),
            ]
        };
        for end in ends() {
            let error = only_once(true, Ok(end)).expect_err("it would reconnect");
            assert!(["busy", "gone", "gone early"].contains(&error.to_string().as_str()));
        }
        // A cast is left as it is, and may reconnect.
        for end in ends() {
            assert!(only_once(false, Ok(end)).is_ok());
        }
        assert!(matches!(
            only_once(true, Ok(SessionOutcome::Ended)),
            Ok(SessionOutcome::Ended)
        ));
        let stopped = only_once(true, Err(anyhow::anyhow!("Casting stopped by user")));
        assert_eq!(stopped.unwrap_err().to_string(), "Casting stopped by user");
    }

    /// A person at the receiver must not press Allow and read out a code for
    /// files that are then refused here.
    #[tokio::test]
    async fn files_that_cannot_be_sent_never_reach_the_receiver() {
        let dir = tempfile::tempdir().unwrap();
        let deep = (0..40).fold(dir.path().join("top"), |path, _| path.join("d"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("file.txt"), b"x").unwrap();
        let receiver = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (chosen, why) in [
            (vec![dir.path().join("top")], "too many folders"),
            (vec![dir.path().join("gone.txt")], "could not be read"),
        ] {
            let control = CastControl::new(None);
            control.queue_files(chosen);
            let settings = CastSettings {
                bitrate_kbps: 6_000,
                framerate: 30,
                force_sw_encode: false,
                display_name: "Laptop".to_string(),
                share_audio: false,
                crop: openplay_pipeline::Crop::default(),
                max_height: None,
                second_screen: false,
                second_screen_size: None,
                sound_only: false,
                files_only: true,
            };
            let (said, lines) = std::sync::mpsc::channel();
            start_openplay_cast(
                OpenPlayTarget {
                    addrs: vec![receiver.local_addr().unwrap()],
                    fingerprint: None,
                },
                settings,
                tokio::runtime::Handle::current(),
                control,
                move |line| said.send(line.to_string()).unwrap(),
            )
            .await;
            let lines: Vec<String> = lines.iter().collect();
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].starts_with("Quick Send failed: "), "{lines:?}");
            assert!(lines[0].contains(why), "{lines:?}");
        }
        let knock =
            tokio::time::timeout(std::time::Duration::from_millis(200), receiver.accept()).await;
        assert!(knock.is_err(), "the receiver was contacted");
    }

    /// The UI takes the session as over only on one of its end words, and a
    /// files-only session never cast anything.
    #[test]
    fn the_last_line_of_a_files_only_session_says_what_became_of_the_files() {
        let sent = |files| FileSend::Sent { files };
        let declined = FileSend::NotSent("The files were declined on the receiver.".into());
        let lines = [
            files_final_status(&Ok(()), &sent(1)),
            files_final_status(&Ok(()), &sent(3)),
            files_final_status(&Ok(()), &declined),
            files_final_status(&Ok(()), &FileSend::Idle),
            files_final_status(&Err(anyhow::anyhow!("Casting stopped by user")), &sent(1)),
            files_final_status(&Err(anyhow::anyhow!("no route")), &FileSend::Preparing),
        ];
        assert_eq!(
            lines,
            [
                "Quick Send ended: 1 file sent",
                "Quick Send ended: 3 files sent",
                "Quick Send ended: The files were declined on the receiver.",
                "Quick Send ended",
                "Quick Send stopped",
                "Quick Send failed: no route",
            ]
        );
        for line in lines {
            let lower = line.to_lowercase();
            assert!(["ended", "failed", "stopped"]
                .iter()
                .any(|w| lower.contains(w)));
            assert!(!lower.contains("cast"), "{line}");
        }
    }

    #[tokio::test]
    async fn stop_interrupts_the_wait_before_a_reconnect() {
        let started = std::time::Instant::now();
        let long = std::time::Duration::from_secs(30);
        let control = CastControl::new(None);
        control.stop();
        assert!(!sleep_unless_stopped(long, &control).await);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// UI ends the cast on any status having one of these words.
    #[test]
    fn progress_messages_do_not_look_like_the_end_of_the_cast() {
        for status in [
            STATUS_CONNECTING,
            STATUS_AWAITING_CONSENT,
            STATUS_ENTER_CODE,
            STATUS_CHECKING_CODE,
            STATUS_STREAMING,
            STATUS_NO_PICTURE,
            STATUS_FILES_CONNECTED,
            STATUS_RECONNECTING,
        ] {
            for word in ["ended", "failed", "stopped", "error"] {
                assert!(!status.to_lowercase().contains(word), "{status:?}");
            }
        }
    }
}
