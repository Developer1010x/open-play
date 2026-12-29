//! Windows: desktop notifications for Notice Sync, as WinRT toasts.
//!
//! **Never run on Windows by a person.** It is compiled and its one test is
//! run by CI; no toast has been seen on a screen.
//!
//! The texts come from another device. The toast's XML is a fixed string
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

use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{h, w, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

use super::ServiceError;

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
