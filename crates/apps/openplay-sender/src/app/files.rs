//! Quick Send in the sender's window: choosing files for the receiver of a
//! live OpenPlay cast, or for an OpenPlay receiver with no cast, and showing
//! how the sending goes.
//!
//! Choosing is all that happens here. The receiver's user is asked twice
//! before anything is saved there (`casting/openplay/files.rs`). With no
//! cast the files are chosen first and the session for them starts after
//! (`casts.rs`), so closing the chooser asks the receiver nothing.

use std::path::PathBuf;

use egui::RichText;
use openplay_ui as theme;

use super::{errors, SenderApp};
use crate::control::{CastControl, FileSend};
use crate::receiver_list::DiscoveredReceiver;

/// What the file chooser of "Quick Send" gave back, for a receiver with no cast.
pub(super) enum Chosen {
    /// The receiver it was opened for, and the files and folders chosen.
    /// None, if the person closed the chooser.
    Files(Box<DiscoveredReceiver>, Vec<PathBuf>),
    /// The chooser could not be opened.
    NoChooser,
}

impl SenderApp {
    /// Files dropped on the window go to the cast that can take files, if
    /// there is exactly one. With several, it would be a guess.
    pub(super) fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        let mut able = self
            .casts
            .iter()
            // Not a session for files only: it has its own files, chosen
            // before it began.
            .filter(|cast| !cast.files_only && cast.control.files_possible());
        match (able.next(), able.next()) {
            (Some(cast), None) => cast.control.send_files(dropped),
            (Some(_), Some(_)) => {
                self.status = "You are sharing to several screens. Press Send files on the one \
                               you mean."
                    .into();
            }
            (None, _) => {
                self.status = "Files can be dropped here while you share to a device with \
                               OpenPlay. Or choose a screen, open More options and use Quick Send."
                    .into();
            }
        }
    }

    /// "Quick Send" for the selected receiver, which has no cast: choose
    /// first, and only then is the receiver asked anything.
    pub(super) fn quick_send_row(&self, ui: &mut egui::Ui, receiver: &DiscoveredReceiver) {
        ui.horizontal_wrapped(|ui| {
            quick_send_buttons(ui, receiver, &self.quick_send_tx, self.tokio_rt.handle());
        });
    }

    /// Takes what a chooser gave back, and starts the session for the files.
    pub(super) fn poll_quick_send(&mut self) {
        while let Ok(chosen) = self.quick_send_rx.try_recv() {
            match chosen {
                // The chooser was closed with nothing chosen.
                Chosen::Files(_, paths) if paths.is_empty() => {}
                Chosen::Files(receiver, paths) => {
                    // A refusal is shown by the function itself.
                    let _ = self.start_quick_send(*receiver, paths);
                }
                Chosen::NoChooser => {
                    let raw = "The file chooser could not be opened.";
                    self.tell(errors::problem("Quick Send", raw));
                }
            }
        }
    }
}

/// The chooser buttons of [`SenderApp::quick_send_row`]. What is chosen goes
/// back to the window, which starts the session.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn quick_send_buttons(
    ui: &mut egui::Ui,
    receiver: &DiscoveredReceiver,
    chosen: &std::sync::mpsc::Sender<Chosen>,
    rt: &tokio::runtime::Handle,
) {
    for (label, folder) in [("Send files...", false), ("Send a folder...", true)] {
        if ui.button(label).clicked() {
            let receiver = Box::new(receiver.clone());
            let chosen = chosen.clone();
            // On the app's own runtime, as in `choose_buttons`.
            rt.spawn(async move {
                let answer = match choose(folder).await {
                    Ok(paths) => Chosen::Files(receiver, paths),
                    Err(e) => {
                        tracing::warn!(%e, "The file chooser could not be opened");
                        Chosen::NoChooser
                    }
                };
                // The window is gone if this fails, and nobody is waiting.
                let _ = chosen.send(answer);
            });
        }
    }
}

/// Elsewhere there is no chooser yet, and so no way to choose before a cast.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn quick_send_buttons(
    ui: &mut egui::Ui,
    _receiver: &DiscoveredReceiver,
    _chosen: &std::sync::mpsc::Sender<Chosen>,
    _rt: &tokio::runtime::Handle,
) {
    ui.label(
        RichText::new("On this system files can be sent only while you share.")
            .small()
            .color(theme::MUTED),
    );
}

