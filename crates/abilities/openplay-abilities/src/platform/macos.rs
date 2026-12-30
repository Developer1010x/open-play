//! macOS: desktop notifications for Notice Sync, through `/usr/bin/osascript`,
//! the keyboard and mouse events of touch control, through CoreGraphics, and
//! links for Pick Up, through `/usr/bin/open`.
//!
//! **Notices.** The texts come from another device. They are handed to
//! `osascript` as separate arguments after `--` and read by a fixed script
//! from `argv`: no text is ever part of the script, and no shell is started.
//! Without the `--` a text that starts with `-e` would be read as more
//! script; a test here shows that it is not.
//!
//! What macOS does not give through this route: a notice cannot be replaced
//! or taken down (there is no handle), and it is listed under "Script Editor"
//! in Notification Centre, where it stays until the person clears it.
//!
//! **Touch control.** [`SystemInputInjector`] posts `CGEvent`s. macOS takes
//! them only from a program the person has allowed under Privacy & Security,
//! Accessibility, and drops them without a word otherwise, so that is asked
//! (`AXIsProcessTrusted`, which shows nothing and changes nothing) before a
//! session starts and before every event. What is posted is decided in
//! `input_map.rs`. **Tried once, on one Mac on 29 December 2026:** a tablet's
//! swipes moved the pointer. A click, a key, a drag and scrolling were not
//! tried.

use std::collections::BTreeSet;
use std::future::Future;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use tokio::process::Command;
use tokio::sync::Semaphore;
use url::Url;

use super::input_map::{
    button, click_count, mac_chord_blocked, mac_key, Button, Click, Mods, Rest, Screen,
};
use super::{check_link_url, InputEvent, InputInjector, ServiceError, UrlOpener};
use crate::input::{MAX_MOTION_PER_TICK, MAX_SCROLL_PER_EVENT};

const OSASCRIPT: &str = "/usr/bin/osascript";

/// The whole script. The texts are `argv`, never source.
const SHOW_SCRIPT: &str = "on run argv
display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)
end run";

/// `osascript` processes alive at once, for every phone together. A notice
/// that finds both busy is dropped, not queued.
const MAX_HELPERS: usize = 2;
static HELPERS: Semaphore = Semaphore::const_new(MAX_HELPERS);

/// An `osascript` still running after this is killed.
const HELPER_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest text handed over, in bytes. Notice Sync cuts its texts far below
/// this (`notice_sync::sanitize`); this is the last check before a process
/// is started.
const MAX_TEXT_BYTES: usize = 4096;

/// `osascript` running `script` with `texts` as its `argv`.
fn command(script: &str, texts: &[&str]) -> Command {
    let mut command = Command::new(OSASCRIPT);
    command
        .arg("-e")
        .arg(script)
        // End of options: what follows is text even if it starts with `-`.
        .arg("--")
        .args(texts)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Shows notifications with `osascript`. The text is handed to it and
/// nowhere else: nothing here logs it.
///
/// Run on one Mac on 29 December 2026: `osascript` took a harmless and a
/// hostile text and ended without an error both times. Nobody looked at the
/// banners, and it has never run in a cast from a phone.
pub struct DesktopNotifications {
    next_id: AtomicU32,
}

impl std::fmt::Debug for DesktopNotifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopNotifications { .. }")
    }
}

impl DesktopNotifications {
    /// Checks that `osascript` is there.
    pub async fn connect() -> Result<Self, ServiceError> {
        if !std::path::Path::new(OSASCRIPT).is_file() {
            return Err(ServiceError::Failed("no osascript".to_string()));
        }
        Ok(Self {
            next_id: AtomicU32::new(0),
        })
    }

