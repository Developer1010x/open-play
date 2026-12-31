//! Everything that starts a cast, one file for each way of casting.
//!
//! - `airplay`: send to an AirPlay receiver
//! - `airplay_audio`: send only the computer's sound to an AirPlay receiver (Linux)
//! - `miracast`: send to a Miracast sink (over the network, and Wi-Fi Direct on Linux)
//! - `openplay`: send to an OpenPlay receiver (Allow, a code, then WebRTC)
//! - `capture`: choosing the encoder and turning a capture into a pipeline config
//!
//! What every way of casting shares is here: [`CastSettings`] and the start of a
//! capture.

mod airplay;
mod airplay_audio;
pub(crate) mod capture;
mod miracast;
mod openplay;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use gstreamer_app as gst_app;
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use openplay_airplay::session::{AirPlaySession, SessionEvent as AirPlayEvent};
use openplay_capture::CaptureSession;
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, SessionKey, Side};
use openplay_miracast::session::{MiracastSession, SessionEvent as MiracastEvent};
use openplay_pipeline::{
    probe_best_encoder, system_audio_source, AirPlaySenderPipeline, CaptureConfig, Crop,
    DataOnlyPipeline, EncoderType, MiracastSenderPipeline, Role, SdpKind, SenderPipeline,
    SoundSenderPipeline, StreamCounters, WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{
    Capabilities, RejectReason, Resolution, SessionEndReason, SignalingMessage, MAX_WAIT_SECS,
};
use openplay_signaling::{SignalingClient, SignalingError};
use url::Url;

use crate::control::{CastControl, CastStats, FileSend};

use capture::{make_capture_config, select_encoder, sound_only_capture_config};

pub use airplay::start_airplay_cast;
pub use airplay_audio::{start_airplay_audio_cast, AirPlayAudioTarget};
pub use miracast::start_miracast_cast;
#[cfg(target_os = "linux")]
pub use miracast::start_miracast_p2p_cast;
pub(crate) use openplay::told_wait;
pub use openplay::{start_openplay_cast, CastRoute, OpenPlayTarget, ReachTarget};

/// Config values needed for an AirPlay cast. The UI fills it from `AppConfig`,
/// so we need not add a new function parameter for every new config field.
#[derive(Debug, Clone)]
pub struct CastSettings {
    pub bitrate_kbps: u32,
    pub framerate: u32,
    pub force_sw_encode: bool,
    /// Name of this sender, shown on the receiver.
    pub display_name: String,
    /// Send the computer's sound also. Only for OpenPlay.
    pub share_audio: bool,
    /// Edges to cut from the picture. Only for OpenPlay.
    pub crop: Crop,
    /// A taller picture is scaled down to this. Only for OpenPlay.
    pub max_height: Option<u32>,
    /// Show a new extra screen on the receiver instead of a copy of this one.
    /// Only for OpenPlay.
    pub second_screen: bool,
    /// Size of the new screen, for a Second Screen. `None` lets the desktop
    /// choose. Set it to the receiver's screen size, so the picture is shown
    /// there pixel for pixel instead of being scaled.
    pub second_screen_size: Option<(u32, u32)>,
    /// Send only the computer's sound: no screen capture, no video. Only for
    /// OpenPlay, and only on Linux. Use [`Self::effective`] before reading the
    /// video settings.
    pub sound_only: bool,
    /// Quick Send without a cast: no picture and no sound, only the files
    /// queued on the cast's `CastControl` (`queue_files`). Only for OpenPlay.
    /// The session is over when the files are sent, or are not going to be.
    pub files_only: bool,
}

impl CastSettings {
    /// The settings a cast really runs with. Sound Only needs the sound, and
    /// has no picture, so the video-only settings are ignored. A files-only
    /// session has neither.
    pub fn effective(mut self) -> Self {
        if self.files_only {
            self.sound_only = false;
        }
        if self.sound_only || self.files_only {
            self.share_audio = self.sound_only;
            self.crop = Crop::default();
            self.max_height = None;
            self.second_screen = false;
            self.second_screen_size = None;
        }
        self
    }

    /// The size to ask the virtual monitor for: only for a Second Screen, and
    /// only if a size was chosen.
    fn virtual_size(&self) -> Option<(u32, u32)> {
        self.second_screen
            .then_some(self.second_screen_size)
            .flatten()
    }
}

/// Starts capturing the screen, or a new virtual monitor for a second screen.
/// `second_screen_size` is the size picked for it, which a Mac makes its extra
/// display in (Linux sets the size later, through the pipeline).
async fn start_capture(
    second_screen: bool,
    second_screen_size: Option<(u32, u32)>,
) -> Result<CaptureSession, openplay_capture::CaptureError> {
    if second_screen {
        CaptureSession::start_second_screen(second_screen_size).await
    } else {
        CaptureSession::start().await
    }
}

/// How often a waiting cast looks at the Stop button.
const STOP_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Starts the screen capture for AirPlay and Miracast, or tells the user why it
/// could not. The `CaptureSession` must be kept alive for the whole cast.
async fn start_capture_or_report(
    framerate: u32,
    status_callback: &impl Fn(&str),
) -> Option<(CaptureSession, CaptureConfig)> {
    status_callback("Starting screen capture...");
    match start_capture(false, None).await {
        Ok(capture) => {
            let config = make_capture_config(&capture, framerate);
            Some((capture, config))
        }
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            None
        }
    }
}