/// The files line of one cast card: the buttons, or how the sending goes.
pub(super) fn files_row(ui: &mut egui::Ui, control: &CastControl, rt: &tokio::runtime::Handle) {
    let status = control.file_send();
    if !control.files_possible() && status == FileSend::Idle {
        return;
    }
    ui.separator();
    match status {
        FileSend::Idle => {
            ui.horizontal_wrapped(|ui| {
                choose_buttons(ui, control, rt);
                ui.label(RichText::new(DROP_HINT).small().color(theme::MUTED));
            });
        }
        FileSend::Preparing => waiting(ui, control, "Reading the files..."),
        FileSend::AskingReceiver => waiting(
            ui,
            control,
            "Press Allow on the other screen, for the files...",
        ),
        FileSend::WaitingForAccept => {
            waiting(ui, control, "Press Accept on the other screen...");
        }
        FileSend::Sending { sent, total } => {
            let fraction = if total == 0 {
                1.0
            } else {
                (sent as f64 / total as f64) as f32
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sending files").small());
                if ui.button("Cancel").clicked() {
                    control.cancel_files();
                }
            });
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
        }
        FileSend::Sent { files } => {
            let what = if files == 1 {
                "1 file sent".to_string()
            } else {
                format!("{files} files sent")
            };
            result(ui, control, &what, theme::SUCCESS);
        }
        FileSend::NotSent(text) if text == "Cancelled." => {
            result(ui, control, "The files were not sent.", theme::MUTED);
        }
        FileSend::NotSent(text) => result(ui, control, &errors::line(&text), theme::WARNING),
    }
}

fn waiting(ui: &mut egui::Ui, control: &CastControl, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spinner();
        ui.label(RichText::new(text).small().color(theme::MUTED));
        if ui.button("Cancel").clicked() {
            control.cancel_files();
        }
    });
}

fn result(ui: &mut egui::Ui, control: &CastControl, text: &str, colour: egui::Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(text).small().color(colour));
        if ui.button("OK").clicked() {
            control.dismiss_file_send();
        }
    });
}

/// Beside the buttons, or in their place where there is no file chooser yet.
const DROP_HINT: &str = if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
    "or drop files on this window"
} else {
    "Drop files on this window to send them"
};

/// The system's own "choose files" window: the desktop portal's on Linux.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn choose_buttons(ui: &mut egui::Ui, control: &CastControl, rt: &tokio::runtime::Handle) {
    for (label, folder) in [("Send files...", false), ("Send a folder...", true)] {
        if ui.button(label).clicked() {
            let control = control.clone();
            // On the app's own runtime: the portal connection lives with it
            // (see `start_cast`).
            rt.spawn(async move {
                match choose(folder).await {
                    Ok(paths) => control.send_files(paths),
                    Err(e) => {
                        tracing::warn!(%e, "The file chooser could not be opened");
                        control.set_file_send(FileSend::NotSent(
                            "The file chooser could not be opened. Drop the files on this \
                             window instead."
                                .into(),
                        ));
                    }
                }
            });
        }
    }
}

/// Elsewhere there is no chooser yet: files are dropped on the window.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn choose_buttons(_ui: &mut egui::Ui, _control: &CastControl, _rt: &tokio::runtime::Handle) {}

#[cfg(windows)]
use super::file_dialog::choose;
#[cfg(target_os = "macos")]
use super::file_dialog_macos::choose;

/// What the person chose. Nothing, if they closed the chooser.
#[cfg(target_os = "linux")]
async fn choose(folder: bool) -> Result<Vec<PathBuf>, ashpd::Error> {
    use ashpd::desktop::file_chooser::SelectedFiles;
    use ashpd::desktop::ResponseError;

    let request = SelectedFiles::open_file()
        .title(if folder {
            "Choose a folder to send"
        } else {
            "Choose files to send"
        })
        .accept_label("Send")
        .modal(true)
        .multiple(true)
        .directory(folder);
    match request.send().await.and_then(|chosen| chosen.response()) {
        Ok(chosen) => Ok(chosen
            .uris()
            .iter()
            .filter_map(|uri| uri.to_file_path().ok())
            .collect()),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
