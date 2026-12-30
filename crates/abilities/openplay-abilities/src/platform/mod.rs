//! One small trait per OS service an ability needs.
//!
//! Each trait has a fake in [`fake`] for in-process tests. A real
//! implementation exists only where it is small and safe today:
//!
//! | Trait | Real implementation | Fake |
//! |---|---|---|
//! | [`UrlOpener`] | `SystemUrlOpener`: the XDG OpenURI portal on Linux (`PortalUrlOpener`), `/usr/bin/open` on macOS, `ShellExecuteExW` on Windows; none run on a real desktop yet | [`fake::FakeUrlOpener`] |
//! | [`Clipboard`] | none yet — Shared Clipboard job | [`fake::FakeClipboard`] |
//! | [`Notifier`] | none (Notice Sync uses `DesktopNotifications`: D-Bus on Linux, `osascript` on macOS, toasts on Windows) | [`fake::FakeNotifier`] |
//! | [`InputInjector`] | `PortalInputInjector` (Linux, XDG RemoteDesktop portal); `SystemInputInjector` (macOS, `CGEventPost`; Windows, `SendInput`) | [`fake::FakeInputInjector`] |
//! | [`InputCapture`] | none yet — Shared Keyboard and Mouse job | [`fake::FakeInputCapture`] |
//! | [`VirtualDisplay`] | none yet — Second Screen job | [`fake::FakeVirtualDisplay`] |
//!
//! The traits without a real implementation may change shape when that
//! implementation is written; the fake is what keeps them honest until then.
//! The macOS and Windows code is `DesktopNotifications` (`macos.rs`, run by
//! hand on one Mac; `windows.rs`, never run on Windows by a person) and
//! `SystemInputInjector` for touch control, which has moved the pointer of
//! one Mac from a tablet (29 December 2026) and has run on no Windows computer: what it posts is decided in `input_map.rs`, whose tests
//! run everywhere.
//!
//! **Privacy:** the payload types ([`InputEvent`], [`Notice`]) have a `Debug`
//! that prints no content, so a stray `{:?}` cannot put a keystroke or a
//! notification in a log. [`ServiceError`] never carries a payload either.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use thiserror::Error;
use url::Url;

use crate::PickUpLink;

pub mod fake;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod input_map;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
pub use linux::{
    is_v4l2loopback, loopback_devices, DesktopNotifications, PortalInputInjector, PortalUrlOpener,
    PortalUrlOpener as SystemUrlOpener,
};
#[cfg(target_os = "macos")]
pub use macos::{
    accessibility_allowed, DesktopNotifications, SystemInputInjector, SystemUrlOpener,
};
#[cfg(target_os = "windows")]
pub use windows::{DesktopNotifications, SystemInputInjector, SystemUrlOpener};

/// Why an OS service did not do what was asked. Never holds the payload.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ServiceError {
    /// The system or the person at it said no (for example, closed the
    /// portal's dialog).
    #[error("the system refused the request")]
    Refused,
    /// The system did not answer in time.
    #[error("the system did not answer in time")]
    TimedOut,
    /// OpenPlay refuses this input before it reaches the system.
    #[error("not allowed: {0}")]
    NotAllowed(&'static str),
    /// The service failed. The text comes from the system, not the payload.
    #[error("system service failed: {0}")]
    Failed(String),
}

/// Opens a link on this device (Pick Up).
pub trait UrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

/// This system has no way to open a link: it says so each time.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemUrlOpener;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl UrlOpener for SystemUrlOpener {
    fn open_url(&self, _url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        async {
            Err(ServiceError::NotAllowed(
                "OpenPlay cannot open links on this system",
            ))
        }
    }
}

/// How an app opens a link after a person pressed Open. The link type says
/// that it was checked.
pub type OpenLink = Arc<
    dyn Fn(PickUpLink) -> Pin<Box<dyn Future<Output = Result<(), ServiceError>> + Send>>
        + Send
        + Sync,
>;

/// [`OpenLink`] through `opener`: `SystemUrlOpener`, or a fake in a test.
pub fn open_link_with<O>(opener: Arc<O>) -> OpenLink
where
    O: UrlOpener + Send + Sync + 'static,
{
    Arc::new(move |link| {
        let opener = Arc::clone(&opener);
        Box::pin(async move { opener.open_url(link.url()).await })
    })
}

/// What to tell the person after [`OpenLink`]. Never the link.
pub fn opened_text(result: &Result<(), ServiceError>) -> String {
    match result {
        Ok(()) => "The link was handed to the browser.".to_string(),
        Err(ServiceError::Refused) => "The link was not opened: the system said no.".to_string(),
        Err(ServiceError::TimedOut) => {
            "The link was not opened: the system did not answer.".to_string()
        }
        Err(ServiceError::NotAllowed(why)) => format!("The link was not opened: {why}."),
        Err(ServiceError::Failed(why)) => format!("The link was not opened: {why}."),
    }
}

/// Reads and writes the clipboard text (Shared Clipboard).
pub trait Clipboard {
    fn read_text(&self) -> impl Future<Output = Result<Option<String>, ServiceError>> + Send;
    fn write_text(&self, text: &str) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

/// Shows a notification from the other device (Notice Sync).
pub trait Notifier {
    fn notify(&self, notice: &Notice) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

/// Plays keyboard and mouse events into this desktop (Shared Keyboard and
/// Mouse, Remote View).
pub trait InputInjector {
    fn inject(&self, event: InputEvent) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

/// Takes keyboard and mouse events from this desktop to send to the other
/// device. `Ok(None)` means capture has ended (released by the person or the
/// system).
pub trait InputCapture {
    fn next_event(
        &mut self,
    ) -> impl Future<Output = Result<Option<InputEvent>, ServiceError>> + Send;
}

/// Adds a screen to this desktop that only the other device shows (Second
/// Screen).
pub trait VirtualDisplay {
    fn create(
        &mut self,
        width: u32,
        height: u32,
    ) -> impl Future<Output = Result<DisplayId, ServiceError>> + Send;
    fn remove(&mut self, id: DisplayId) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

/// Names a display made by a [`VirtualDisplay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayId(pub u64);

/// A notification to show.
#[derive(Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

impl fmt::Debug for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Notice { .. }")
    }
}

/// One keyboard or mouse event. Key codes are Linux evdev codes.
#[derive(Clone, Copy, PartialEq)]
pub enum InputEvent {
    Key { code: u32, pressed: bool },
    PointerMotion { dx: f64, dy: f64 },
    Button { code: u32, pressed: bool },
    Scroll { dx: f64, dy: f64 },
}

impl fmt::Debug for InputEvent {
    /// The kind only: which key was pressed is a keystroke.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InputEvent::Key { .. } => "Key { .. }",
            InputEvent::PointerMotion { .. } => "PointerMotion { .. }",
            InputEvent::Button { .. } => "Button { .. }",
            InputEvent::Scroll { .. } => "Scroll { .. }",
        })
    }
}

/// The only links another device may open here: what [`crate::validate_link`]
/// accepts (`http`/`https`, a host, no user name, no hidden characters). A
/// `file:`, `javascript:` or custom-scheme link could read local files or start
/// a program, so it is refused before any opener sees it.
pub fn check_link_url(url: &Url) -> Result<(), ServiceError> {
    crate::validate_link(url.as_str())
        .map(|_| ())
        .map_err(|e| ServiceError::NotAllowed(e.reason()))
}
