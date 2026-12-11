use std::time::{Duration, Instant};

use egui::{Color32, RichText, Vec2};
use openplay_common::AppConfig;
use openplay_signaling::ConnectionId;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::net::{NetHandle, SharedFrame, SharedStatus, Status};

/// Controls stay over the video for this long after the mouse stops.
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(3);

/// Live figures of the incoming cast.
#[derive(Default)]
struct Stats {
    fps: f32,
    video_kbps: f32,
    audio_kbps: f32,
}

/// Main window of the OpenPlay receiver.
pub struct ReceiverWindow {
    config: AppConfig,
    /// Kept so that mDNS registration and the signaling server stay alive as long
    /// as the window, and so that the consent prompt can send its answer.
    /// `None` if the network side did not start.
    net: Option<NetHandle>,
    status: Option<SharedStatus>,
    frame: Option<SharedFrame>,
    /// Video texture, and the frame sequence from which it was made.
    texture: Option<egui::TextureHandle>,
    texture_sequence: u64,
    /// "Remember this device" checkbox on the prompt.
    remember: bool,
    show_stats: bool,
    stats: Stats,
    /// Totals at the previous sample, for per-second figures.
    last_sample: (Instant, u64, u64, u64),
    last_pointer_move: Instant,
    /// Address to type on a sender which cannot discover us.
    local_address: Option<std::net::IpAddr>,
}

