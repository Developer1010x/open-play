//! "Play a file on a TV": DLNA MediaRenderers found with SSDP, shown under the
//! receiver list, each with a path box and Play/Pause/Stop.
//!
//! There is no native file dialog in the workspace, so the file is chosen by
//! typing or pasting its path, or by dropping it on the window.

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use egui::{Color32, RichText};
use openplay_dlna::{mime_for_path, Command, MediaSession, Phase, Renderer};
use openplay_ui as theme;

use super::SenderApp;

const BADGE: &str = "TV (media)";
const BADGE_COLOUR: Color32 = Color32::from_rgb(190, 120, 255);
/// How long each SSDP search listens, and how often one runs.
const SEARCH_WAIT: Duration = Duration::from_secs(3);
const SEARCH_EVERY: Duration = Duration::from_secs(30);

/// DLNA state of the sender window.
pub(super) struct MediaState {
    renderers: Vec<Renderer>,
    found_rx: std_mpsc::Receiver<Vec<Renderer>>,
    /// UDN of the TV whose controls are open.
    open: Option<String>,
    path_input: String,
    error: Option<String>,
    /// The file playing now, and on which TV (by UDN).
    session: Option<(String, MediaSession)>,
}

impl MediaState {
    /// Starts searching for renderers in the background, every 30 seconds.
    pub(super) fn start(rt: &tokio::runtime::Runtime) -> Self {
        let (tx, found_rx) = std_mpsc::channel();
        rt.spawn(async move {
            loop {
                let found = openplay_dlna::discover_renderers(SEARCH_WAIT).await;
                if tx.send(found).is_err() {
                    break;
                }
                tokio::time::sleep(SEARCH_EVERY).await;
            }
        });
        Self {
            renderers: Vec::new(),
            found_rx,
            open: None,
            path_input: String::new(),
            error: None,
            session: None,
        }
    }

    pub(super) fn poll(&mut self) {
        while let Ok(found) = self.found_rx.try_recv() {
            self.renderers = found;
        }
    }

    pub(super) fn has_renderers(&self) -> bool {
        !self.renderers.is_empty()
    }
}

impl SenderApp {
    /// The TV rows, drawn at the end of the receiver list.
    pub(super) fn media_rows(&mut self, ui: &mut egui::Ui) {
        let dropped: Option<PathBuf> = ui
            .ctx()
            .input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        let rt = self.tokio_rt.handle().clone();
        let m = &mut self.media;
        if let Some(path) = dropped {
            m.path_input = path.display().to_string();
        }

        let mut toggle = None;
        for renderer in &m.renderers {
            let is_open = m.open.as_deref() == Some(renderer.udn.as_str());
            let border = if is_open {
                theme::ACCENT
            } else {
                theme::BORDER
            };
            let row = egui::Frame::none()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, border))
                .rounding(10.0)
                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Only the name line toggles the row; a click on the whole
                    // frame would also swallow clicks on the buttons inside it.
                    let header = ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(&renderer.name).strong());
                            ui.label(
                                RichText::new("Plays a video or music file")
                                    .small()
                                    .color(theme::MUTED),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::badge(ui, BADGE, BADGE_COLOUR);
                        });
                    });
                    // Its own id, as for a receiver's row, to keep the focus.
                    let id = header.response.id.with("toggle");
                    let header = ui
                        .interact(header.response.rect, id, egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    // Plain labels say nothing to a screen reader.
                    header.widget_info(|| {
                        let text = format!("{}, plays a video or music file", renderer.name);
                        let kind = egui::WidgetType::CollapsingHeader;
                        egui::WidgetInfo::selected(kind, true, is_open, text)
                    });
                    if header.has_focus() {
                        let stroke = egui::Stroke::new(2.0_f32, theme::TEXT);
                        ui.painter().rect_stroke(header.rect, 4.0, stroke);
                    }
                    let clicked = header.clicked();
                    if is_open {
                        ui.add_space(6.0);
                        controls(
                            ui,
                            renderer,
                            &rt,
                            &mut m.path_input,
                            &mut m.error,
                            &mut m.session,
                        );
                    }
                    clicked
                });
            if row.inner {
                toggle = Some(renderer.udn.clone());
            }
        }
        if let Some(udn) = toggle {
            m.error = None;
            m.open = if m.open.as_deref() == Some(udn.as_str()) {
                None
            } else {
                Some(udn)
            };
        }
    }
}

/// Path box and buttons for one TV.
fn controls(
    ui: &mut egui::Ui,
    renderer: &Renderer,
    rt: &tokio::runtime::Handle,
    path_input: &mut String,
    error: &mut Option<String>,
    session: &mut Option<(String, MediaSession)>,
) {
    let mut close = false;
    if let Some((udn, s)) = session.as_ref() {
        if *udn == renderer.udn {
            let phase = s.phase();
            ui.horizontal(|ui| {
                ui.label(phase_text(&phase));
                if phase.is_over() {
                    close = ui.button("Close").clicked();
                    return;
                }
                if matches!(phase, Phase::Paused) {
                    if ui.button("Play").clicked() {
                        s.send(Command::Play);
                    }
                } else if ui.button("Pause").clicked() {
                    s.send(Command::Pause);
                }
                if ui.button("Stop").clicked() {
                    s.send(Command::Stop);
                }
            });
            if close {
                *session = None;
            }
            return;
        }
        if !s.phase().is_over() {
            ui.label(
                RichText::new("A file is already playing on another TV. Stop it first.")
                    .color(theme::MUTED),
            );
            return;
        }
    }

    ui.label(RichText::new("File to play (type a path, or drop a file here)").small());
    ui.add(egui::TextEdit::singleline(path_input).desired_width(f32::INFINITY));
    if ui.button("Play a file…").clicked() {
        let path = PathBuf::from(path_input.trim());
        if !path.is_file() {
            *error = Some("That file does not exist.".into());
        } else if mime_for_path(&path).is_none() {
            *error = Some("That is not a video, music or picture file this can send.".into());
        } else {
            *error = None;
            let s = MediaSession::spawn(rt, renderer.clone(), path);
            *session = Some((renderer.udn.clone(), s));
        }
    }
    if let Some(e) = error {
        ui.label(RichText::new(e.as_str()).color(theme::DANGER));
    }
}

fn phase_text(phase: &Phase) -> String {
    match phase {
        Phase::Starting => "Sending to the TV…".into(),
        Phase::Buffering => "Loading…".into(),
        Phase::Playing => "Playing".into(),
        Phase::Paused => "Paused".into(),
        Phase::Ended(why) => why.clone(),
        Phase::Failed(why) => format!("Could not play: {why}"),
    }
}
