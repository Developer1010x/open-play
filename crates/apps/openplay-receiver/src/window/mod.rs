//! The receiver's egui window: one file per page.
//!
//! - `waiting` — the page shown with no sender, and the failure page;
//! - `prompt` — the consent prompt and the code page, the gates a sender
//!   crosses before reaching this screen;
//! - `video` — the grid of senders' tiles, the controls over them and stats.

mod annotate;
mod layout;
mod prompt;
mod video;
mod waiting;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Color32, Vec2};
use openplay_common::AppConfig;
use openplay_signaling::ConnectionId;
use openplay_ui as theme;
use tracing::info;

use crate::net::{NetHandle, SharedStatus, Status};
use video::TileView;

/// Main window of the OpenPlay receiver.
pub struct ReceiverWindow {
    config: AppConfig,
    /// Kept so that mDNS registration and the signaling server stay alive as long
    /// as the window, and so that the consent prompt can send its answer.
    /// `None` if the network side did not start.
    net: Option<NetHandle>,
    status: Option<SharedStatus>,
    views: HashMap<ConnectionId, TileView>,
    /// Sender enlarged to the full window by a double tap, if any.
    focused: Option<ConnectionId>,
    /// Spotlight and drawing, set by the person at the board.
    board: annotate::Board,
    /// "Remember this device" checkbox on the prompt.
    remember: bool,
    show_stats: bool,
    last_pointer_move: Instant,
    /// Address to type on a sender which cannot discover us.
    local_address: Option<std::net::IpAddr>,
}

impl ReceiverWindow {
    pub fn new(
        ctx: &egui::Context,
        config: AppConfig,
        net: Option<NetHandle>,
        fullscreen: bool,
    ) -> Self {
        info!(
            name = %config.display_name,
            port = config.port,
            "Receiver window created"
        );
        theme::apply_theme(ctx);
        // The receiver is often a wall or meeting room touch screen.
        theme::apply_touch_sizes(ctx);
        if fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }

        let status = net.as_ref().map(|n| n.status());

        Self {
            config,
            net,
            status,
            views: HashMap::new(),
            focused: None,
            board: Default::default(),
            // Off: one quick Allow must not switch the code off for good.
            remember: false,
            show_stats: false,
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

    /// Whether somebody is waiting for an answer on this screen.
    pub fn wants_attention(&self) -> bool {
        matches!(
            self.current_status(),
            Status::PendingConsent { .. } | Status::ShowingCode { .. }
        )
    }

    /// Tells if anybody's screen is being shown now.
    pub fn is_showing_video(&self) -> bool {
        self.net.as_ref().is_some_and(|n| !n.tiles().is_empty())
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
        let tiles = self.net.as_ref().map(NetHandle::tiles).unwrap_or_default();
        self.handle_keys(ctx);

        self.views.retain(|id, _| tiles.iter().any(|t| t.id == *id));
        self.board.retain(&tiles);
        if !tiles.iter().any(|t| Some(t.id) == self.focused) {
            self.focused = None;
        }

        let streaming = !tiles.is_empty();
        // Black behind video, so that the side bars of a non-16:9 stream do not
        // glow on a TV.
        let fill = if streaming {
            Color32::BLACK
        } else {
            theme::BACKGROUND
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(fill))
            .show(ctx, |ui| {
                if streaming {
                    self.video_page(ui, &tiles);
                    return;
                }
                match &status {
                    Status::Waiting => self.waiting_page(ui),
                    Status::PendingConsent {
                        sender_name,
                        connection,
                    } => centred_column(ui, |ui| self.consent(ui, sender_name, *connection)),
                    Status::ShowingCode {
                        sender_name,
                        code,
                        connection,
                    } => centred_column(ui, |ui| self.code(ui, sender_name, code, *connection)),
                    Status::Failed { reason } => self.failed_page(ui, reason),
                }
            });

        if streaming
            && matches!(
                status,
                Status::PendingConsent { .. } | Status::ShowingCode { .. }
            )
        {
            self.floating_question(ctx, &status);
        }

        // Status and frames are written from signaling and GStreamer threads,
        // which cannot wake the UI. So repaint on a timer: fast while video is
        // coming, slow when idle, so a waiting receiver does not keep a core of
        // a TV box busy.
        let interval = if streaming {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(250)
        };
        ctx.request_repaint_after(interval);
    }
}
