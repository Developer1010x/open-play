//! Linux capture session: asks the XDG Desktop Portal for a screencast and hands out
//! the PipeWire file descriptor and node ID of what the person chose to share.
// Linux only. Screen capture using XDG Desktop Portal + PipeWire.

use crate::restore_token;
use crate::CaptureError;
use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
use ashpd::desktop::Session;
use std::future::Future;
use std::os::unix::io::{AsRawFd, OwnedFd, RawFd};
use std::time::Duration;
use tracing::{debug, info, warn};

/// Limit for every portal call except `start`.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Limit for `start` when a picker dialog is expected and a person must choose.
const PICKER_TIMEOUT: Duration = Duration::from_secs(120);

/// Why one portal call did not give an answer.
#[derive(Debug)]
enum Attempt {
    TimedOut,
    /// `start` ran out of its long wait for a person to choose a screen.
    PickerTimedOut,
    NoScreens,
    Portal(ashpd::Error),
}

impl Attempt {
    fn into_error(self, what: &str) -> CaptureError {
        match self {
            // A typed match: the text of the error is not a contract.
            Attempt::Portal(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => {
                CaptureError::Cancelled
            }
            Attempt::Portal(e) => CaptureError::Portal(format!("{what}: {e}")),
            Attempt::PickerTimedOut => CaptureError::Portal(
                "No screen was chosen within 2 minutes. The picker may be hidden behind other windows."
                    .to_string(),
            ),
            Attempt::NoScreens => CaptureError::NoScreens,
            Attempt::TimedOut => {
                CaptureError::Portal("The desktop did not answer the screen-share request".to_string())
            }
        }
    }
}

/// Runs one portal call with a time limit. Without it, a compositor that waits
/// for a dialog nobody can see leaves `start()` hanging for ever.
async fn within<T>(
    limit: Duration,
    call: impl Future<Output = Result<T, ashpd::Error>>,
) -> Result<T, Attempt> {
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(Attempt::Portal(e)),
        Err(_) => Err(Attempt::TimedOut),
    }
}

/// Picks the best cursor mode this portal offers: drawn into the picture, else
/// metadata, else none. Asking for an unsupported mode fails the request.
fn pick_cursor_mode(available: ashpd::enumflags2::BitFlags<CursorMode>) -> CursorMode {
    if available.contains(CursorMode::Embedded) {
        CursorMode::Embedded
    } else if available.contains(CursorMode::Metadata) {
        CursorMode::Metadata
    } else {
        CursorMode::Hidden
    }
}

/// Type of display session that was detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    Wayland,
    X11,
    Unknown,
}

/// Details of one source captured through the portal.
#[derive(Debug, Clone)]
pub struct CaptureSource {
    /// PipeWire node ID for this source.
    pub node_id: u32,
    /// Width in pixels (if known).
    pub width: Option<u32>,
    /// Height in pixels (if known).
    pub height: Option<u32>,
}

/// Handles a screen capture session through the portal.
///
/// Wraps the ashpd `Screencast` portal and gives the PipeWire fd and node IDs
/// needed by GStreamer's `pipewiresrc` element.
///
/// Keep it alive for as long as a pipeline uses the fd: dropping it closes both
/// the fd and the portal session (which also ends the compositor's
/// screen-sharing indicator).
pub struct CaptureSession {
    /// PipeWire fd for GStreamer's pipewiresrc. Owned, so it is closed on drop.
    pw_fd: OwnedFd,
    /// Kept so that Drop can close the portal session.
    session: Option<Session<'static, Screencast<'static>>>,
    /// The captured sources (screens/windows).
    sources: Vec<CaptureSource>,
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        // Best effort. Without a runtime the session ends anyway when our D-Bus
        // connection goes away.
        if let (Some(session), Ok(handle)) =
            (self.session.take(), tokio::runtime::Handle::try_current())
        {
            handle.spawn(async move {
                let _ = within(CALL_TIMEOUT, session.close()).await;
            });
        }
    }
}