impl ReceiverWindow {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        net: Option<NetHandle>,
        fullscreen: bool,
    ) -> Self {
        info!(
            name = %config.display_name,
            port = config.port,
            "Receiver window created"
        );
        theme::apply_theme(&cc.egui_ctx);
        if fullscreen {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }

        let status = net.as_ref().map(|n| n.status());
        let frame = net.as_ref().map(|n| n.frame());

        Self {
            config,
            net,
            status,
            frame,
            texture: None,
            texture_sequence: 0,
            remember: true,
            show_stats: false,
            stats: Stats::default(),
            last_sample: (Instant::now(), 0, 0, 0),
            last_pointer_move: Instant::now(),
            local_address: local_address(),
        }
    }

    /// Reads the shared status. Shows a failure if the network side never started
    /// or the lock is poisoned.
    fn current_status(&self) -> Status {
        match &self.status {
            Some(shared) => shared
                .lock()
                .map(|s| s.clone())
                .unwrap_or_else(|_| Status::Failed {
                    reason: "Status unavailable".to_string(),
                }),
            None => Status::Failed {
                reason: "Discovery and signaling failed to start — see the log".to_string(),
            },
        }
    }

    /// F11 or F toggles fullscreen, Esc exits it, S shows stats.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (toggle, leave, stats) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::F11) || i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::S),
            )
        });
        if toggle {
            toggle_fullscreen(ctx);
        }
        if leave && is_fullscreen(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if stats {
            self.show_stats = !self.show_stats;
        }
    }

    /// Page shown when no sender is connected.
    fn waiting_page(&mut self, ui: &mut egui::Ui) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(&self.config.display_name).size(34.0).strong());
            ui.label(
                RichText::new("Ready to cast")
                    .size(16.0)
                    .color(theme::SUCCESS),
            );
            ui.add_space(8.0);
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label("Pick this name in OpenPlay on the other computer.");
                    let address = self
                        .local_address
                        .map_or_else(|| "this computer".to_string(), |ip| ip.to_string());
                    ui.label(
                        RichText::new(format!(
                            "Not listed there? Add {address}, port {}",
                            self.config.port
                        ))
                        .small()
                        .color(theme::MUTED),
                    );
                });
            });
            ui.add_space(8.0);
            self.view_buttons(ui);
            self.forget_button(ui);
        });
    }

    fn view_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Keep the two buttons in the centre.
            ui.add_space(((ui.available_width() - 214.0) / 2.0).max(0.0));
            let label = if is_fullscreen(ui.ctx()) {
                "Leave fullscreen (Esc)"
            } else {
                "Fullscreen (F11)"
            };
            if ui.button(label).clicked() {
                toggle_fullscreen(ui.ctx());
            }
            if ui
                .selectable_label(self.show_stats, "Show stats (S)")
                .clicked()
            {
                self.show_stats = !self.show_stats;
            }
        });
    }

    fn forget_button(&self, ui: &mut egui::Ui) {
        let Some(net) = &self.net else { return };
        let count = net.paired().count();
        if count > 0
            && ui
                .button(format!("Forget remembered devices ({count})"))
                .clicked()
        {
            if let Err(e) = net.paired().forget_all() {
                warn!("Could not forget the remembered devices: {e}");
            }
        }
    }

    /// Approval prompt.
    ///
    /// This is the first gate between a stranger on the network and this screen, so
    /// it shows the sender's name and by default nothing happens. Approval must
    /// always be a clear action by a person, never a timeout which accepts. The code
    /// check comes after this.
    fn consent_page(&mut self, ui: &mut egui::Ui, sender_name: &str, connection: ConnectionId) {
        centred_column(ui, |ui| {
            ui.label(
                RichText::new("Allow this device to cast?")
                    .size(24.0)
                    .strong(),
            );
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(sender_name)
                            .size(26.0)
                            .strong()
                            .color(theme::ACCENT),
                    );
                    ui.label(
                        RichText::new(
                            "The name is chosen by the sender. Allow only a device you know.",
                        )
                        .small()
                        .color(theme::MUTED),
                    );
                });
            });
            ui.checkbox(
                &mut self.remember,
                "Remember this device (no code next time)",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let button = Vec2::new(140.0, 42.0);
                ui.add_space(((ui.available_width() - 2.0 * button.x - 16.0) / 2.0).max(0.0));
                if theme::primary_button(ui, "Allow", theme::SUCCESS, button, true).clicked() {
                    self.decide(connection, true);
                }
                ui.add_space(8.0);
                if theme::primary_button(ui, "Deny", theme::DANGER, button, true).clicked() {
                    self.decide(connection, false);
                }
            });
        });
    }

    fn code_page(
        &mut self,
        ui: &mut egui::Ui,
        sender_name: &str,
        code: &str,
        connection: ConnectionId,
    ) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(format!("Type this code on {sender_name}")).size(20.0));
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    // Space in the middle so the code is easy to read from a distance.
                    let (first, second) = code.split_at(code.len() / 2);
                    ui.label(
                        RichText::new(format!("{first} {second}"))
                            .monospace()
                            .size(64.0)
                            .strong(),
                    );
                });
            });
            if ui.button("Cancel").clicked() {
                self.decide(connection, false);
            }
        });
    }

    fn decide(&self, connection: ConnectionId, accept: bool) {
        if let Some(net) = &self.net {
            net.decide(connection, accept, self.remember);
        }
    }

    /// Short status line while the media session is being set up.
    fn negotiating_page(&self, ui: &mut egui::Ui, sender_name: &str) {
        centred_column(ui, |ui| {
            ui.add(egui::Spinner::new().size(32.0));
            ui.label(
                RichText::new(format!("Connecting to {sender_name}..."))
                    .size(18.0)
                    .color(theme::SUCCESS),
            );
        });
    }

    fn failed_page(&mut self, ui: &mut egui::Ui, reason: &str) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(&self.config.display_name).size(28.0).strong());
            ui.label(RichText::new(reason).color(theme::WARNING));
            self.view_buttons(ui);
        });
    }

    /// Uploads the latest decoded frame, if not already shown.
    ///
    /// We take the frame out and convert it after releasing the lock, so the decoder
    /// thread never waits for the UI.
    fn refresh_texture(&mut self, ctx: &egui::Context) {
        let Some(shared) = &self.frame else { return };
        let frame = {
            let Ok(mut slot) = shared.lock() else { return };
            if slot.sequence == self.texture_sequence {
                return;
            }
            self.texture_sequence = slot.sequence;
            slot.frame.take()
        };

        // New sequence number but no frame means the session has ended.
        let Some(frame) = frame else {
            self.texture = None;
            return;
        };
        // Video has no transparency, so the cheaper premultiplied conversion gives
        // the same picture.
        let image = egui::ColorImage::from_rgba_premultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        match &mut self.texture {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("openplay-video", image, egui::TextureOptions::LINEAR));
            }
        }
    }

    /// Draws the incoming video with letterboxing, to keep the aspect ratio.
    fn video_page(&mut self, ui: &mut egui::Ui, sender_name: &str) {
        self.refresh_texture(ui.ctx());
        let Some(texture) = &self.texture else {
            // Connected, but first frame is yet to come.
            centred_column(ui, |ui| {
                ui.add(egui::Spinner::new().size(32.0));
                ui.label(
                    RichText::new(format!("Receiving from {sender_name}...")).color(theme::MUTED),
                );
            });
            return;
        };

        let available = ui.available_size();
        let size = texture.size_vec2();
        let scale = (available.x / size.x).min(available.y / size.y);
        let video = ui
            .centered_and_justified(|ui| {
                ui.add(
                    egui::Image::new(texture)
                        .fit_to_exact_size(size * scale)
                        .sense(egui::Sense::click()),
                )
            })
            .inner;
        if video.double_clicked() {
            toggle_fullscreen(ui.ctx());
        }
        self.video_overlays(ui.ctx(), sender_name, size);
    }

    /// Stats box, and the controls which appear on mouse movement.
    fn video_overlays(&mut self, ctx: &egui::Context, sender_name: &str, size: Vec2) {
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) {
            self.last_pointer_move = Instant::now();
        }
        let controls = self.last_pointer_move.elapsed() < CONTROLS_TIMEOUT;
        if !controls && is_fullscreen(ctx) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        if self.show_stats {
            self.sample_stats();
            overlay(ctx, "stats", egui::Align2::LEFT_TOP, [12.0, 12.0], |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 20.0;
                    theme::stat(ui, &format!("{:.0} x {:.0}", size.x, size.y), "picture");
                    theme::stat(ui, &format!("{:.0}", self.stats.fps), "frames / s");
                    theme::stat(
                        ui,
                        &format!("{:.1}", self.stats.video_kbps / 1000.0),
                        "video Mbps",
                    );
                    if self.stats.audio_kbps > 0.0 {
                        theme::stat(ui, &format!("{:.0}", self.stats.audio_kbps), "audio kbps");
                    }
                });
            });
        }

        if controls {
            overlay(
                ctx,
                "controls",
                egui::Align2::CENTER_BOTTOM,
                [0.0, -16.0],
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(sender_name).strong());
                        ui.separator();
                        if ui.button("Fullscreen (F11)").clicked() {
                            toggle_fullscreen(ui.ctx());
                        }
                        if ui.selectable_label(self.show_stats, "Stats (S)").clicked() {
                            self.show_stats = !self.show_stats;
                        }
                    });
                },
            );
        }
    }

    /// Calculates per-second figures, once a second.
    fn sample_stats(&mut self) {
        let elapsed = self.last_sample.0.elapsed();
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let Some(counters) = self.net.as_ref().and_then(NetHandle::counters) else {
            return;
        };
        let now = (
            Instant::now(),
            counters.frames(),
            counters.video_bytes(),
            counters.audio_bytes(),
        );
        let seconds = elapsed.as_secs_f32();
        // A new session counts from zero again, so do not go below zero.
        let per_second = |new: u64, old: u64| new.saturating_sub(old) as f32 / seconds;
        self.stats = Stats {
            fps: per_second(now.1, self.last_sample.1),
            video_kbps: per_second(now.2, self.last_sample.2) * 8.0 / 1000.0,
            audio_kbps: per_second(now.3, self.last_sample.3) * 8.0 / 1000.0,
        };
        self.last_sample = now;
    }
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

