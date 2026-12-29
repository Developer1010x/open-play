//! Quick Send in the sender's window: choosing files for the receiver of a
//! live OpenPlay cast, and showing how the sending goes.
//!
//! Choosing is all that happens here. The receiver's user is asked twice
//! before anything is saved there (`casting/openplay/files.rs`).

use std::path::PathBuf;

use egui::RichText;
use openplay_ui as theme;

use super::SenderApp;
use crate::control::{CastControl, FileSend};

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
            .filter(|cast| cast.control.files_possible());
        match (able.next(), able.next()) {
            (Some(cast), None) => cast.control.send_files(dropped),
            (Some(_), Some(_)) => {
                self.status =
                    "Several casts can take files. Use \"Send files\" on the one you mean.".into();
            }
            (None, _) => {
                self.status =
                    "Files can be sent only during a cast to an OpenPlay receiver.".into();
            }
        }
    }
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
            ui.horizontal(|ui| {
                choose_buttons(ui, control, rt);
                ui.label(RichText::new(DROP_HINT).small().color(theme::MUTED));
            });
        }
        FileSend::Preparing => waiting(ui, control, "Reading the files..."),
        FileSend::AskingReceiver => waiting(
            ui,
            control,
            "Waiting for Allow to be pressed on the receiver, for files...",
        ),
        FileSend::WaitingForAccept => {
            waiting(
                ui,
                control,
                "Waiting for Accept to be pressed on the receiver...",
            );
        }
        FileSend::Sending { sent, total } => {
            let fraction = if total == 0 {
                1.0
            } else {
                (sent as f64 / total as f64) as f32
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sending files").small());
                if ui.small_button("Cancel").clicked() {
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
        FileSend::NotSent(text) => result(ui, control, &text, theme::WARNING),
    }
}

fn waiting(ui: &mut egui::Ui, control: &CastControl, text: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new(text).small().color(theme::MUTED));
        if ui.small_button("Cancel").clicked() {
            control.cancel_files();
        }
    });
}

fn result(ui: &mut egui::Ui, control: &CastControl, text: &str, colour: egui::Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(text).small().color(colour));
        if ui.small_button("OK").clicked() {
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