    /// Shows `summary` and `body`, with `app_name` on the line between them.
    /// `replaces` is not used: macOS shows a replaced notice as one more.
    /// Returns a number that only this object knows.
    pub async fn show(
        &self,
        app_name: &str,
        _replaces: u32,
        summary: &str,
        body: &str,
    ) -> Result<u32, ServiceError> {
        let texts = [summary, app_name, body];
        if texts
            .iter()
            .any(|t| t.len() > MAX_TEXT_BYTES || t.contains('\0'))
        {
            return Err(ServiceError::NotAllowed("the text is too long"));
        }
        let Ok(_permit) = HELPERS.try_acquire() else {
            return Err(ServiceError::Refused);
        };
        let failed = || ServiceError::Failed("osascript failed".to_string());
        let mut child = command(SHOW_SCRIPT, &texts)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| failed())?;
        match tokio::time::timeout(HELPER_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) if status.success() => {
                Ok(self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1))
            }
            Ok(_) => Err(failed()),
            Err(_) => {
                let _ = child.kill().await;
                Err(ServiceError::TimedOut)
            }
        }
    }

    /// Does nothing: `display notification` gives no handle, so a notice
    /// that is shown cannot be taken down from here.
    pub async fn close(&self, _id: u32) -> Result<(), ServiceError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Pick Up: links through `/usr/bin/open`.

const OPEN: &str = "/usr/bin/open";

/// `open` with the link as its one argument, and no shell. A checked link
/// starts with `http`, so it is never read as an option.
fn open_command(url: &Url) -> Command {
    let mut command = Command::new(OPEN);
    command
        .arg(url.as_str())
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // `open` names the link when it cannot open it.
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Opens `http`/`https` links in the person's default browser.
///
/// Not run on a Mac yet: a test checks the command that would be started.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemUrlOpener;

impl UrlOpener for SystemUrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let url = url.clone();
        async move {
            check_link_url(&url)?;
            let failed = || ServiceError::Failed("macOS did not open it".to_string());
            let mut child = open_command(&url).spawn().map_err(|_| failed())?;
            match tokio::time::timeout(HELPER_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(_) => Err(failed()),
                Err(_) => Err(ServiceError::TimedOut),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Touch control (#199): keyboard and mouse events through CoreGraphics.

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    /// `Boolean AXIsProcessTrusted(void)` in HIServices' `AXUIElement.h`:
    /// whether the person allowed this program under Accessibility. It only
    /// reads. The call that opens the system's dialog is
    /// `AXIsProcessTrustedWithOptions`, and it is not declared here.
    fn AXIsProcessTrusted() -> u8;
}

/// True if macOS will take keyboard and mouse events from this program.
/// Asked each time: the person can take the permission away at any moment.
pub fn accessibility_allowed() -> bool {
    // SAFETY: no argument, no pointer, and nothing is kept; the function is
    // in a system framework that is always there.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// What is said when the permission is missing. No name, key or place in it.
const NOT_ALLOWED: &str = "macOS does not let OpenPlay control this Mac. To allow it: \
     System Settings, Privacy & Security, Accessibility, turn on OpenPlay, \
     then start OpenPlay again";

fn input_failed<E>(_: E) -> ServiceError {
    ServiceError::Failed("macOS did not make the event".to_string())
}

/// What this session holds down, and what the next event needs to know.
struct Played {
    /// evdev codes of the keys and buttons posted as down and not yet as up.
    keys: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
    /// Scrolling asked for and not yet played: across, down.
    scroll: (Rest, Rest),
    last_click: Option<Click>,
    started: Instant,
}

/// Plays keyboard and mouse events into this Mac with `CGEventPost`, on the
/// main display only: the pointer is kept on it.
///
/// It asks for nothing and shows nothing. The question "Let this device
/// control this computer?" is the receiver's, before this is ever made.
/// [`close`](Self::close) (or dropping it) lets go of every key and button
/// it still holds down.
///
/// On 29 December 2026, on one Mac, a tablet's swipes moved the pointer the
/// right way. Whether a click lands, a key types, a drag works or the page
/// scrolls the right way is not known.
pub struct SystemInputInjector {
    state: Mutex<Played>,
}

impl std::fmt::Debug for SystemInputInjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SystemInputInjector { .. }")
    }
}

/// A new source for one event. It is not kept: it may not move between
/// threads, and the injector does.
fn source() -> Result<CGEventSource, ServiceError> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState).map_err(input_failed)
}

/// The main display, where the pointer is kept.
fn screen() -> Result<Screen, ServiceError> {
    let bounds = CGDisplay::main().bounds();
    Screen::new(
        bounds.origin.x,
        bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
    )
    .ok_or_else(|| ServiceError::Failed("macOS named no main display".to_string()))
}