fn toggle_fullscreen(ctx: &egui::Context) {
    let next = !is_fullscreen(ctx);
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(next));
}

/// Column in the middle of the window, with a comfortable reading width.
fn centred_column(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().min(520.0);
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.18);
        ui.allocate_ui_with_layout(
            Vec2::new(width, 0.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                contents(ui);
            },
        );
    });
}

/// Semi-transparent box over the video.
fn overlay(
    ctx: &egui::Context,
    id: &str,
    corner: egui::Align2,
    offset: [f32; 2],
    contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Area::new(egui::Id::new(id))
        .anchor(corner, offset)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(Color32::from_black_alpha(190))
                .rounding(10.0)
                .inner_margin(egui::Margin::symmetric(14.0, 8.0))
                .show(ui, contents);
        });
}

/// This machine's network address. Connecting a UDP socket does not send
/// anything, it only makes the OS choose the outgoing interface.
fn local_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

impl eframe::App for ReceiverWindow {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let status = self.current_status();
        self.handle_keys(ctx);

        let streaming = matches!(status, Status::Streaming { .. });
        // Black behind video, so side bars of a non-16:9 stream do not glow on a TV.
        let fill = if streaming {
            Color32::BLACK
        } else {
            theme::BACKGROUND
        };
        if !streaming {
            self.texture = None;
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(fill))
            .show(ctx, |ui| match &status {
                Status::Waiting => self.waiting_page(ui),
                Status::PendingConsent {
                    sender_name,
                    connection,
                } => self.consent_page(ui, sender_name, *connection),
                Status::ShowingCode {
                    sender_name,
                    code,
                    connection,
                } => self.code_page(ui, sender_name, code, *connection),
                Status::Negotiating { sender_name } => self.negotiating_page(ui, sender_name),
                Status::Streaming { sender_name } => self.video_page(ui, sender_name),
                Status::Failed { reason } => self.failed_page(ui, reason),
            });

        // Signaling and GStreamer threads write the status and frame slots, and
        // they cannot wake the UI. So repaint on a timer: fast when video is coming,
        // slow when idle so that a waiting receiver does not keep a core busy on a TV
        // box.
        let interval = if streaming {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(250)
        };
        ctx.request_repaint_after(interval);
    }
}