/// Why a cast was stopped from this end, for the log: the time the person set
/// is up, or the person stopped it. Both set the same Stop flag.
fn why_stopped(control: &CastControl) -> &'static str {
    if control.is_expired() {
        "the time limit was reached"
    } else {
        "stopped by the user"
    }
}

/// Runs `fut` but gives up with an error containing "stopped" within 250 ms of
/// Stop. Without this, Stop did nothing while connecting or while no frames came.
async fn unless_stopped<T>(
    control: &CastControl,
    fut: impl std::future::Future<Output = T>,
) -> anyhow::Result<T> {
    tokio::pin!(fut);
    loop {
        if control.is_stopped() {
            anyhow::bail!("Casting stopped by user");
        }
        tokio::select! {
            out = &mut fut => return Ok(out),
            _ = tokio::time::sleep(STOP_POLL) => {}
        }
    }
}

/// The final status line of an AirPlay or Miracast cast. It always contains one
/// of "ended", "failed", "stopped" or "error". `Ok(Some(reason))` is a cast the
/// receiver ended mid-stream.
fn final_status(
    result: &Result<anyhow::Result<Option<String>>, tokio::task::JoinError>,
    stopped: bool,
) -> String {
    match result {
        // The user pressed Stop, so whatever the loop returned, that is why it ended.
        _ if stopped => "Casting stopped".to_string(),
        Ok(Ok(None)) => "Casting ended".to_string(),
        Ok(Ok(Some(reason))) => format!("Casting ended: {reason}"),
        Ok(Err(e)) => format!("Casting failed: {e}"),
        Err(e) if e.is_cancelled() => "Casting stopped".to_string(),
        Err(e) => format!("Casting error: {e}"),
    }
}

