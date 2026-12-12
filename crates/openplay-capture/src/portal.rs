// Linux only. Screen capture using XDG Desktop Portal + PipeWire.

use crate::restore_token;
use crate::CaptureError;
use tracing::{debug, info, warn};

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
pub struct CaptureSession {
    /// PipeWire fd (raw) for GStreamer's pipewiresrc.
    pw_fd: std::os::unix::io::RawFd,
    /// The captured sources (screens/windows).
    sources: Vec<CaptureSource>,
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
    pub async fn start_second_screen() -> Result<Self, CaptureError> {
        Self::start_for(true).await
    }

    async fn start_for(second_screen: bool) -> Result<Self, CaptureError> {
        let remembered = if second_screen {
            None
        } else {
            restore_token::load()
        };
        info!(
            remembered_screen = remembered.is_some(),
            second_screen, "Starting portal screen capture session"
        );

        let proxy = ashpd::desktop::screencast::Screencast::new()
            .await
            .map_err(|e| CaptureError::Portal(format!("Failed to create screencast proxy: {e}")))?;

        let session = proxy
            .create_session()
            .await
            .map_err(|e| CaptureError::Portal(format!("Failed to create session: {e}")))?;

        // Old portals can capture only full screens, and the request fails if
        // we ask them for a window. So ask only for what this desktop has.
        let wanted = if second_screen {
            ashpd::desktop::screencast::SourceType::Virtual.into()
        } else {
            ashpd::desktop::screencast::SourceType::Monitor
                | ashpd::desktop::screencast::SourceType::Window
        };
        let mut types = proxy
            .available_source_types()
            .await
            .map_or_else(|_| wanted, |available| available & wanted);
        if types.is_empty() {
            if second_screen {
                return Err(CaptureError::Portal(
                    "This desktop cannot make a second screen".to_string(),
                ));
            }
            types = ashpd::desktop::screencast::SourceType::Monitor.into();
        }

        proxy
            .select_sources(
                &session,
                ashpd::desktop::screencast::CursorMode::Embedded,
                types,
                false,
                remembered.as_deref(),
                ashpd::desktop::PersistMode::ExplicitlyRevoked,
            )
            .await
            .map_err(|e| CaptureError::Portal(format!("Failed to select sources: {e}")))?;

        let response = proxy
            .start(&session, None)
            .await
            .map_err(|e| {
                if e.to_string().contains("Cancelled") {
                    CaptureError::Cancelled
                } else {
                    CaptureError::Portal(format!("Failed to start session: {e}"))
                }
            })?
            .response()
            .map_err(|e| CaptureError::Portal(format!("Failed to get start response: {e}")))?;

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
            return Err(CaptureError::NoScreens);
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

        let pw_fd = proxy
            .open_pipe_wire_remote(&session)
            .await
            .map_err(|e| CaptureError::Portal(format!("Failed to open PipeWire remote: {e}")))?;

        use std::os::unix::io::IntoRawFd;
        let raw_fd = pw_fd.into_raw_fd();

        info!(
            num_sources = sources.len(),
            node_id = sources[0].node_id,
            "Screen capture session started"
        );

        Ok(Self {
            pw_fd: raw_fd,
            sources,
        })
    }

    /// PipeWire fd to be used with GStreamer's `pipewiresrc`.
    pub fn pipewire_fd(&self) -> std::os::unix::io::RawFd {
        self.pw_fd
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