impl CaptureSession {
    /// Starts a new screen capture session through the XDG Desktop Portal.
    ///
    /// The first time, the compositor shows its screen-selection dialog and
    /// the user must give permission. We ask the portal to remember the choice
    /// and keep the returned token in the data directory (see
    /// `restore_token.rs`). Later sessions pass it back and start without the
    /// dialog, till the user revokes it or asks for the picker again using
    /// [`crate::forget_screen_choice`].
    ///
    /// Returns a `CaptureSession` with the PipeWire fd and source details.
    pub async fn start() -> Result<Self, CaptureError> {
        Self::start_for(false).await
    }

    /// Asks the desktop for a new, empty monitor and captures that, so the
    /// receiver shows an extra screen rather than a copy of this one.
    ///
    /// Only some desktops can do this (GNOME can). Where the portal does not
    /// offer a virtual monitor this fails with [`CaptureError::Portal`] and
    /// nothing is captured. The choice is not remembered between runs.
    ///
    /// `_size` is not used here: a portal's virtual monitor takes the size
    /// its PipeWire consumer asks for (`CaptureConfig::virtual_size` in
    /// `openplay-pipeline`). macOS needs it to make the display.
    pub async fn start_second_screen(_size: Option<(u32, u32)>) -> Result<Self, CaptureError> {
        Self::start_for(true).await
    }

    async fn start_for(second_screen: bool) -> Result<Self, CaptureError> {
        let mut remembered = if second_screen {
            None
        } else {
            restore_token::load()
        };
        info!(
            remembered_screen = remembered.is_some(),
            second_screen, "Starting portal screen capture session"
        );

        let proxy = within(CALL_TIMEOUT, Screencast::new())
            .await
            .map_err(|e| e.into_error("Failed to create screencast proxy"))?;

        loop {
            let session = within(CALL_TIMEOUT, proxy.create_session())
                .await
                .map_err(|e| e.into_error("Failed to create session"))?;

            match Self::run(&proxy, &session, second_screen, remembered.as_deref()).await {
                Ok((pw_fd, sources)) => {
                    return Ok(Self {
                        pw_fd,
                        session: Some(session),
                        sources,
                    })
                }
                Err(e) => {
                    // Do not leave a half-made session (and its dialog) behind.
                    let _ = within(CALL_TIMEOUT, session.close()).await;
                    match e {
                        // A stale token can make GNOME wait for a dialog nobody
                        // sees. Forget it and ask once more, so a fresh picker
                        // shows.
                        Attempt::TimedOut if remembered.is_some() => {
                            warn!("Remembered screen choice got no answer; forgetting it and asking again");
                            let _ = restore_token::clear();
                            remembered = None;
                        }
                        e => return Err(e.into_error("Failed to start session")),
                    }
                }
            }
        }
    }

