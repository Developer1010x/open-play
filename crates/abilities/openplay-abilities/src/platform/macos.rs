//! macOS: desktop notifications for Notice Sync, through `/usr/bin/osascript`.
//!
//! The texts come from another device. They are handed to `osascript` as
//! separate arguments after `--` and read by a fixed script from `argv`: no
//! text is ever part of the script, and no shell is started. Without the `--`
//! a text that starts with `-e` would be read as more script; a test here
//! shows that it is not.
//!
//! What macOS does not give through this route: a notice cannot be replaced
//! or taken down (there is no handle), and it is listed under "Script Editor"
//! in Notification Centre, where it stays until the person clears it.

use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::Semaphore;

use super::ServiceError;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