/// Where the pointer is now.
fn pointer() -> Result<(f64, f64), ServiceError> {
    let at = CGEvent::new(source()?).map_err(input_failed)?.location();
    Ok((at.x, at.y))
}

/// Gives `event` the modifiers this session holds, and no others: a key the
/// person at the Mac holds down is never joined to a key from the device.
fn set_modifiers(event: &CGEvent, mods: Mods) {
    let all = CGEventFlags::CGEventFlagShift
        | CGEventFlags::CGEventFlagControl
        | CGEventFlags::CGEventFlagAlternate
        | CGEventFlags::CGEventFlagCommand;
    let mut flags = event.get_flags() - all;
    flags.set(CGEventFlags::CGEventFlagShift, mods.shift);
    flags.set(CGEventFlags::CGEventFlagControl, mods.control);
    flags.set(CGEventFlags::CGEventFlagAlternate, mods.option);
    flags.set(CGEventFlags::CGEventFlagCommand, mods.command);
    event.set_flags(flags);
}

fn post_key(key: u16, pressed: bool, mods: Mods) -> Result<(), ServiceError> {
    let event = CGEvent::new_keyboard_event(source()?, key, pressed).map_err(input_failed)?;
    set_modifiers(&event, mods);
    event.post(CGEventTapLocation::HID);
    Ok(())
}

fn post_mouse(
    kind: CGEventType,
    at: (f64, f64),
    button: CGMouseButton,
    clicks: Option<i64>,
    mods: Mods,
) -> Result<(), ServiceError> {
    let event = CGEvent::new_mouse_event(source()?, kind, CGPoint::new(at.0, at.1), button)
        .map_err(input_failed)?;
    set_modifiers(&event, mods);
    if let Some(clicks) = clicks {
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, clicks);
    }
    event.post(CGEventTapLocation::HID);
    Ok(())
}

/// The event types of one button: down, up, and moving while it is down.
fn mouse_kinds(button: Button) -> (CGMouseButton, CGEventType, CGEventType, CGEventType) {
    match button {
        Button::Left => (
            CGMouseButton::Left,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::LeftMouseDragged,
        ),
        Button::Right => (
            CGMouseButton::Right,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::RightMouseDragged,
        ),
        Button::Middle => (
            CGMouseButton::Center,
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGEventType::OtherMouseDragged,
        ),
    }
}

impl Played {
    fn mods(&self) -> Mods {
        Mods::of(self.keys.iter().copied())
    }

    fn key(&mut self, code: u32, pressed: bool) -> Result<(), ServiceError> {
        // A key a Mac does not have is not played.
        let Some(key) = mac_key(code) else {
            return Ok(());
        };
        if !pressed {
            // Only what this session pressed is let go.
            if !self.keys.remove(&code) {
                return Ok(());
            }
            return post_key(key, false, self.mods());
        }
        if mac_chord_blocked(code, self.mods()) {
            return Ok(());
        }
        self.keys.insert(code);
        let mods = self.mods();
        // A modifier that comes after a key can complete a chord that is
        // never played: that key is let go first.
        let bad: Vec<u32> = self
            .keys
            .iter()
            .copied()
            .filter(|&held| held != code && mac_chord_blocked(held, mods))
            .collect();
        for held in bad {
            self.keys.remove(&held);
            if let Some(key) = mac_key(held) {
                post_key(key, false, Mods::default())?;
            }
        }
        post_key(key, true, mods)
    }

    fn button(&mut self, code: u32, pressed: bool) -> Result<(), ServiceError> {
        let Some(button) = button(code) else {
            return Ok(());
        };
        let changed = if pressed {
            self.buttons.insert(code)
        } else {
            self.buttons.remove(&code)
        };
        if !changed {
            return Ok(());
        }
        let at = screen()?.clamp(pointer()?);
        let (cg_button, down, up, _) = mouse_kinds(button);
        if !pressed {
            let clicks = self
                .last_click
                .filter(|last| last.button == button)
                .map_or(1, |last| last.count);
            return post_mouse(up, at, cg_button, Some(clicks), self.mods());
        }
        let at_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let count = click_count(self.last_click.as_ref(), button, at_ms, at);
        self.last_click = Some(Click {
            button,
            at_ms,
            at,
            count,
        });
        post_mouse(down, at, cg_button, Some(count), self.mods())
    }

