//! Linux implementations: XDG desktop portals, the desktop's notification
//! service on D-Bus, and sysfs.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use ashpd::desktop::open_uri::OpenFileRequest;
use ashpd::desktop::remote_desktop::{DeviceType, KeyState, RemoteDesktop};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use ashpd::zbus;
use url::Url;

use super::{check_link_url, InputEvent, InputInjector, ServiceError, UrlOpener};
use crate::camera_link::DevicePath;

/// The portal may show a chooser; nobody waits for it for ever.
const PORTAL_TIMEOUT: Duration = Duration::from_secs(120);

/// Opens `http`/`https` links with the XDG OpenURI portal, which hands them to
/// the person's default browser. Must be called inside a tokio runtime.
///
/// Tier 3 (a real desktop) has not been run for this.
#[derive(Debug, Default, Clone, Copy)]
pub struct PortalUrlOpener;

impl UrlOpener for PortalUrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let url = url.clone();
        async move {
            check_link_url(&url)?;
            let request =
                tokio::time::timeout(PORTAL_TIMEOUT, OpenFileRequest::default().send_uri(&url))
                    .await
                    .map_err(|_| ServiceError::TimedOut)?
                    .map_err(portal_error)?;
            request.response().map_err(portal_error)
        }
    }
}

/// A typed match: the text of the error is not a contract. The portal's own
/// error text is dropped, because a portal may quote the link back in it.
fn portal_error(e: ashpd::Error) -> ServiceError {
    match e {
        ashpd::Error::Response(ResponseError::Cancelled) => ServiceError::Refused,
        ashpd::Error::PortalNotFound(_) => {
            ServiceError::Failed("this desktop has no OpenURI portal".to_string())
        }
        _ => ServiceError::Failed("the OpenURI portal did not open it".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Touch control (#199): input through the XDG RemoteDesktop portal.

/// Plays keyboard and mouse events into this desktop through the XDG
/// RemoteDesktop portal. [`start`](Self::start) shows the portal's own
/// dialog, where the person at this computer picks Share or Cancel; nothing
/// is played before they do. Closing the portal session (or dropping it)
/// removes the virtual devices, which lets go of anything held.
///
/// Tier 3 (a real desktop, a real dialog) has not been run for this.
pub struct PortalInputInjector {
    proxy: RemoteDesktop<'static>,
    session: Session<'static, RemoteDesktop<'static>>,
}

impl std::fmt::Debug for PortalInputInjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PortalInputInjector { .. }")
    }
}

impl PortalInputInjector {
    /// Opens a RemoteDesktop session for a keyboard and a pointer, never
    /// remembered (`PersistMode::DoNot`), and waits for the portal's answer.
    /// The wait has a limit that only refuses ([`PORTAL_TIMEOUT`]).
    pub async fn start() -> Result<Self, ServiceError> {
        tokio::time::timeout(PORTAL_TIMEOUT, Self::start_inner())
            .await
            .map_err(|_| ServiceError::TimedOut)?
    }

    async fn start_inner() -> Result<Self, ServiceError> {
        let proxy = RemoteDesktop::new().await.map_err(input_portal_error)?;
        let session = proxy.create_session().await.map_err(input_portal_error)?;
        proxy
            .select_devices(
                &session,
                DeviceType::Keyboard | DeviceType::Pointer,
                None,
                PersistMode::DoNot,
            )
            .await
            .map_err(input_portal_error)?
            .response()
            .map_err(input_portal_error)?;
        let selected = proxy
            .start(&session, None)
            .await
            .map_err(input_portal_error)?
            .response()
            .map_err(input_portal_error)?;
        let devices = selected.devices();
        if !(devices.contains(DeviceType::Keyboard) && devices.contains(DeviceType::Pointer)) {
            // The person shared less than both: nothing half-works.
            let _ = session.close().await;
            return Err(ServiceError::Refused);
        }
        Ok(Self { proxy, session })
    }

    /// Ends the portal session. Safe to call more than once.
    pub async fn close(&self) {
        let _ = self.session.close().await;
    }
}

fn key_state(pressed: bool) -> KeyState {
    if pressed {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

impl InputInjector for PortalInputInjector {
    async fn inject(&self, event: InputEvent) -> Result<(), ServiceError> {
        let played = match event {
            // Codes are Linux evdev codes on both sides of this call.
            InputEvent::Key { code, pressed } => {
                let code = i32::try_from(code).map_err(|_| ServiceError::NotAllowed("code"))?;
                self.proxy
                    .notify_keyboard_keycode(&self.session, code, key_state(pressed))
                    .await
            }
            InputEvent::Button { code, pressed } => {
                let code = i32::try_from(code).map_err(|_| ServiceError::NotAllowed("code"))?;
                self.proxy
                    .notify_pointer_button(&self.session, code, key_state(pressed))
                    .await
            }
            InputEvent::PointerMotion { dx, dy } => {
                self.proxy
                    .notify_pointer_motion(&self.session, dx, dy)
                    .await
            }
            // Smooth scrolling in pixels; the host's own settings decide
            // which way the page moves.
            InputEvent::Scroll { dx, dy } => {
                if dx == 0.0 && dy == 0.0 {
                    return Ok(());
                }
                self.proxy
                    .notify_pointer_axis(&self.session, dx, dy, true)
                    .await
            }
        };
        played.map_err(input_portal_error)
    }
}

/// The portal's error text is dropped: it is not a contract, and it is not
/// needed to tell the person what happened.
fn input_portal_error(e: ashpd::Error) -> ServiceError {
    match e {
        ashpd::Error::Response(ResponseError::Cancelled) => ServiceError::Refused,
        ashpd::Error::PortalNotFound(_) => {
            ServiceError::Failed("this desktop has no RemoteDesktop portal".to_string())
        }
        _ => ServiceError::Failed("the RemoteDesktop portal failed".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Notice Sync (#198): desktop notifications over D-Bus.

const NOTIFICATIONS_NAME: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// Shows and closes notifications with the desktop's
/// `org.freedesktop.Notifications` service, on the session bus. The text is
/// handed to the service and nowhere else: nothing here logs it.
///
/// Tier 3 (a real desktop) has not been run for this.
#[derive(Clone)]
pub struct DesktopNotifications {
    connection: zbus::Connection,
}

impl std::fmt::Debug for DesktopNotifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopNotifications { .. }")
    }
}

/// The hints of every notice: `transient`, so the desktop shows it and does
/// not keep the phone's text in its notification history.
fn notify_hints() -> std::collections::HashMap<&'static str, zbus::zvariant::Value<'static>> {
    std::collections::HashMap::from([("transient", zbus::zvariant::Value::from(true))])
}

impl DesktopNotifications {
    /// Connects to the session bus.
    pub async fn connect() -> Result<Self, ServiceError> {
        zbus::Connection::session()
            .await
            .map(|connection| Self { connection })
            .map_err(|_| ServiceError::Failed("no session bus".to_string()))
    }

    /// Shows `summary` and `body` under `app_name`, replacing the
    /// notification `replaces` (0 for none). Returns the desktop's id for it.
    pub async fn show(
        &self,
        app_name: &str,
        replaces: u32,
        summary: &str,
        body: &str,
    ) -> Result<u32, ServiceError> {
        let actions: Vec<&str> = Vec::new();
        let hints = notify_hints();
        // -1: the desktop's own time on screen.
        let reply = self
            .connection
            .call_method(
                Some(NOTIFICATIONS_NAME),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS_NAME),
                "Notify",
                &(app_name, replaces, "", summary, body, actions, hints, -1i32),
            )
            .await
            .map_err(|_| ServiceError::Failed("the notification service failed".to_string()))?;
        reply
            .body()
            .deserialize::<u32>()
            .map_err(|_| ServiceError::Failed("the notification service failed".to_string()))
    }

    /// Takes the notification `id` down. One that is already gone is fine.
    pub async fn close(&self, id: u32) -> Result<(), ServiceError> {
        self.connection
            .call_method(
                Some(NOTIFICATIONS_NAME),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS_NAME),
                "CloseNotification",
                &(id,),
            )
            .await
            .map(|_| ())
            .map_err(|_| ServiceError::Failed("the notification service failed".to_string()))
    }
}

// ---------------------------------------------------------------------------
// Camera Link (#191): which `/dev/video<N>` is a v4l2loopback device.

/// Where sysfs lists video devices.
const SYS_VIDEO: &str = "/sys/class/video4linux";

/// The v4l2loopback devices that exist now, lowest number first. Nothing is
/// created or loaded: a person who wants Camera Link loads the module
/// themselves.
pub fn loopback_devices() -> Vec<DevicePath> {
    let mut found: Vec<(u16, DevicePath)> = std::fs::read_dir(SYS_VIDEO)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name.strip_prefix("video")?.parse::<u16>().ok()?;
            let path = DevicePath::parse(&format!("/dev/{name}")).ok()?;
            is_v4l2loopback(&path).then_some((number, path))
        })
        .collect();
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, p)| p).collect()
}

