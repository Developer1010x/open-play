//! Do Not Disturb while casting: the sender's own desktop notifications are
//! paused while at least one cast runs, so chat pop-ups do not show on the
//! shared screen, and put back exactly as they were when the last cast ends.
//!
//! The desktop is found at runtime. KDE Plasma gets an inhibition from its
//! notification service; GNOME gets its `show-banners` key turned off and later
//! set back to the value read before. Other desktops, macOS and Windows are left
//! alone. Nothing here reads or logs a notification.

use tracing::{info, warn};

/// One desktop's way of pausing notifications.
trait Silencer {
    fn pause(&mut self) -> Result<(), String>;
    fn restore(&mut self) -> Result<(), String>;
    /// The setting a user would check by hand if restoring fails.
    fn setting(&self) -> &'static str;
}

/// Pauses notifications for the first cast and restores them after the last.
/// Dropping it while paused restores too, so closing the app mid-cast is safe.
pub(crate) struct DoNotDisturb {
    silencer: Option<Box<dyn Silencer>>,
    /// Pausing was tried for the current run of casts. Stops a failed pause
    /// from being retried, and warned about, on every frame.
    tried: bool,
    paused: bool,
}

impl DoNotDisturb {
    pub(crate) fn for_this_desktop() -> Self {
        Self::with(this_desktop())
    }

    fn with(silencer: Option<Box<dyn Silencer>>) -> Self {
        Self {
            silencer,
            tried: false,
            paused: false,
        }
    }

    /// Called with whether notifications should be paused now. Only a change
    /// does anything.
    pub(crate) fn set_casting(&mut self, casting: bool) {
        if casting == self.tried {
            return;
        }
        self.tried = casting;
        let Some(silencer) = self.silencer.as_mut() else {
            return;
        };
        if casting {
            match silencer.pause() {
                Ok(()) => {
                    self.paused = true;
                    info!("Notifications paused while casting");
                }
                Err(e) => warn!("Could not pause notifications: {e}"),
            }
        } else if self.paused {
            self.paused = false;
            match silencer.restore() {
                Ok(()) => info!("Notifications restored"),
                Err(e) => warn!(
                    "Could not restore notifications, check {} by hand: {e}",
                    silencer.setting()
                ),
            }
        }
    }

    /// This desktop has a way to pause notifications.
    pub(crate) fn is_supported(&self) -> bool {
        self.silencer.is_some()
    }

    /// Notifications are paused now.
    pub(crate) fn is_paused(&self) -> bool {
        self.paused
    }

    /// Asked to pause, but this desktop is unsupported or pausing failed.
    pub(crate) fn could_not_pause(&self) -> bool {
        self.tried && !self.paused
    }
}

impl Drop for DoNotDisturb {
    fn drop(&mut self) {
        self.set_casting(false);
    }
}

#[cfg(not(target_os = "linux"))]
fn this_desktop() -> Option<Box<dyn Silencer>> {
    info!("Pausing notifications while casting is not supported on this system");
    None
}

#[cfg(target_os = "linux")]
fn this_desktop() -> Option<Box<dyn Silencer>> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    // A list such as "ubuntu:GNOME".
    let is = |name: &str| desktop.split(':').any(|d| d.eq_ignore_ascii_case(name));
    if is("KDE") {
        Some(Box::new(linux::KdeInhibit::default()))
    } else if is("GNOME") {
        Some(Box::new(ShowBanners::new(
            linux::gnome_show_banners,
            linux::set_gnome_show_banners,
        )))
    } else {
        info!("Pausing notifications while casting is not supported on this desktop");
        None
    }
}

/// GNOME's `show-banners`: read before pausing, written back as it was. Never
/// just set to true, as the user may have had banners off already.
#[cfg(any(target_os = "linux", test))]
struct ShowBanners {
    get: fn() -> Result<bool, String>,
    set: fn(bool) -> Result<(), String>,
    previous: Option<bool>,
}