/// Sends [`final_status`] to the window.
fn report_result(
    result: Result<anyhow::Result<Option<String>>, tokio::task::JoinError>,
    control: &CastControl,
    status_callback: &impl Fn(&str),
) {
    match &result {
        Ok(Err(e)) => error!(%e, "Casting failed"),
        Err(e) if !e.is_cancelled() => error!(%e, "Casting task panicked"),
        _ => {}
    }
    status_callback(&final_status(&result, control.is_stopped()));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cast that reached its time limit is not logged as stopped by the user.
    #[test]
    fn the_log_tells_a_time_limit_from_a_stop() {
        let stopped = CastControl::new(None);
        stopped.stop();
        assert_eq!(why_stopped(&stopped), "stopped by the user");

        let limited = CastControl::new(Some(std::time::Duration::from_millis(20)));
        limited.mark_streaming();
        let by = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !limited.is_expired() && std::time::Instant::now() < by {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(why_stopped(&limited), "the time limit was reached");
    }

    #[test]
    fn only_a_second_screen_asks_for_a_screen_size() {
        let mut settings = CastSettings {
            bitrate_kbps: 6_000,
            framerate: 30,
            force_sw_encode: false,
            display_name: "test".to_string(),
            share_audio: false,
            crop: Crop::default(),
            max_height: None,
            second_screen: false,
            second_screen_size: Some((2560, 1440)),
            sound_only: false,
            files_only: false,
        };
        // A mirror has a real screen, whose size nobody may change.
        assert_eq!(settings.virtual_size(), None);
        settings.second_screen = true;
        assert_eq!(settings.virtual_size(), Some((2560, 1440)));
        settings.second_screen_size = None;
        assert_eq!(settings.virtual_size(), None);
    }

    #[test]
    fn sound_only_sends_sound_and_ignores_the_video_settings() {
        let settings = CastSettings {
            bitrate_kbps: 6_000,
            framerate: 30,
            force_sw_encode: false,
            display_name: "test".to_string(),
            share_audio: false,
            crop: Crop {
                left: 10,
                top: 0,
                right: 0,
                bottom: 0,
            },
            max_height: Some(720),
            second_screen: true,
            second_screen_size: Some((2560, 1440)),
            sound_only: true,
            files_only: false,
        };
        let effective = settings.clone().effective();
        assert!(effective.share_audio, "Sound Only must send the sound");
        assert!(effective.crop.is_none());
        assert_eq!(effective.max_height, None);
        assert_eq!(effective.virtual_size(), None);
        // Without Sound Only nothing changes.
        let mut plain = settings;
        plain.sound_only = false;
        let same = plain.clone().effective();
        assert!(!same.share_audio);
        assert_eq!(same.max_height, Some(720));

        // Files only: no sound and no picture, whatever else was set.
        let mut files = same;
        files.files_only = true;
        files.sound_only = true;
        files.share_audio = true;
        let files = files.effective();
        assert!(!files.share_audio && !files.sound_only);
        assert!(files.crop.is_none());
        assert_eq!(files.max_height, None);
        assert_eq!(files.virtual_size(), None);
    }

    #[test]
    fn the_final_status_says_why_it_ended() {
        let ok: Result<anyhow::Result<Option<String>>, _> = Ok(Ok(None));
        assert_eq!(final_status(&ok, false), "Casting ended");
        assert_eq!(final_status(&ok, true), "Casting stopped");
        let why: Result<anyhow::Result<Option<String>>, _> = Ok(Ok(Some("sink left".into())));
        assert_eq!(final_status(&why, false), "Casting ended: sink left");
        let err: Result<anyhow::Result<Option<String>>, _> = Ok(Err(anyhow::anyhow!("boom")));
        assert_eq!(final_status(&err, false), "Casting failed: boom");
        assert_eq!(final_status(&err, true), "Casting stopped");
    }

    #[tokio::test]
    async fn stop_is_noticed_while_waiting_for_something_which_never_comes() {
        let control = CastControl::new(None);
        let stopper = control.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            stopper.stop();
        });
        let started = std::time::Instant::now();
        let out = unless_stopped(&control, std::future::pending::<()>()).await;
        let err = out.expect_err("must give up on Stop");
        assert!(err.to_string().contains("stopped"));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[tokio::test]
    async fn a_ready_future_is_returned_when_not_stopped() {
        let control = CastControl::new(None);
        assert_eq!(unless_stopped(&control, async { 7 }).await.unwrap(), 7);
    }
}
