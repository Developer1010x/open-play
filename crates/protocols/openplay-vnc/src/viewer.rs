//! Connecting, and turning the engine's events into a [`Frame`].

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite};
use vnc::{PixelFormat, VncClient, VncConnector, VncEncoding, VncError, VncEvent, X11Event};

use crate::frame::{Frame, Region};

/// Longest server name this crate hands out, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// The engine refuses a server name (or reason string) longer than this many
/// bytes, and the connection fails. Not configurable. Pinned by a test.
pub const MAX_NAME_ENGINE_BYTES: usize = 4096;

/// Longest error text taken from the remote side.
const MAX_REMOTE_TEXT_CHARS: usize = 120;

/// How to authenticate.
///
/// Both choices are view-only. See the crate docs for why a password is weak.
#[derive(Clone, Default)]
pub enum Auth {
    /// Connect only if the server needs no password. The default.
    #[default]
    NoneOnly,
    /// The caller accepts VNC password authentication (DES, unencrypted) and
    /// supplies the password.
    VncPassword(String),
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::NoneOnly => f.write_str("Auth::NoneOnly"),
            Auth::VncPassword(_) => f.write_str("Auth::VncPassword(<redacted>)"),
        }
    }
}

/// Caps on what the server may make us allocate or process. The server is
/// untrusted. All values are proposals (design note, open decision 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Widest or tallest framebuffer, in pixels.
    pub max_dimension: u32,
    /// Largest `width * height`. The default is 4K UHD.
    pub max_pixels: u32,
    /// Most rectangles accepted in any one window of `rect_window`. `vnc-rs`
    /// does not report where one server update ends, so the cap is a rate, not a
    /// count per update. One update holds at most 65 535 rectangles on the wire.
    pub max_rects_per_window: u32,
    /// The window for `max_rects_per_window`.
    pub rect_window: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_dimension: 8192,
            max_pixels: 8_294_400,
            max_rects_per_window: 200_000,
            rect_window: Duration::from_secs(1),
        }
    }
}

/// Options for [`Viewer::connect`].
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub auth: Auth,
    pub limits: Limits,
}

/// Why a viewer stopped or could not start. Messages never contain pixels or
/// the password; text that came from the server is sanitised and cut short.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server asked for a VNC password and the caller has not opted in.
    #[error("the server needs a VNC password, which this connection did not allow")]
    AuthNotAllowed,
    /// The password was refused.
    #[error("the server refused the password: {0}")]
    AuthFailed(String),
    /// The server refused or broke the handshake, or sent data we reject.
    #[error("VNC protocol error: {0}")]
    Protocol(String),
    /// The framebuffer is empty or larger than [`Limits`] allow.
    #[error("the remote screen size is not acceptable")]
    BadSize,
    /// The server sent more rectangles than [`Limits::max_rects_per_window`].
    #[error("the server sent too many rectangles")]
    TooManyRectangles,
    /// A rectangle did not fit inside the framebuffer.
    #[error("the server sent a rectangle outside the screen")]
    BadRectangle,
    /// The connection ended, cleanly or in the middle of a message.
    #[error("the connection to the VNC server ended")]
    Closed,
}

/// What changed in one call of [`Viewer::next_update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    /// The smallest rectangle containing everything that changed.
    pub region: Region,
    /// `Frame::sequence` after the update.
    pub sequence: u64,
    /// The framebuffer size changed; the whole picture is new.
    pub resized: bool,
}

struct RectBudget {
    limit: u32,
    window: Duration,
    started: Instant,
    seen: u32,
}

impl RectBudget {
    fn take(&mut self) -> Result<(), Error> {
        let now = Instant::now();
        if now.duration_since(self.started) >= self.window {
            self.started = now;
            self.seen = 0;
        }
        self.seen = self.seen.saturating_add(1);
        if self.seen > self.limit {
            Err(Error::TooManyRectangles)
        } else {
            Ok(())
        }
    }
}

/// A connected, view-only VNC session.
pub struct Viewer {
    client: VncClient,
    name: String,
    frame: Frame,
    limits: Limits,
    budget: RectBudget,
    password_used: bool,
}

