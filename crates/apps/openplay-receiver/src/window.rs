use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Color32, RichText, Vec2};
use openplay_common::AppConfig;
use openplay_signaling::ConnectionId;
use openplay_ui as theme;
use tracing::{info, warn};

use crate::net::{NetHandle, SharedStatus, Status, Tile};

/// Controls stay over the video for this long after the mouse stops.
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(5);

/// Live numbers of one incoming cast.
#[derive(Default)]
struct Stats {
    fps: f32,
    video_kbps: f32,
    audio_kbps: f32,
}

/// What the window keeps for one sender on screen.
struct TileView {
    texture: Option<egui::TextureHandle>,
    /// Frame sequence from which the texture was made.
    sequence: u64,
    stats: Stats,
    /// Totals at the last sample, for the per-second figures.
    last_sample: (Instant, u64, u64, u64),
}

impl Default for TileView {
    fn default() -> Self {
        Self {
            texture: None,
            sequence: 0,
            stats: Stats::default(),
            last_sample: (Instant::now(), 0, 0, 0),
        }
    }
}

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
            remember: true,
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
            ui.add_space(((ui.available_width() - 320.0) / 2.0).max(0.0));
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
    fn consent(&mut self, ui: &mut egui::Ui, sender_name: &str, connection: ConnectionId) {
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
    }

    fn code(&mut self, ui: &mut egui::Ui, sender_name: &str, code: &str, connection: ConnectionId) {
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
    }

    fn decide(&self, connection: ConnectionId, accept: bool) {
        if let Some(net) = &self.net {
            net.decide(connection, accept, self.remember);
        }
    }

    fn failed_page(&mut self, ui: &mut egui::Ui, reason: &str) {
        centred_column(ui, |ui| {
            ui.label(RichText::new(&self.config.display_name).size(28.0).strong());
            ui.label(RichText::new(reason).color(theme::WARNING));
            self.view_buttons(ui);
        });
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

    /// All the senders, each in its own tile.
    fn video_page(&mut self, ui: &mut egui::Ui, tiles: &[Tile]) {
        let ctx = ui.ctx().clone();
        if ctx.input(user_is_active) {
            self.last_pointer_move = Instant::now();
        }
        let controls = self.last_pointer_move.elapsed() < CONTROLS_TIMEOUT;
        if !controls && is_fullscreen(&ctx) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        let shown: Vec<&Tile> = match tiles.iter().find(|t| Some(t.id) == self.focused) {
            Some(tile) => vec![tile],
            None => tiles.iter().collect(),
        };
        let area = ui.available_rect_before_wrap();
        for (tile, rect) in shown.iter().zip(grid(area, shown.len())) {
            self.tile(ui, tile, rect, tiles.len() > 1, controls);
        }
        if controls {
            self.control_bar(&ctx, tiles);
        }
    }

    /// One sender's video, letterboxed inside `rect`.
    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        tile: &Tile,
        rect: egui::Rect,
        many: bool,
        controls: bool,
    ) {
        let view = self.views.entry(tile.id).or_default();
        refresh_texture(ui.ctx(), tile, view);
        if self.show_stats {
            sample_stats(tile, view);
        }

        let response = ui.interact(rect, egui::Id::new(("tile", tile.id)), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let mut lines = Vec::new();
        match &view.texture {
            Some(texture) => {
                let size = texture.size_vec2();
                let scale = (rect.width() / size.x).min(rect.height() / size.y);
                painter.image(
                    texture.id(),
                    egui::Rect::from_center_size(rect.center(), size * scale),
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                if self.show_stats {
                    lines.push(format!(
                        "{:.0} x {:.0}  {:.0} fps  {:.1} Mbps",
                        size.x,
                        size.y,
                        view.stats.fps,
                        view.stats.video_kbps / 1000.0
                    ));
                    if view.stats.audio_kbps > 0.0 {
                        lines.push(format!("audio {:.0} kbps", view.stats.audio_kbps));
                    }
                }
            }
            // Joined, but the first frame is still on the way.
            None => {
                let state = if tile.connected {
                    "Receiving from"
                } else {
                    "Connecting to"
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{state} {}...", tile.sender_name),
                    egui::FontId::proportional(18.0),
                    theme::MUTED,
                );
            }
        }
        if many {
            lines.insert(0, tile.sender_name.clone());
        }
        if !lines.is_empty() {
            let galley = painter.layout_no_wrap(
                lines.join("\n"),
                egui::FontId::proportional(14.0),
                theme::TEXT,
            );
            let at = rect.left_top() + Vec2::splat(10.0);
            painter.rect_filled(
                egui::Rect::from_min_size(at, galley.size()).expand(6.0),
                6.0,
                Color32::from_black_alpha(190),
            );
            painter.galley(at, galley, theme::TEXT);
        }

        if many && controls {
            let corner = egui::Rect::from_min_size(
                rect.right_top() + egui::vec2(-150.0, 8.0),
                egui::vec2(142.0, theme::TOUCH_TARGET),
            );
            if ui.put(corner, egui::Button::new("Disconnect")).clicked() {
                self.disconnect(tile.id);
            }
        }

        if response.double_clicked() {
            if many {
                self.focused = match self.focused {
                    Some(_) => None,
                    None => Some(tile.id),
                };
            } else {
                toggle_fullscreen(ui.ctx());
            }
        }
    }

    /// The buttons which come up on touch or mouse movement.
    fn control_bar(&mut self, ctx: &egui::Context, tiles: &[Tile]) {
        overlay(
            ctx,
            "controls",
            egui::Align2::CENTER_BOTTOM,
            [0.0, -16.0],
            |ui| {
                ui.horizontal(|ui| {
                    if let [only] = tiles {
                        ui.label(RichText::new(&only.sender_name).strong());
                        if ui.button("Disconnect").clicked() {
                            self.disconnect(only.id);
                        }
                        ui.separator();
                    } else if self.focused.is_some() && ui.button("Show all").clicked() {
                        self.focused = None;
                    }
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

    fn disconnect(&self, connection: ConnectionId) {
        if let Some(net) = &self.net {
            net.disconnect(connection);
        }
    }

    /// The prompt or the code, floating over the videos already on screen.
    fn floating_question(&mut self, ctx: &egui::Context, status: &Status) {
        egui::Window::new("question")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.vertical_centered(|ui| match status {
                    Status::PendingConsent {
                        sender_name,
                        connection,
                    } => self.consent(ui, sender_name, *connection),
                    Status::ShowingCode {
                        sender_name,
                        code,
                        connection,
                    } => self.code(ui, sender_name, code, *connection),
                    _ => {}
                });
            });
    }
}

/// Uploads the newest decoded frame, if it is not already shown.
///
/// The frame is taken out of the slot and converted after releasing the lock,
/// so the decoder thread never waits for the UI.
fn refresh_texture(ctx: &egui::Context, tile: &Tile, view: &mut TileView) {
    let frame = {
        let Ok(mut slot) = tile.frame.lock() else {
            return;
        };
        if slot.sequence == view.sequence {
            return;
        }
        view.sequence = slot.sequence;
        slot.frame.take()
    };
    let Some(frame) = frame else { return };

    // Video has no transparency, so the cheaper premultiplied conversion gives
    // the same picture.
    let image = egui::ColorImage::from_rgba_premultiplied(
        [frame.width as usize, frame.height as usize],
        &frame.rgba,
    );
    match &mut view.texture {
        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
        None => {
            let name = format!("video-{}", tile.id);
            view.texture = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR));
        }
    }
}

/// Calculates the per-second figures, once a second.
fn sample_stats(tile: &Tile, view: &mut TileView) {
    let elapsed = view.last_sample.0.elapsed();
    if elapsed < Duration::from_secs(1) {
        return;
    }
    let Some(counters) = &tile.counters else {
        return;
    };
    let now = (
        Instant::now(),
        counters.frames(),
        counters.video_bytes(),
        counters.audio_bytes(),
    );
    let seconds = elapsed.as_secs_f32();
    let per_second = |new: u64, old: u64| new.saturating_sub(old) as f32 / seconds;
    view.stats = Stats {
        fps: per_second(now.1, view.last_sample.1),
        video_kbps: per_second(now.2, view.last_sample.2) * 8.0 / 1000.0,
        audio_kbps: per_second(now.3, view.last_sample.3) * 8.0 / 1000.0,
    };
    view.last_sample = now;
}

/// Splits `area` into `count` tiles: side by side for two, then rows of two,
/// then rows of three. A tall window stacks two instead.
fn grid(area: egui::Rect, count: usize) -> Vec<egui::Rect> {
    const GAP: f32 = 4.0;
    let columns = match count {
        0 | 1 => 1,
        2 if area.height() > area.width() => 1,
        2..=4 => 2,
        _ => 3,
    };
    let rows = count.div_ceil(columns).max(1);
    let size = egui::vec2(
        (area.width() - GAP * (columns - 1) as f32) / columns as f32,
        (area.height() - GAP * (rows - 1) as f32) / rows as f32,
    );
    (0..count)
        .map(|i| {
            let step = egui::vec2((i % columns) as f32, (i / columns) as f32);
            egui::Rect::from_min_size(area.min + step * (size + egui::Vec2::splat(GAP)), size)
        })
        .collect()
}

/// Whether the mouse moved or the screen was touched. A quick tap can press and
/// lift within one frame, so checking only "is it down now" is not enough.
fn user_is_active(input: &egui::InputState) -> bool {
    input.pointer.delta() != Vec2::ZERO
        || input.pointer.any_down()
        || input.pointer.any_pressed()
        || input.pointer.any_released()
        || input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Touch { .. }))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn active_after(events: Vec<egui::Event>) -> bool {
        let ctx = egui::Context::default();
        let mut active = false;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| active = ctx.input(user_is_active));
        active
    }

    #[test]
    fn tiles_never_overlap_and_stay_inside_the_window() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        for count in 1..=5 {
            let tiles = grid(area, count);
            assert_eq!(tiles.len(), count);
            for (i, a) in tiles.iter().enumerate() {
                assert!(area.expand(0.5).contains_rect(*a), "{count}: {a:?}");
                for b in &tiles[i + 1..] {
                    assert!(!a.shrink(1.0).intersects(*b), "{count}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_quick_tap_brings_up_the_controls() {
        let button = |pressed| egui::Event::PointerButton {
            pos: egui::pos2(100.0, 100.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(active_after(vec![button(true), button(false)]));
        assert!(!active_after(vec![]));
    }
}
