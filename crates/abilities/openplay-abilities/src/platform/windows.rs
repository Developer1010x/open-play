//! Windows: desktop notifications for Notice Sync, as WinRT toasts, the
//! keyboard and mouse events of touch control, through `SendInput`, and links
//! for Pick Up, through `ShellExecuteExW`.
//!
//! **Never run on a Windows computer by a person.** It is compiled and its
//! one test is run by CI; no toast has been seen on a screen, no link has been
//! opened, and no key or mouse event has been played. What `SendInput` is given is decided in
//! `input_map.rs`, whose tests run on every system.
//!
//! **Notices.** The texts come from another device. The toast's XML is a fixed string
//! with empty `<text>` elements, and each text is put in as a text node
//! through the DOM: no text is ever formatted into XML.
//!
//! OpenPlay is not a packaged app, so Windows shows its toasts only under an
//! AppUserModelID it knows. [`DesktopNotifications::connect`] writes one
//! value for that, `DisplayName` under
//! `HKEY_CURRENT_USER\Software\Classes\AppUserModelId\OpenPlay.OpenPlay`,
//! the way Microsoft documents for an unpackaged app without a Start menu
//! shortcut. Nothing removes that value.
//!
//! A toast has no "do not keep" flag like the Linux `transient` hint: it is
//! listed in the notification centre until it is taken down here (withdraw,
//! the switch going off, the end of the channel) or the computer restarts.
//!
//! **Touch control.** [`SystemInputInjector`] plays into the primary screen
//! only. Windows asks for no permission for `SendInput`; it does not let a
//! program play into a window of a program with more rights than its own
//! (one run as administrator), and does not always say so.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use url::Url;
use windows::core::{h, w, HSTRING, PCWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL,
};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

use super::input_map::{absolute, button, moved_pixel, scan_code, Button, Rest};
use super::{check_link_url, InputEvent, InputInjector, ServiceError, UrlOpener};
use crate::input::{MAX_MOTION_PER_TICK, MAX_SCROLL_PER_EVENT};

/// The name Windows knows these toasts by.
const APP_ID: &HSTRING = h!("OpenPlay.OpenPlay");
/// Every toast of Notice Sync is in this group, so one can be taken down by
/// its tag.
const GROUP: &HSTRING = h!("notices");

/// The whole toast, without its texts: title, body, then the phone's name
/// where Windows shows who a toast is from.
const TOAST_XML: &HSTRING = h!(
    "<toast><visual><binding template=\"ToastGeneric\"><text/><text/><text placement=\"attribution\"/></binding></visual></toast>"
);

fn failed<E>(_: E) -> ServiceError {
    ServiceError::Failed("the notification service failed".to_string())
}

/// Tells Windows the name to show for [`APP_ID`].
fn register_app() -> windows::core::Result<()> {
    let name: Vec<u8> = "OpenPlay\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut key = HKEY::default();
    // SAFETY: every pointer is to a value that outlives the call, and the key
    // that was opened is closed below.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Classes\\AppUserModelId\\OpenPlay.OpenPlay"),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let set = RegSetValueExW(key, w!("DisplayName"), 0, REG_SZ, Some(&name)).ok();
        let _ = RegCloseKey(key);
        set
    }
}

/// The toast's XML with the three texts in it, each as a text node.
fn toast_xml(app_name: &str, summary: &str, body: &str) -> windows::core::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(TOAST_XML)?;
    let slots = xml.GetElementsByTagName(h!("text"))?;
    for (slot, text) in (0u32..).zip([summary, body, app_name]) {
        let node = xml.CreateTextNode(&HSTRING::from(text))?;
        slots.Item(slot)?.AppendChild(&node)?;
    }
    Ok(xml)
}

fn tag(id: u32) -> HSTRING {
    HSTRING::from(id.to_string())
}

/// Shows and takes down toasts. The text is handed to Windows and nowhere
/// else: nothing here logs it.
pub struct DesktopNotifications {
    next_id: AtomicU32,
}

impl std::fmt::Debug for DesktopNotifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopNotifications { .. }")
    }
}

impl DesktopNotifications {
    /// Registers the name the toasts are shown under.
    pub async fn connect() -> Result<Self, ServiceError> {
        tokio::task::spawn_blocking(register_app)
            .await
            .map_err(failed)?
            .map_err(failed)?;
        Ok(Self {
            next_id: AtomicU32::new(0),
        })
    }