/// Hand-written: the frame holds screen contents.
impl fmt::Debug for Viewer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Viewer")
            .field("name", &self.name)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl Viewer {
    /// Runs the RFB handshake over `stream` and waits for the screen size.
    ///
    /// Must be called inside a tokio runtime: the engine spawns two tasks. The
    /// session ends when the `Viewer` is dropped or [`close`](Self::close)d.
    pub async fn connect<S>(stream: S, options: Options) -> Result<Viewer, Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
    {
        let Options { auth, limits } = options;
        let password = match auth {
            Auth::NoneOnly => None,
            Auth::VncPassword(p) => Some(p),
        };
        let refused = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(AtomicBool::new(false));
        let (refused_in, asked_in) = (Arc::clone(&refused), Arc::clone(&asked));

        // Called by the engine only when the server chose VNC Auth.
        let credentials = async move {
            match password {
                Some(p) => {
                    asked_in.store(true, Ordering::Relaxed);
                    Ok(p)
                }
                None => {
                    refused_in.store(true, Ordering::Relaxed);
                    Err(VncError::NoPassword)
                }
            }
        };

        let state = VncConnector::new(stream)
            .set_auth_method(credentials)
            .set_pixel_format(PixelFormat::rgba())
            .add_encoding(VncEncoding::CopyRect)
            .add_encoding(VncEncoding::Raw)
            .add_encoding(VncEncoding::DesktopSizePseudo)
            .allow_shared(true)
            .build()
            .map_err(|e| map_connect(e, &refused, &asked))?
            .try_start()
            .await
            .map_err(|e| map_connect(e, &refused, &asked))?;
        let client = state
            .finish()
            .map_err(|e| map_connect(e, &refused, &asked))?;

        let name = clean_remote_text(client.server_name(), MAX_NAME_CHARS);

        let mut viewer = Viewer {
            client,
            name,
            frame: Frame::black(1, 1),
            password_used: asked.load(Ordering::Relaxed),
            limits,
            budget: RectBudget {
                limit: limits.max_rects_per_window,
                window: limits.rect_window,
                started: Instant::now(),
                seen: 0,
            },
        };
        // The engine reports the size from ServerInit as its first event.
        match viewer.client.recv_event().await.map_err(map_run)? {
            VncEvent::SetResolution(s) => {
                let (w, h) = (u32::from(s.width), u32::from(s.height));
                viewer.check_size(w, h)?;
                viewer.frame = Frame::black(w, h);
            }
            _ => return Err(Error::Protocol("no screen size from the server".into())),
        }
        Ok(viewer)
    }

    /// The server's name, sanitised and at most [`MAX_NAME_CHARS`] long.
    pub fn server_name(&self) -> &str {
        &self.name
    }

    /// Whether the server chose VNC password login and the password was sent.
    /// `false` means the server let us in with no authentication at all, which
    /// a caller that wants to refuse that can check before it shows anything.
    pub fn password_used(&self) -> bool {
        self.password_used
    }

    /// The picture as of the last [`next_update`](Self::next_update).
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Waits until the server has changed the picture, applies everything that
    /// has arrived, asks for the next incremental update and returns what
    /// changed. Cancel-safe between calls.
    ///
    /// The engine does not say where one server update ends, so a very large
    /// update may be published in two steps. Each step is a consistent picture.
    pub async fn next_update(&mut self) -> Result<Update, Error> {
        let mut dirty: Option<Region> = None;
        let mut resized = false;
        let mut answered_request = false;

        let first = self.client.recv_event().await.map_err(map_run)?;
        let mut next = Some(first);
        while let Some(event) = next {
            match self.apply(event)? {
                Applied::Nothing => {}
                Applied::Pixels(r) => {
                    answered_request = true;
                    dirty = Some(dirty.map_or(r, |d| d.union(r)));
                }
                Applied::Resized(r) => {
                    answered_request = true;
                    resized = true;
                    dirty = Some(r);
                }
            }
            next = self.client.poll_event().await.map_err(map_run)?;
            // Nothing queued yet but nothing changed either (a bell, say): wait.
            if next.is_none() && dirty.is_none() {
                next = Some(self.client.recv_event().await.map_err(map_run)?);
            }
        }

        if answered_request {
            // Incremental. The engine sent the first, full request itself.
            self.client
                .input(X11Event::Refresh)
                .await
                .map_err(map_run)?;
        }
        let region = dirty.ok_or(Error::Closed)?;
        self.frame.sequence += 1;
        Ok(Update {
            region,
            sequence: self.frame.sequence,
            resized,
        })
    }

    /// Stops the engine and closes the stream.
    pub async fn close(&self) {
        let _ = self.client.close().await;
    }

    fn check_size(&self, w: u32, h: u32) -> Result<(), Error> {
        let l = &self.limits;
        let pixels = u64::from(w) * u64::from(h);
        if w == 0
            || h == 0
            || w > l.max_dimension
            || h > l.max_dimension
            || pixels > u64::from(l.max_pixels)
        {
            return Err(Error::BadSize);
        }
        Ok(())
    }

    fn apply(&mut self, event: VncEvent) -> Result<Applied, Error> {
        match event {
            VncEvent::SetResolution(s) => {
                let (w, h) = (u32::from(s.width), u32::from(s.height));
                self.check_size(w, h)?;
                if (w, h) == (self.frame.width, self.frame.height) {
                    return Ok(Applied::Nothing);
                }
                self.frame.resize(w, h);
                Ok(Applied::Resized(Region {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                }))
            }
            VncEvent::RawImage(rect, data) => {
                self.budget.take()?;
                let r = region(rect);
                self.frame.blit(r, &data)?;
                Ok(Applied::Pixels(r))
            }
            VncEvent::Copy(dst, src) => {
                self.budget.take()?;
                let d = region(dst);
                self.frame.copy(d, region(src))?;
                Ok(Applied::Pixels(d))
            }
            VncEvent::Error(message) => Err(Error::Protocol(clean_remote_text(
                &message,
                MAX_REMOTE_TEXT_CHARS,
            ))),
            // Clipboard text, bell, cursor, JPEG, layout announcements: none are
            // asked for, none are used. The server's clipboard is dropped here.
            _ => Ok(Applied::Nothing),
        }
    }
}

