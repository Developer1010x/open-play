//! Hiding the window on Windows, so that the status icon can bring it back.
//!
//! Windows sends no paint message to a window that is really hidden
//! (`SW_HIDE`), and eframe runs `App::update` only on that message. The app
//! would then never read a click on the status icon, and eframe would ask for
//! the paint again and again, using a whole processor core. So the window is
//! cloaked instead: nobody sees it on the screen or in Alt+Tab, but to Windows
//! it is still shown and it is still painted. The task bar would keep its
//! button, which is taken out by itself.
//!
//! It is not minimised, because eframe would then remember a wrong size.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNA};

/// The app's own window. Not `Send`: it is used on the window's thread only.
pub struct HideableWindow(HWND);

impl HideableWindow {
    /// The window behind eframe's creation context.
    pub fn of(window: &impl HasWindowHandle) -> Option<Self> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(HWND(handle.hwnd.get() as *mut _))),
            _ => None,
        }
    }

    /// Takes the window off the screen and gives the keyboard to the next
    /// window. If the system refuses, the window stays as it was.
    pub fn hide(&self) -> windows::core::Result<()> {
        self.cloak(true)?;
        // Really hiding it for a moment is what hands the keyboard on.
        // SAFETY: our own window, on its thread. The result is only whether
        // the window was visible before.
        unsafe {
            let _ = ShowWindow(self.0, SW_HIDE);
            let _ = ShowWindow(self.0, SW_SHOWNA);
        }
        self.task_bar_button(false);
        Ok(())
    }

    /// Makes the window seen again. Bringing it to the front is up to the
    /// caller. Does nothing to a window that is seen already.
    pub fn show(&self) -> windows::core::Result<()> {
        self.cloak(false)?;
        self.task_bar_button(true);
        Ok(())
    }

    /// Without the task bar's help the window still hides and comes back, so
    /// a refusal is only logged.
    fn task_bar_button(&self, on: bool) {
        // SAFETY: winit starts COM on the window's thread, and a thread without
        // it gives an error here. The window is our own.
        let done = unsafe {
            CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER).and_then(
                |bar| {
                    bar.HrInit()?;
                    if on {
                        bar.AddTab(self.0)
                    } else {
                        bar.DeleteTab(self.0)
                    }
                },
            )
        };
        if let Err(e) = done {
            tracing::warn!("The task bar button could not be changed: {e}");
        }
    }

    fn cloak(&self, on: bool) -> windows::core::Result<()> {
        let on = BOOL::from(on);
        // SAFETY: our own window, and a pointer to a BOOL with its size.
        unsafe {
            DwmSetWindowAttribute(
                self.0,
                DWMWA_CLOAK,
                std::ptr::from_ref(&on).cast(),
                std::mem::size_of::<BOOL>() as u32,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, IsWindowVisible, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        WS_VISIBLE,
    };

    fn cloaked(window: HWND) -> bool {
        let mut state = 0u32;
        // SAFETY: a window of this test, and a pointer to a u32 with its size.
        unsafe {
            DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                std::ptr::from_mut(&mut state).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        }
        .unwrap();
        state != 0
    }

    #[test]
    fn a_hidden_window_is_unseen_but_still_shown_to_windows() {
        // SAFETY: a plain window of a class the system has.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("OpenPlay test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        // SAFETY: the window above.
        let shown = || unsafe { IsWindowVisible(window) }.as_bool();
        let hideable = HideableWindow(window);

        hideable.hide().unwrap();
        // Windows paints only a window it takes as shown: without this the app
        // never reads a click on the status icon.
        assert!(shown());
        assert!(cloaked(window));

        hideable.show().unwrap();
        assert!(shown());
        assert!(!cloaked(window));
        // SAFETY: the window above, on the thread that made it.
        unsafe { DestroyWindow(window) }.unwrap();
    }
}
