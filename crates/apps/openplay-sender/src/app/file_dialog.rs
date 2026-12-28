//! Windows' own "choose files" window, for Quick Send.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use anyhow::Context;
use windows::core::{w, HRESULT};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// What the person chose. Nothing, if they closed the window.
pub(super) async fn choose(folder: bool) -> anyhow::Result<Vec<PathBuf>> {
    // As a number, because a window handle may not move between threads.
    let owner = own_window().0 as isize;
    // The window blocks its thread till it is closed.
    tokio::task::spawn_blocking(move || {
        // SAFETY: undone below, on the same thread, after the last COM object
        // of `show` is gone.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .context("COM could not be started")?;
        // SAFETY: COM runs on this thread.
        let chosen = unsafe { show(folder, HWND(owner as *mut _)) };
        // SAFETY: matches the successful start above.
        unsafe { CoUninitialize() };
        chosen
    })
    .await?
}

/// Our window, which the button was just clicked in, so the chooser opens on
/// top of it. No window if another program has come to the front since.
fn own_window() -> HWND {
    let mut process = 0;
    // SAFETY: plain queries; a window that is gone gives process 0.
    let front = unsafe {
        let front = GetForegroundWindow();
        GetWindowThreadProcessId(front, Some(&mut process));
        front
    };
    if process == std::process::id() {
        front
    } else {
        HWND::default()
    }
}

/// # Safety
/// COM must be running on this thread.
unsafe fn show(folder: bool, owner: HWND) -> anyhow::Result<Vec<PathBuf>> {
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_ALLOWMULTISELECT;
    if folder {
        options |= FOS_PICKFOLDERS;
        dialog.SetTitle(w!("Choose a folder to send"))?;
    } else {
        dialog.SetTitle(w!("Choose files to send"))?;
    }
    dialog.SetOptions(options)?;
    dialog.SetOkButtonLabel(w!("Send"))?;
    if let Err(e) = dialog.Show(owner) {
        if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            return Ok(Vec::new());
        }
        return Err(e.into());
    }
    let items = dialog.GetResults()?;
    (0..items.GetCount()?)
        .map(|i| {
            let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            // Not through a `String`: a file name need not be valid Unicode.
            let path = OsString::from_wide(name.as_wide());
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(PathBuf::from(path))
        })
        .collect()
}