enum Applied {
    Nothing,
    Pixels(Region),
    Resized(Region),
}

fn region(r: vnc::Rect) -> Region {
    Region {
        x: u32::from(r.x),
        y: u32::from(r.y),
        width: u32::from(r.width),
        height: u32::from(r.height),
    }
}

/// Control, bidi and zero-width characters are removed, the rest is cut to
/// `max` characters. Same rule as the sender's `is_hidden_char`
/// (`openplay-sender/src/receiver_list.rs`), which this crate cannot depend on;
/// design note open decision 6 is to move it to `openplay-common`.
fn clean_remote_text(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| {
            !(c.is_control()
                || matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2028}' | '\u{2029}'
                        | '\u{2060}'..='\u{2064}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                ))
        })
        .take(max)
        .collect()
}

/// Errors while the session runs. A stream that ends, even in the middle of a
/// message, is `Closed`: the engine treats an early end of stream as a normal
/// disconnect and does not say which it was.
fn map_run(e: VncError) -> Error {
    match e {
        VncError::ClientNotRunning => Error::Closed,
        VncError::IoError(_) => Error::Closed,
        other => Error::Protocol(clean_remote_text(&other.to_string(), MAX_REMOTE_TEXT_CHARS)),
    }
}

/// Errors during the handshake.
fn map_connect(e: VncError, refused: &AtomicBool, asked: &AtomicBool) -> Error {
    if refused.load(Ordering::Relaxed) {
        return Error::AuthNotAllowed;
    }
    let text = clean_remote_text(&e.to_string(), MAX_REMOTE_TEXT_CHARS);
    match e {
        VncError::InvalidImageData => Error::BadSize,
        VncError::WrongPassword => Error::AuthFailed(text),
        // 3.8 servers refuse with a reason string. Reason, or a too-long name,
        // both come as `General`; only the first is an authentication failure.
        VncError::General(ref m) if m.contains("size limit") => {
            Error::Protocol("the server sent a name or message that is too long".into())
        }
        VncError::General(_) if asked.load(Ordering::Relaxed) => Error::AuthFailed(text),
        VncError::IoError(_) => Error::Closed,
        _ => Error::Protocol(text),
    }
}