    fn motion(&mut self, dx: f64, dy: f64) -> Result<(), ServiceError> {
        let to = screen()?.moved(pointer()?, dx, dy, MAX_MOTION_PER_TICK);
        // While a button is down, macOS wants the move named as a drag.
        let (cg_button, kind) = self.buttons.iter().find_map(|&code| button(code)).map_or(
            (CGMouseButton::Left, CGEventType::MouseMoved),
            |held| {
                let (cg_button, _, _, dragged) = mouse_kinds(held);
                (cg_button, dragged)
            },
        );
        post_mouse(kind, to, cg_button, None, self.mods())
    }

    fn scroll(&mut self, dx: f64, dy: f64) -> Result<(), ServiceError> {
        let across = self.scroll.0.take(dx, MAX_SCROLL_PER_EVENT);
        let down = self.scroll.1.take(dy, MAX_SCROLL_PER_EVENT);
        if across == 0 && down == 0 {
            return Ok(());
        }
        // A turn of the wheel lands where the pointer is: bring it back if
        // the person at the Mac moved it to another screen.
        let at = pointer()?;
        let on_screen = screen()?.clamp(at);
        if on_screen != at {
            post_mouse(
                CGEventType::MouseMoved,
                on_screen,
                CGMouseButton::Left,
                None,
                self.mods(),
            )?;
        }
        // The wire counts down and right as more; CoreGraphics counts up
        // and left as more.
        let event =
            CGEvent::new_scroll_event(source()?, ScrollEventUnit::PIXEL, 2, -down, -across, 0)
                .map_err(input_failed)?;
        set_modifiers(&event, self.mods());
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    /// Lets go of everything held. What fails is passed over: every key and
    /// button is tried.
    fn release_all(&mut self) {
        let buttons: Vec<u32> = self.buttons.iter().copied().collect();
        for code in buttons {
            let _ = self.button(code, false);
        }
        self.buttons.clear();
        while let Some(code) = self.keys.pop_first() {
            if let Some(key) = mac_key(code) {
                let _ = post_key(key, false, self.mods());
            }
        }
    }
}

impl SystemInputInjector {
    /// Checks that macOS will take events from this program, and that there
    /// is a screen. Shows no dialog and posts nothing.
    pub fn connect() -> Result<Self, ServiceError> {
        if !accessibility_allowed() {
            return Err(ServiceError::Failed(NOT_ALLOWED.to_string()));
        }
        screen()?;
        Ok(Self {
            state: Mutex::new(Played {
                keys: BTreeSet::new(),
                buttons: BTreeSet::new(),
                scroll: (Rest::default(), Rest::default()),
                last_click: None,
                started: Instant::now(),
            }),
        })
    }

    fn play(&self, event: InputEvent) -> Result<(), ServiceError> {
        // Without the permission macOS drops the event and says nothing:
        // the session must end, not go on into nothing.
        if !accessibility_allowed() {
            return Err(ServiceError::Failed(NOT_ALLOWED.to_string()));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| ServiceError::Failed("the input state is broken".to_string()))?;
        match event {
            InputEvent::Key { code, pressed } => state.key(code, pressed),
            InputEvent::Button { code, pressed } => state.button(code, pressed),
            InputEvent::PointerMotion { dx, dy } => state.motion(dx, dy),
            InputEvent::Scroll { dx, dy } => state.scroll(dx, dy),
        }
    }