    /// One try, on an open `session`.
    async fn run(
        proxy: &Screencast<'static>,
        session: &Session<'static, Screencast<'static>>,
        second_screen: bool,
        remembered: Option<&str>,
    ) -> Result<(OwnedFd, Vec<CaptureSource>), Attempt> {
        // Old portals can capture only full screens, and the request fails if
        // we ask them for a window. So ask only for what this desktop has.
        let wanted = if second_screen {
            SourceType::Virtual.into()
        } else {
            SourceType::Monitor | SourceType::Window
        };
        let mut types = within(CALL_TIMEOUT, proxy.available_source_types())
            .await
            .map_or(wanted, |available| available & wanted);
        if types.is_empty() {
            if second_screen {
                return Err(Attempt::Portal(ashpd::Error::Portal(
                    ashpd::PortalError::Failed("This desktop cannot make a second screen".into()),
                )));
            }
            types = SourceType::Monitor.into();
        }

        // Asking for a cursor mode the portal lacks fails the request.
        let cursor = within(CALL_TIMEOUT, proxy.available_cursor_modes())
            .await
            .map_or(CursorMode::Embedded, pick_cursor_mode);

        within(
            CALL_TIMEOUT,
            proxy.select_sources(
                session,
                cursor,
                types,
                false,
                remembered,
                ashpd::desktop::PersistMode::ExplicitlyRevoked,
            ),
        )
        .await?;

        // With a token no dialog should show, so a short wait is enough; a
        // person choosing a screen needs much longer.
        let limit = if remembered.is_some() {
            CALL_TIMEOUT
        } else {
            PICKER_TIMEOUT
        };
        let response = within(limit, proxy.start(session, None))
            .await
            .map_err(|e| match e {
                Attempt::TimedOut if limit == PICKER_TIMEOUT => Attempt::PickerTimedOut,
                e => e,
            })?
            .response()
            .map_err(Attempt::Portal)?;

        // Save the token the portal wants back next time. A backend which does
        // not persist gives no token. In that case delete any old one, so that
        // `remembered_screen` in the log stays correct.
        match response.restore_token().filter(|_| !second_screen) {
            Some(token) => {
                if let Err(e) = restore_token::save(token) {
                    warn!(%e, "Could not remember the screen choice; the picker will show again next time");
                }
            }
            None if second_screen => {}
            None => match restore_token::clear() {
                Ok(true) => debug!("Portal returned no restore token; forgot the stale one"),
                Ok(false) => {}
                Err(e) => warn!(%e, "Could not remove a stale restore token"),
            },
        }

        let streams = response.streams();
        if streams.is_empty() {
            return Err(Attempt::NoScreens);
        }

        let sources: Vec<CaptureSource> = streams
            .iter()
            .map(|stream: &ashpd::desktop::screencast::Stream| {
                let (width, height) = stream
                    .size()
                    .map(|s| (Some(s.0 as u32), Some(s.1 as u32)))
                    .unwrap_or((None, None));
                CaptureSource {
                    node_id: stream.pipe_wire_node_id(),
                    width,
                    height,
                }
            })
            .collect();

        debug!(sources = ?sources, "Portal returned capture sources");

        let pw_fd = within(CALL_TIMEOUT, proxy.open_pipe_wire_remote(session)).await?;

        info!(
            num_sources = sources.len(),
            node_id = sources[0].node_id,
            "Screen capture session started"
        );
        Ok((pw_fd, sources))
    }

    /// Ends the portal session now and waits for the desktop to answer, so a
    /// Second Screen's virtual monitor is gone (and its windows are back on a
    /// real screen) by the time this returns. Dropping the session also closes
    /// it, but only in a task spawned on the runtime, which nobody waits for.
    pub async fn close(mut self) {
        if let Some(session) = self.session.take() {
            match within(CALL_TIMEOUT, session.close()).await {
                Ok(()) => info!("Screen capture session closed"),
                Err(e) => warn!(error = ?e, "Could not close the screen capture session"),
            }
        }
    }

    /// PipeWire fd to be used with GStreamer's `pipewiresrc`. Valid while this
    /// `CaptureSession` lives.
    pub fn pipewire_fd(&self) -> RawFd {
        self.pw_fd.as_raw_fd()
    }

    /// The first (primary) capture source.
    pub fn primary_source(&self) -> Option<&CaptureSource> {
        self.sources.first()
    }

    /// All the capture sources.
    pub fn sources(&self) -> &[CaptureSource] {
        &self.sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_call_that_never_answers_times_out() {
        let r = within(
            Duration::from_millis(20),
            std::future::pending::<Result<(), ashpd::Error>>(),
        )
        .await;
        assert!(matches!(r, Err(Attempt::TimedOut)));
    }

    #[test]
    fn timeouts_have_distinct_messages() {
        let quick = format!("{}", Attempt::TimedOut.into_error("x"));
        let picker = format!("{}", Attempt::PickerTimedOut.into_error("x"));
        assert!(quick.contains("did not answer"), "{quick}");
        assert!(picker.contains("2 minutes"), "{picker}");
    }

    #[test]
    fn a_cancelled_response_is_cancelled() {
        let e = Attempt::Portal(ashpd::Error::Response(
            ashpd::desktop::ResponseError::Cancelled,
        ));
        assert!(matches!(e.into_error("x"), CaptureError::Cancelled));
    }

    #[test]
    fn cursor_mode_falls_back() {
        use ashpd::enumflags2::BitFlags;
        assert_eq!(
            pick_cursor_mode(CursorMode::Embedded | CursorMode::Metadata),
            CursorMode::Embedded
        );
        assert_eq!(
            pick_cursor_mode(BitFlags::from(CursorMode::Metadata)),
            CursorMode::Metadata
        );
        assert_eq!(pick_cursor_mode(BitFlags::empty()), CursorMode::Hidden);
    }
}
