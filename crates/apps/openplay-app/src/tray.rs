//! The Linux status icon: a StatusNotifierItem over D-Bus, through `ksni`.
//!
//! It runs on its own thread. Clicks go to the app over a channel followed by
//! `request_repaint`, because a hidden egui window only runs `update` when
//! asked. The app sends its state back over another channel. The menu itself
//! comes from `tray_model::menu`.
//!
//! KDE shows these icons itself. GNOME shows them only with the AppIndicator
//! extension; without a tray host the icon is not shown, this logs why, and
//! closing the window quits as it did before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use ksni::blocking::TrayMethods;
use tracing::{info, warn};

use openplay_ui::icon;

use crate::tray_model::{self, escape_label, MenuEntry, TrayCommand, TrayLink, TrayState};

/// The installed icon name, from `data/icons/hicolor/scalable/apps`.
const ICON_NAME: &str = "org.openplay.OpenPlay";

struct OpenPlayTray {
    state: TrayState,
    /// The icon in the colour of `state`, in the sizes trays use.
    pixmap: Vec<ksni::Icon>,
    commands: mpsc::Sender<TrayCommand>,
    ctx: egui::Context,
    visible: Arc<AtomicBool>,
}

impl OpenPlayTray {
    fn send(&self, command: TrayCommand) {
        // The app has ended if this fails; nothing is left to tell.
        let _ = self.commands.send(command);
        self.ctx.request_repaint();
    }
}

fn pixmap(colour: icon::IconColour) -> Vec<ksni::Icon> {
    [22, 32, 64]
        .into_iter()
        .map(|side| ksni::Icon {
            width: side as i32,
            height: side as i32,
            data: tray_model::argb(icon::pixels(colour, side)),
        })
        .collect()
}

fn to_ksni(entry: MenuEntry) -> ksni::MenuItem<OpenPlayTray> {
    use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
    match entry {
        MenuEntry::Action { label, command } => StandardItem {
            label: escape_label(&label),
            activate: Box::new(move |tray: &mut OpenPlayTray| tray.send(command.clone())),
            ..Default::default()
        }
        .into(),
        MenuEntry::Toggle {
            label,
            checked,
            command,
        } => CheckmarkItem {
            label: escape_label(&label),
            checked,
            activate: Box::new(move |tray: &mut OpenPlayTray| tray.send(command.clone())),
            ..Default::default()
        }
        .into(),
        MenuEntry::Submenu { label, entries } => SubMenu {
            label: escape_label(&label),
            submenu: entries.into_iter().map(to_ksni).collect(),
            ..Default::default()
        }
        .into(),
        MenuEntry::Separator => ksni::MenuItem::Separator,
    }
}

impl ksni::Tray for OpenPlayTray {
    fn id(&self) -> String {
        "openplay".into()
    }

    fn title(&self) -> String {
        "OpenPlay".into()
    }

    /// The installed icon has the default colour. For another one the name is
    /// left out, as a tray that finds the name does not look at the pixels.
    fn icon_name(&self) -> String {
        if self.state.icon == icon::IconColour::default() {
            ICON_NAME.into()
        } else {
            String::new()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmap.clone()
    }

    fn status(&self) -> ksni::Status {
        if self.state.cast_request {
            ksni::Status::NeedsAttention
        } else {
            ksni::Status::Active
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let description = if self.state.cast_request {
            "Someone wants to cast to this computer"
        } else if !self.state.casts.is_empty() {
            "Sharing your screen"
        } else if self.state.receiving {
            "Receiving is on"
        } else {
            ""
        };
        ksni::ToolTip {
            icon_name: ksni::Tray::icon_name(self),
            icon_pixmap: self.pixmap.clone(),
            title: "OpenPlay".into(),
            description: description.into(),
        }
    }

    /// A left click opens the window. It never answers a cast request.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCommand::OpenWindow);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        tray_model::menu(&self.state)
            .into_iter()
            .map(to_ksni)
            .collect()
    }

    fn watcher_online(&self) {
        info!("Tray host is back; closing the window hides it again");
        self.visible.store(true, Ordering::Relaxed);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        warn!(?reason, "Tray host went away; closing the window now quits");
        self.visible.store(false, Ordering::Relaxed);
        // A hidden window could not be reached any more, so bring it back.
        self.send(TrayCommand::OpenWindow);
        true
    }
}

/// Starts the status icon on its own thread. The icon may fail to appear (no
/// tray host, no D-Bus); the returned link then reports it as not visible.
pub fn start(ctx: &egui::Context) -> TrayLink {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (state_tx, state_rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(false));
    let tray = OpenPlayTray {
        state: TrayState::default(),
        pixmap: pixmap(icon::IconColour::default()),
        commands: cmd_tx,
        ctx: ctx.clone(),
        visible: Arc::clone(&visible),
    };
    let flag = Arc::clone(&visible);
    let spawned = std::thread::Builder::new()
        .name("openplay-tray".into())
        .spawn(move || run(tray, state_rx, flag));
    if let Err(e) = spawned {
        warn!(%e, "Could not start the tray thread");
    }
    TrayLink::new(cmd_rx, state_tx, visible)
}

fn run(tray: OpenPlayTray, states: mpsc::Receiver<TrayState>, visible: Arc<AtomicBool>) {
    // Inside Flatpak the sandbox does not let the app own the well-known
    // `StatusNotifierItem-PID-ID` name; ksni documents this switch for it.
    let sandboxed = std::path::Path::new("/.flatpak-info").exists();
    let handle = match tray.disable_dbus_name(sandboxed).spawn() {
        Ok(handle) => handle,
        Err(e @ (ksni::Error::Watcher(_) | ksni::Error::WontShow)) => {
            warn!(
                "No tray host found ({e}), so there is no OpenPlay status icon and closing \
                 the window quits. On GNOME, install and enable the AppIndicator extension \
                 (gnome-shell-extension-appindicator) and start OpenPlay again."
            );
            return;
        }
        Err(e) => {
            warn!("No OpenPlay status icon: {e}");
            return;
        }
    };
    visible.store(true, Ordering::Relaxed);
    info!("Status icon shown");

    // Ends when the app drops its `TrayLink`.
    for state in states {
        let update = |tray: &mut OpenPlayTray| {
            if tray.state.icon != state.icon {
                tray.pixmap = pixmap(state.icon);
            }
            tray.state = state;
        };
        if handle.update(update).is_none() {
            break;
        }
    }
    visible.store(false, Ordering::Relaxed);
    handle.shutdown().wait();
}