    /// Shows `summary` and `body`, with `app_name` as who it is from,
    /// replacing the toast `replaces` (0 for none). Returns the number to
    /// replace or close it by.
    pub async fn show(
        &self,
        app_name: &str,
        replaces: u32,
        summary: &str,
        body: &str,
    ) -> Result<u32, ServiceError> {
        // A toast with the tag and group of one on screen takes its place.
        let id = match replaces {
            0 => self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1),
            id => id,
        };
        let (app_name, summary, body) =
            (app_name.to_string(), summary.to_string(), body.to_string());
        // WinRT calls block; keep them off the runtime's own threads.
        tokio::task::spawn_blocking(move || -> windows::core::Result<()> {
            let toast = ToastNotification::CreateToastNotification(&toast_xml(
                &app_name, &summary, &body,
            )?)?;
            toast.SetTag(&tag(id))?;
            toast.SetGroup(GROUP)?;
            toast.SetExpiresOnReboot(true)?;
            ToastNotificationManager::CreateToastNotifierWithId(APP_ID)?.Show(&toast)
        })
        .await
        .map_err(failed)?
        .map_err(failed)?;
        Ok(id)
    }

    /// Takes the toast `id` down, from the screen and the notification
    /// centre. One that is already gone is fine.
    pub async fn close(&self, id: u32) -> Result<(), ServiceError> {
        tokio::task::spawn_blocking(move || {
            ToastNotificationManager::History()?.RemoveGroupedTagWithId(&tag(id), GROUP, APP_ID)
        })
        .await
        .map_err(failed)?
        .map_err(failed)
    }
}

// ---------------------------------------------------------------------------
// Pick Up: links through `ShellExecuteExW`.

/// Asks Windows to open `url`, which was checked: `http` or `https` only, so
/// what starts is the program registered for web links, never the link's own.
fn shell_open(url: &str) -> bool {
    let url = HSTRING::from(url);
    let mut call = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // This thread has no message loop, so the call must finish before it
        // returns; and OpenPlay says itself when it did not work.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(url.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `call` and the strings it points to outlive the call, and COM
    // is let go on this thread if and only if it was taken here.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let started = ShellExecuteExW(&mut call).is_ok();
        if com.is_ok() {
            CoUninitialize();
        }
        started
    }
}

/// Opens `http`/`https` links in the person's default browser. The link is
/// one argument of one call; no command line is built.
///
/// Never run on Windows by a person.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemUrlOpener;