/// Whether `path` is a v4l2loopback device: its sysfs entry says so, and the
/// node in `/dev` is that very device (a character device, not a symlink, with
/// the same major and minor number).
pub fn is_v4l2loopback(path: &DevicePath) -> bool {
    let Some(name) = path.as_str().strip_prefix("/dev/") else {
        return false;
    };
    let sys = Path::new(SYS_VIDEO).join(name);
    sysfs_says_loopback(&sys) && node_matches(Path::new(path.as_str()), &sys)
}

/// v4l2loopback devices have no hardware behind them (they sit under
/// `/sys/devices/virtual/`) and carry the module's own attributes
/// `max_openers` and `buffers`, which no real camera driver has.
pub(crate) fn sysfs_says_loopback(sys: &Path) -> bool {
    let Ok(real) = std::fs::canonicalize(sys) else {
        return false;
    };
    real.starts_with("/sys/devices/virtual/video4linux")
        && sys.join("max_openers").is_file()
        && sys.join("buffers").is_file()
}

fn node_matches(node: &Path, sys: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(node) else {
        return false;
    };
    if !meta.file_type().is_char_device() {
        return false;
    }
    let Ok(dev) = std::fs::read_to_string(sys.join("dev")) else {
        return false;
    };
    let Some((major, minor)) = dev.trim().split_once(':') else {
        return false;
    };
    let rdev = meta.rdev();
    // Linux `major()` / `minor()` of a dev_t.
    let node_major = ((rdev >> 32) & 0xffff_f000) | ((rdev >> 8) & 0x0000_0fff);
    let node_minor = ((rdev >> 12) & 0xffff_ff00) | (rdev & 0x0000_00ff);
    major.parse::<u64>().ok() == Some(node_major) && minor.parse::<u64>().ok() == Some(node_minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Privacy review: the desktop is asked not to keep notice text.
    #[test]
    fn every_notice_is_transient() {
        let hints = notify_hints();
        assert_eq!(
            hints.get("transient"),
            Some(&zbus::zvariant::Value::from(true))
        );
    }

    #[test]
    fn a_real_camera_or_a_missing_device_is_not_a_loopback() {
        // Whatever this machine has, a path with no device is never one.
        assert!(!is_v4l2loopback(
            &DevicePath::parse("/dev/video255").unwrap()
        ));
        // A real camera hangs off its bus (pci, usb), never `virtual`.
        for entry in std::fs::read_dir(SYS_VIDEO).into_iter().flatten().flatten() {
            let real = std::fs::canonicalize(entry.path()).unwrap();
            if !real.starts_with("/sys/devices/virtual") {
                assert!(!sysfs_says_loopback(&entry.path()));
            }
        }
    }

    #[test]
    fn a_made_up_sysfs_entry_outside_sys_is_not_a_loopback() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("max_openers"), "10").unwrap();
        std::fs::write(dir.path().join("buffers"), "2").unwrap();
        assert!(!sysfs_says_loopback(dir.path()));
    }
}