#[cfg(any(target_os = "linux", test))]
impl ShowBanners {
    fn new(get: fn() -> Result<bool, String>, set: fn(bool) -> Result<(), String>) -> Self {
        Self {
            get,
            set,
            previous: None,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl Silencer for ShowBanners {
    fn pause(&mut self) -> Result<(), String> {
        let previous = (self.get)()?;
        (self.set)(false)?;
        self.previous = Some(previous);
        Ok(())
    }

    fn restore(&mut self) -> Result<(), String> {
        match self.previous.take() {
            Some(previous) => (self.set)(previous),
            None => Ok(()),
        }
    }

    fn setting(&self) -> &'static str {
        "org.gnome.desktop.notifications show-banners"
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::process::Command;

    use super::Silencer;

    const SCHEMA: &str = "org.gnome.desktop.notifications";
    const KEY: &str = "show-banners";

    /// Fixed arguments only, and no shell.
    fn gsettings(args: &[&str]) -> Result<String, String> {
        let out = Command::new("gsettings")
            .args(args)
            .output()
            .map_err(|e| format!("could not run gsettings: {e}"))?;
        if !out.status.success() {
            return Err(format!("gsettings failed: {}", out.status));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub(super) fn gnome_show_banners() -> Result<bool, String> {
        match gsettings(&["get", SCHEMA, KEY])?.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(format!("unexpected {KEY} value {other:?}")),
        }
    }

    pub(super) fn set_gnome_show_banners(on: bool) -> Result<(), String> {
        gsettings(&["set", SCHEMA, KEY, if on { "true" } else { "false" }]).map(drop)
    }

    /// KDE Plasma's `Inhibit` on `org.freedesktop.Notifications` (a Plasma
    /// extension, not in the freedesktop spec). Plasma lifts the inhibition on
    /// `UnInhibit` or when our connection closes, so the connection is held for
    /// as long as the cookie.
    #[derive(Default)]
    pub(super) struct KdeInhibit {
        held: Option<(zbus::blocking::Connection, u32)>,
    }

    fn proxy(conn: &zbus::blocking::Connection) -> zbus::Result<zbus::blocking::Proxy<'static>> {
        zbus::blocking::Proxy::new(
            conn,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
    }

    impl Silencer for KdeInhibit {
        fn pause(&mut self) -> Result<(), String> {
            let inhibit = || -> zbus::Result<_> {
                let conn = zbus::blocking::Connection::session()?;
                let hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                let cookie: u32 = proxy(&conn)?.call(
                    "Inhibit",
                    &("org.openplay.OpenPlay", "Casting the screen", hints),
                )?;
                Ok((conn, cookie))
            };
            self.held = Some(inhibit().map_err(|e| e.to_string())?);
            Ok(())
        }

        fn restore(&mut self) -> Result<(), String> {
            let Some((conn, cookie)) = self.held.take() else {
                return Ok(());
            };
            // If this fails, dropping `conn` below still lifts the inhibition.
            proxy(&conn)
                .and_then(|p| p.call_method("UnInhibit", &(cookie,)))
                .map(drop)
                .map_err(|e| e.to_string())
        }

        fn setting(&self) -> &'static str {
            "Plasma's Do Not Disturb"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Default)]
    struct Calls {
        pauses: Cell<u32>,
        restores: Cell<u32>,
    }

    struct Fake(Rc<Calls>);

    impl Silencer for Fake {
        fn pause(&mut self) -> Result<(), String> {
            self.0.pauses.set(self.0.pauses.get() + 1);
            Ok(())
        }
        fn restore(&mut self) -> Result<(), String> {
            self.0.restores.set(self.0.restores.get() + 1);
            Ok(())
        }
        fn setting(&self) -> &'static str {
            "fake"
        }
    }

    fn fake() -> (DoNotDisturb, Rc<Calls>) {
        let calls = Rc::new(Calls::default());
        (
            DoNotDisturb::with(Some(Box::new(Fake(calls.clone())))),
            calls,
        )
    }

    #[test]
    fn first_cast_pauses_second_does_nothing_last_restores() {
        let (mut dnd, calls) = fake();
        dnd.set_casting(true);
        assert!(dnd.is_paused());
        dnd.set_casting(true); // a second cast, or the next frame
        assert_eq!((calls.pauses.get(), calls.restores.get()), (1, 0));
        dnd.set_casting(false);
        assert!(!dnd.is_paused());
        dnd.set_casting(false);
        assert_eq!((calls.pauses.get(), calls.restores.get()), (1, 1));
    }

    #[test]
    fn drop_restores_only_if_paused() {
        let (mut dnd, calls) = fake();
        dnd.set_casting(true);
        drop(dnd);
        assert_eq!(calls.restores.get(), 1);

        let (dnd, calls) = fake();
        drop(dnd);
        assert_eq!(calls.restores.get(), 0);
    }

    #[test]
    fn unsupported_desktop_does_nothing() {
        let mut dnd = DoNotDisturb::with(None);
        dnd.set_casting(true);
        assert!(!dnd.is_paused());
        assert!(dnd.could_not_pause());
        assert!(!dnd.is_supported());
        dnd.set_casting(false);
        assert!(!dnd.could_not_pause());
    }

    thread_local! {
        static BANNERS: Cell<bool> = const { Cell::new(true) };
        static WRITES: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    }

    fn get() -> Result<bool, String> {
        Ok(BANNERS.get())
    }

    fn set(on: bool) -> Result<(), String> {
        WRITES.with_borrow_mut(|w| w.push(on));
        BANNERS.set(on);
        Ok(())
    }

    #[test]
    fn gnome_puts_back_the_previous_value() {
        for before in [true, false] {
            BANNERS.set(before);
            WRITES.with_borrow_mut(Vec::clear);
            let mut dnd = DoNotDisturb::with(Some(Box::new(ShowBanners::new(get, set))));
            dnd.set_casting(true);
            assert!(!BANNERS.get());
            dnd.set_casting(false);
            assert_eq!(BANNERS.get(), before);
            assert_eq!(WRITES.with_borrow(Vec::clone), vec![false, before]);
        }
    }

    #[test]
    fn gnome_failed_pause_is_not_restored() {
        fn broken(on: bool) -> Result<(), String> {
            WRITES.with_borrow_mut(|w| w.push(on));
            Err("no gsettings".into())
        }
        WRITES.with_borrow_mut(Vec::clear);
        let mut dnd = DoNotDisturb::with(Some(Box::new(ShowBanners::new(get, broken))));
        dnd.set_casting(true);
        assert!(!dnd.is_paused());
        dnd.set_casting(false);
        // Only the failed pause wrote; nothing was "restored" over the user's value.
        assert_eq!(WRITES.with_borrow(Vec::clone), vec![false]);
    }
}
