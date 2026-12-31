//! The status icon on macOS (menu bar) and Windows (notification area of the
//! task bar), through `tray-icon`.
//!
//! Unlike the Linux one it lives on the window's own thread: both systems want
//! the icon made and changed on the thread that runs the event loop. So the app
//! calls [`NativeTray::pump`] once a frame, and a click comes back over the
//! same channel the Linux tray uses, followed by `request_repaint`, because a
//! hidden egui window only runs `update` when asked (on Windows not even then,
//! if it is really hidden: see `hide_windows`).
//!
//! The menu comes from `tray_model::menu`, which has no entry that answers a
//! cast request. Each built menu has its own number, and a click carries it: a
//! click on a menu that was replaced meanwhile is dropped, so it can never be
//! taken for another entry of the new one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use tracing::{info, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use openplay_ui::icon;

use super::tray_model::{
    self, native_label, parse_menu_id, MenuEntry, MenuTable, TrayCommand, TrayLink, TrayState,
};

/// The side of the icon in pixels: the menu bar's 22 points on a Retina screen,
/// and the large size of the Windows notification area.
#[cfg(target_os = "macos")]
const ICON_SIDE: u32 = 44;
#[cfg(not(target_os = "macos"))]
const ICON_SIDE: u32 = 32;

/// The icon and what it shows now. Not `Send`: it stays on the window's thread.
pub struct NativeTray {
    tray: TrayIcon,
    states: mpsc::Receiver<TrayState>,
    table: Arc<Mutex<MenuTable>>,
    shown: Option<TrayState>,
}

fn image(colour: icon::IconColour) -> Option<Icon> {
    match Icon::from_rgba(icon::pixels(colour, ICON_SIDE), ICON_SIDE, ICON_SIDE) {
        Ok(icon) => Some(icon),
        Err(e) => {
            warn!("Could not make the status icon's picture: {e}");
            None
        }
    }
}

/// Adds `entries` to a menu or a submenu through `add`, and their commands to
/// `table`.
fn fill(
    entries: Vec<MenuEntry>,
    table: &mut MenuTable,
    add: &dyn Fn(&dyn tray_icon::menu::IsMenuItem) -> tray_icon::menu::Result<()>,
) -> tray_icon::menu::Result<()> {
    for entry in entries {
        match entry {
            MenuEntry::Action { label, command } => {
                let id = table.add(command);
                add(&MenuItem::with_id(id, native_label(&label), true, None))?;
            }
            MenuEntry::Toggle {
                label,
                checked,
                command,
            } => {
                let id = table.add(command);
                let label = native_label(&label);
                add(&CheckMenuItem::with_id(id, label, true, checked, None))?;
            }
            MenuEntry::Submenu { label, entries } => {
                let submenu = Submenu::new(native_label(&label), true);
                fill(entries, table, &|item| submenu.append(item))?;
                add(&submenu)?;
            }
            MenuEntry::Separator => add(&PredefinedMenuItem::separator())?,
        }
    }
    Ok(())
}

impl NativeTray {
    /// Shows the newest state the app published, if it changed. Call it once a
    /// frame, on the window's thread.
    pub fn pump(&mut self) {
        let Some(state) = self.states.try_iter().last() else {
            return;
        };
        if self.shown.as_ref() == Some(&state) {
            return;
        }
        let menu = Menu::new();
        // The table is swapped only when the whole menu was built, so a click
        // is never read against half a table.
        let mut table = match self.table.lock() {
            Ok(table) => table.next(),
            Err(_) => return,
        };
        if let Err(e) = fill(tray_model::menu(&state), &mut table, &|item| {
            menu.append(item)
        }) {
            warn!("Could not build the status icon's menu: {e}");
            return;
        }
        if let Ok(mut current) = self.table.lock() {
            *current = table;
        }
        self.tray.set_menu(Some(Box::new(menu)));
        let tip = match tray_model::description(&state) {
            "" => "OpenPlay".to_string(),
            what => format!("OpenPlay: {what}"),
        };
        if let Err(e) = self.tray.set_tooltip(Some(tip)) {
            warn!("Could not set the status icon's text: {e}");
        }
        if self.shown.as_ref().map(|s| s.icon) != Some(state.icon) {
            if let Err(e) = self.tray.set_icon(image(state.icon)) {
                warn!("Could not change the status icon's picture: {e}");
            }
        }
        self.shown = Some(state);
    }
}

/// Makes the status icon. Call it on the window's thread once the event loop
/// runs (eframe's app creator is such a place). If the system refuses the icon
/// the link reports it as not visible, and closing the window quits as before.
pub fn start(ctx: &egui::Context) -> (TrayLink, Option<NativeTray>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (state_tx, state_rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(false));
    let link = TrayLink::new(cmd_rx, state_tx, Arc::clone(&visible));

    let builder = TrayIconBuilder::new().with_tooltip("OpenPlay");
    // On Windows a left click opens the window, as on Linux; the menu is on the
    // right button. On macOS a click on a menu bar icon opens its menu.
    #[cfg(target_os = "windows")]
    let builder = builder.with_menu_on_left_click(false);
    let builder = match image(icon::IconColour::default()) {
        Some(icon) => builder.with_icon(icon),
        None => builder,
    };
    let tray = match builder.build() {
        Ok(tray) => tray,
        Err(e) => {
            warn!("No OpenPlay status icon, so closing the window quits: {e}");
            return (link, None);
        }
    };

    let table = Arc::new(Mutex::new(MenuTable::default()));
    let clicks = Arc::clone(&table);
    let menu_tx = cmd_tx.clone();
    let menu_ctx = ctx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let Some((generation, index)) = parse_menu_id(&event.id.0) else {
            return;
        };
        let command = match clicks.lock() {
            Ok(table) => table.command(generation, index),
            Err(_) => None,
        };
        if let Some(command) = command {
            // The app has ended if this fails; nothing is left to tell.
            let _ = menu_tx.send(command);
            menu_ctx.request_repaint();
        }
    }));

    #[cfg(target_os = "windows")]
    {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // A left click opens the window. It never answers a cast request.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = cmd_tx.send(TrayCommand::OpenWindow);
                click_ctx.request_repaint();
            }
        }));
    }
    #[cfg(not(target_os = "windows"))]
    drop::<mpsc::Sender<TrayCommand>>(cmd_tx);

    visible.store(true, Ordering::Relaxed);
    info!("Status icon shown");
    (
        link,
        Some(NativeTray {
            tray,
            states: state_rx,
            table,
            shown: None,
        }),
    )
}