impl UrlOpener for SystemUrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let url = url.clone();
        async move {
            check_link_url(&url)?;
            // The call can block; keep it off the runtime's own threads.
            match tokio::task::spawn_blocking(move || shell_open(url.as_str())).await {
                Ok(true) => Ok(()),
                _ => Err(ServiceError::Failed("Windows did not open it".to_string())),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Touch control (#199): keyboard and mouse events through `SendInput`.

fn input_failed<E>(_: E) -> ServiceError {
    ServiceError::Failed("Windows did not take the event".to_string())
}

/// Hands one event to Windows.
fn send(input: INPUT) -> Result<(), ServiceError> {
    // SAFETY: the slice is one `INPUT` that lives through the call, the size
    // is that type's own, and Windows keeps no pointer to it.
    let taken = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    // 0: another program blocks input, or the window in front has more
    // rights than OpenPlay.
    if taken == 1 {
        Ok(())
    } else {
        Err(input_failed(()))
    }
}

fn mouse_input(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // A wheel turned back is a negative number in this field.
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Brings the pointer back to the primary screen if the person at the
/// computer moved it to another one: a click or a turn of the wheel carries
/// no place of its own and would land wherever the pointer is.
fn confine() -> Result<(), ServiceError> {
    let (width, height) = screen()?;
    let (x, y) = pointer()?;
    let (to_x, to_y) = (moved_pixel(x, 0, width), moved_pixel(y, 0, height));
    if (to_x, to_y) == (x, y) {
        return Ok(());
    }
    send(mouse_input(
        absolute(to_x, width),
        absolute(to_y, height),
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
    ))
}

/// A key by its scan code, so that it is the same key on every layout.
fn key_input(scan: u16, extended: bool, pressed: bool) -> INPUT {
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// The flags of one button: down, up.
fn button_flags(button: Button) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
    match button {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}

/// Width and height of the primary screen, in pixels.
fn screen() -> Result<(i32, i32), ServiceError> {
    // SAFETY: two calls that take a constant and give a number.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if width > 0 && height > 0 {
        Ok((width, height))
    } else {
        Err(ServiceError::Failed(
            "Windows named no primary screen".to_string(),
        ))
    }
}

/// Where the pointer is now.
fn pointer() -> Result<(i32, i32), ServiceError> {
    let mut at = POINT::default();
    // SAFETY: the pointer is to a `POINT` that lives through the call.
    unsafe { GetCursorPos(&mut at) }.map_err(input_failed)?;
    Ok((at.x, at.y))
}

/// What this session holds down, and what was asked for and not yet played.
struct Played {
    /// evdev codes of the keys and buttons sent as down and not yet as up.
    keys: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
    /// Parts of a pixel: across, down.
    motion: (Rest, Rest),
    scroll: (Rest, Rest),
}

impl Played {
    fn key(&mut self, code: u32, pressed: bool) -> Result<(), ServiceError> {
        let Some((scan, extended)) = scan_code(code) else {
            return Ok(());
        };
        if pressed {
            self.keys.insert(code);
        } else if !self.keys.remove(&code) {
            // Only what this session pressed is let go.
            return Ok(());
        }
        send(key_input(scan, extended, pressed))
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
        if pressed {
            confine()?;
        }
        let (down, up) = button_flags(button);
        send(mouse_input(0, 0, 0, if pressed { down } else { up }))
    }

    fn motion(&mut self, dx: f64, dy: f64) -> Result<(), ServiceError> {
        let across = self.motion.0.take(dx, MAX_MOTION_PER_TICK);
        let down = self.motion.1.take(dy, MAX_MOTION_PER_TICK);
        if across == 0 && down == 0 {
            return Ok(());
        }
        let (width, height) = screen()?;
        let (x, y) = pointer()?;
        // An absolute place on the primary screen: a step counted by Windows
        // itself would be changed by the person's pointer speed setting.
        send(mouse_input(
            absolute(moved_pixel(x, across, width), width),
            absolute(moved_pixel(y, down, height), height),
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
        ))
    }

    /// One pixel is one unit of the wheel (120 units are one notch). A guess:
    /// how far a page moves for it has not been looked at.
    fn scroll(&mut self, dx: f64, dy: f64) -> Result<(), ServiceError> {
        let across = self.scroll.0.take(dx, MAX_SCROLL_PER_EVENT);
        let down = self.scroll.1.take(dy, MAX_SCROLL_PER_EVENT);
        if across == 0 && down == 0 {
            return Ok(());
        }
        confine()?;
        // The wire counts down and right as more; the wheel counts up and
        // right as more.
        if down != 0 {
            send(mouse_input(0, 0, -down, MOUSEEVENTF_WHEEL))?;
        }
        if across != 0 {
            send(mouse_input(0, 0, across, MOUSEEVENTF_HWHEEL))?;
        }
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
        let keys: Vec<u32> = self.keys.iter().copied().collect();
        for code in keys {
            let _ = self.key(code, false);
        }
        self.keys.clear();
    }
}

/// Plays keyboard and mouse events into this computer with `SendInput`, on
/// the primary screen only: the pointer is kept on it.
///
/// It asks for nothing and shows nothing. The question "Let this device
/// control this computer?" is the receiver's, before this is ever made.
/// [`close`](Self::close) (or dropping it) lets go of every key and button
/// it still holds down.
///
/// Never run on a Windows computer: CI compiles it and runs the tests of
/// `input_map.rs`, and no event has been played.
pub struct SystemInputInjector {
    state: Mutex<Played>,
}

impl std::fmt::Debug for SystemInputInjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SystemInputInjector { .. }")
    }
}

impl SystemInputInjector {
    /// Checks that there is a primary screen. Plays nothing.
    pub fn connect() -> Result<Self, ServiceError> {
        screen()?;
        Ok(Self {
            state: Mutex::new(Played {
                keys: BTreeSet::new(),
                buttons: BTreeSet::new(),
                motion: (Rest::default(), Rest::default()),
                scroll: (Rest::default(), Rest::default()),
            }),
        })
    }

    fn play(&self, event: InputEvent) -> Result<(), ServiceError> {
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

    /// Builds the XML only: nothing is shown and nothing is registered, so
    /// it runs on a machine with no desktop.
    #[test]
    fn text_from_the_phone_is_never_xml() {
        let hostile = "</text><image src=\"file:///c:/x\"/><text>&amp; \" ' \\";
        let xml = toast_xml("Phone <b>", hostile, hostile).unwrap();
        let slots = xml.GetElementsByTagName(h!("text")).unwrap();
        assert_eq!(slots.Length().unwrap(), 3);
        assert_eq!(
            xml.GetElementsByTagName(h!("image"))
                .unwrap()
                .Length()
                .unwrap(),
            0
        );
        assert_eq!(
            xml.GetElementsByTagName(h!("b")).unwrap().Length().unwrap(),
            0
        );
        assert_eq!(
            slots.Item(0).unwrap().InnerText().unwrap().to_string(),
            hostile
        );
        assert_eq!(
            slots.Item(1).unwrap().InnerText().unwrap().to_string(),
            hostile
        );
        assert_eq!(
            slots.Item(2).unwrap().InnerText().unwrap().to_string(),
            "Phone <b>"
        );
    }
}