    /// Lets go of every key and button still held down. Safe to call more
    /// than once.
    pub fn close(&self) {
        // A poisoned lock still holds what must be let go.
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.release_all();
    }
}

impl Drop for SystemInputInjector {
    fn drop(&mut self) {
        self.close();
    }
}

impl InputInjector for SystemInputInjector {
    async fn inject(&self, event: InputEvent) -> Result<(), ServiceError> {
        self.play(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One program, one argument, no shell. The command is not run: it would
    /// open a browser.
    #[test]
    fn a_link_is_one_argument_of_open_and_no_option() {
        let raw = "https://example.org/$(id)`id`;id?a=\"-a\"&b='x'";
        let link = crate::validate_link(raw).unwrap();
        let command = open_command(link.url());
        assert_eq!(command.as_std().get_program(), OPEN);
        let args: Vec<_> = command.as_std().get_args().collect();
        assert_eq!(args, [link.url().as_str()]);
        assert!(link.url().as_str().starts_with("http"));
    }

    #[tokio::test]
    async fn a_link_that_was_not_checked_starts_nothing() {
        for raw in ["file:///etc/passwd", "https://good.com@evil.com/"] {
            let result = SystemUrlOpener.open_url(&Url::parse(raw).unwrap()).await;
            assert!(
                matches!(result, Err(ServiceError::NotAllowed(_))),
                "{result:?}"
            );
        }
    }

    /// The same command as a real notice, with a script that only gives its
    /// `argv` back: nothing is shown.
    #[tokio::test]
    async fn text_from_the_phone_is_never_script_or_option() {
        const ECHO: &str = "on run argv
set AppleScript's text item delimiters to linefeed
return argv as text
end run";
        let hostile = [
            "-e do shell script \"id\"",
            "\" & (do shell script \"id\") & \"",
            "back\\slash 'quote' $(id) `id` ; id",
        ];
        let out = command(ECHO, &hostile).output().await.unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim_end(),
            hostile.join("\n")
        );
    }

    #[tokio::test]
    async fn a_text_that_is_too_long_starts_no_process() {
        let desktop = DesktopNotifications::connect().await.unwrap();
        let long = "a".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            desktop.show("Phone", 0, "Title", &long).await,
            Err(ServiceError::NotAllowed("the text is too long"))
        );
    }

    #[tokio::test]
    async fn busy_helpers_drop_the_notice() {
        let desktop = DesktopNotifications::connect().await.unwrap();
        let _all = HELPERS.acquire_many(MAX_HELPERS as u32).await.unwrap();
        assert_eq!(
            desktop.show("Phone", 0, "Title", "Body").await,
            Err(ServiceError::Refused)
        );
    }

    /// Puts two real notifications on this Mac's screen, so it is run by
    /// hand only: `cargo test -p openplay-abilities -- --ignored real_notice`.
    #[tokio::test]
    #[ignore = "shows real notifications on this Mac"]
    async fn real_notice_is_shown_as_text() {
        let desktop = DesktopNotifications::connect().await.unwrap();
        desktop
            .show("Phone (OpenPlay)", 0, "OpenPlay test", "A harmless notice.")
            .await
            .unwrap();
        desktop
            .show(
                "-e \"Phone\" (OpenPlay)",
                0,
                "OpenPlay test \\ \"quoted\" 'single'",
                "\" & (do shell script \"id\") & \"",
            )
            .await
            .unwrap();
    }

    /// Asks macOS the question and nothing more: no event is made or posted.
    /// Both answers are right; which one this process got is in the output
    /// of `cargo test -- --nocapture`.
    #[test]
    fn connecting_follows_the_accessibility_permission_and_posts_nothing() {
        let allowed = accessibility_allowed();
        println!("AXIsProcessTrusted for this test process: {allowed}");
        match SystemInputInjector::connect() {
            Ok(injector) => {
                assert!(allowed);
                // Nothing was pressed, so closing posts nothing.
                injector.close();
            }
            Err(e) if !allowed => {
                assert_eq!(e, ServiceError::Failed(NOT_ALLOWED.to_string()));
            }
            // Allowed, and no screen (a machine with no display).
            Err(e) => assert!(matches!(e, ServiceError::Failed(_))),
        }
    }

    #[test]
    fn the_text_about_the_permission_says_where_to_allow_it() {
        assert!(NOT_ALLOWED.contains("Privacy & Security"));
        assert!(NOT_ALLOWED.contains("Accessibility"));
        assert!(!NOT_ALLOWED.contains("  "), "a line break left a gap");
    }
}
