//! The receiver's egui window.
//!
//! - `waiting` — the page shown with no sender, and the failure page;
//! - `errors` — what those pages say when something went wrong;
//! - `page` — the column, the text sizes and the question frame they share;
//! - `prompt` — the consent prompt and the code page, the gates a sender
//!   crosses before reaching this screen;
//! - `video` — the grid of senders' tiles, the controls over them and stats;
//! - `layout` — where the tiles go;
//! - `annotate` — drawing over the video;
//! - `captions` — the caption toggle and band (feature `captions`; an engine
//!   only with `captions-whisper`);
//! - `files`, `clipboard`, `phone`, `link` — the questions and panels of the abilities;
//! - `question` — which question is on screen;
//! - `apple`, `apple_rx` — the two receivers for iPhones and Macs (UxPlay,
//!   Linux only, and OpenPlay's own);
//! - `reach` — receiving through a relay;
//! - `netaddr` — the address to show for adding this receiver by hand;
//! - `actions` — what shortcuts and the tray do here;
//! - `room` — room mode: the admin PIN lock and the idle dimming.

mod actions;
mod annotate;
#[cfg(target_os = "linux")]
mod apple;
mod apple_rx;
#[cfg(feature = "captions")]
mod captions;
mod clipboard;
mod errors;
mod files;
mod layout;
mod link;
mod netaddr;
mod page;
#[cfg(test)]
mod page_tests;
mod phone;
mod prompt;
mod question;
mod reach;
mod room;
#[cfg(any(test, feature = "probe"))]
pub mod scenes;
mod video;
mod waiting;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{Color32, Vec2};
use openplay_common::AppConfig;
use openplay_signaling::ConnectionId;
use openplay_ui as theme;
use tracing::{error, info};

use crate::net::{NetHandle, SharedStatus, Status};
use room::RoomLock;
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
    /// Sender shown as a second screen: alone, fullscreen and pixel for pixel.
    /// Chosen here, since the session request does not say that a cast is a
    /// Second Screen.
    second_screen: Option<ConnectionId>,
    /// Spotlight and drawing, set by the person at the board.
    board: annotate::Board,
    /// Every Allow or Deny given, for the tests.
    #[cfg(test)]
    decisions: Vec<(ConnectionId, bool)>,
    /// "Remember this device" checkbox on the prompt.
    remember: bool,
    /// Shared Clipboard: a pending "Send clipboard" and what to tell the person.
    clipboard: clipboard::ClipboardPanel,
    /// Touch control, Camera Link, Notice Sync, Pick Up: a sentence shown for
    /// a while.
    phone_note: Option<(String, Instant)>,
    /// Pick Up: links typed here and not sent yet.
    link_drafts: link::Drafts,
    /// The one question on screen.
    questions: question::QuestionSlot,
    show_stats: bool,
    /// The sections of the waiting page and of the page of a fault that are open.
    open: waiting::Sections,
    /// "More" on the bar over the picture is open.
    bar_more: bool,
    /// Why the network side did not start, as the program words it.
    start_error: Option<String>,
    /// Reach: the switch, and what is typed for it.
    reach: reach::ReachPanel,
    last_pointer_move: Instant,
    /// Address to type on a sender which cannot discover us.
    local_address: Option<std::net::IpAddr>,
    /// A VPN address (Tailscale/WireGuard), for a sender on another network.
    vpn_address: Option<std::net::IpAddr>,
    /// Shortcuts, settings and opening animation; `None` inside the PC app.
    shell: Option<theme::Shell>,
    /// Room mode, when it is on and has a PIN.
    room: Option<RoomLock>,
    /// Why room mode was asked for and not started.
    room_refused: Option<&'static str>,
    /// Off until the person ticks "Receive from iPhone or Mac".
    #[cfg(target_os = "linux")]
    apple: apple::ApplePanel,
    /// Off until the person ticks OpenPlay's own iPhone and Mac receiver.
    apple_rx: apple_rx::AppleRxPanel,
    /// Live captions. `None` unless the app gave a provider, which it does only
    /// with `captions-whisper`. Session only.
    #[cfg(feature = "captions")]
    captions: Option<crate::captions::CaptionHub>,
    #[cfg(feature = "captions")]
    caption_size: captions::TextSize,
    /// The "Download model" step. `None` unless the app gave an installer too.
    #[cfg(feature = "captions")]
    model_setup: Option<crate::captions_model::ModelSetup>,
}

impl ReceiverWindow {
    /// Builds the window. `net` is `None` when the network side did not start.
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
        let apple_rx = apple_rx::AppleRxPanel::new(net.as_ref());

        Self {
            config,
            net,
            status,
            views: HashMap::new(),
            focused: None,
            second_screen: None,
            board: Default::default(),
            #[cfg(test)]
            decisions: Vec::new(),
            // Off: one quick Allow must not switch the code off for good.
            remember: false,
            clipboard: Default::default(),
            phone_note: None,
            link_drafts: Default::default(),
            questions: Default::default(),
            show_stats: false,
            open: Default::default(),
            bar_more: false,
            start_error: None,
            reach: Default::default(),
            last_pointer_move: Instant::now(),
            local_address: local_address(),
            vpn_address: netaddr::vpn_address(),
            shell: None,
            room: None,
            room_refused: None,
            #[cfg(target_os = "linux")]
            apple: apple::ApplePanel::new(),
            apple_rx,
            #[cfg(feature = "captions")]
            captions: None,
            #[cfg(feature = "captions")]
            caption_size: Default::default(),
            #[cfg(feature = "captions")]
            model_setup: None,
        }
    }

    /// Says why the network side did not start, for a window built without it.
    /// The page tells what to do; `error` itself is under "Details".
    pub fn with_start_error(mut self, error: Option<String>) -> Self {
        self.start_error = error;
        self
    }

    /// Turns on room mode if the config asks for it. Only the receive-only
    /// binary calls this. Without a PIN it refuses, rather than lock the
    /// screen with no way out, and says so on the waiting page.
    pub fn with_room_mode(mut self, ctx: &egui::Context) -> Self {
        if !self.config.room_mode {
            return self;
        }
        if self.config.room_admin_pin.is_empty() {
            error!("room_mode is on but room_admin_pin is not set: room mode is off");
            self.room_refused = Some("Room mode is off: no admin PIN is set in the settings file.");
            return self;
        }
        info!("Room mode on");
        self.room = Some(RoomLock::new(
            self.config.room_admin_pin.clone(),
            Instant::now(),
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        self
    }

    /// Reads the shared status. Shows a failure if the network side never started
    /// or the lock is poisoned.
    fn current_status(&self) -> Status {
        match &self.status {
            Some(shared) => shared
                .lock()
                .map(|s| s.clone())
                .unwrap_or_else(|_| Status::Failed {
                    reason: errors::STATUS_UNAVAILABLE.to_string(),
                }),
            None => Status::Failed {
                reason: self.start_error.clone().unwrap_or_default(),
            },
        }
    }

    /// The shortcuts, and Esc. Esc says no to the `question` on screen; with
    /// none it leaves fullscreen. In locked room mode Esc, F11 and F open the
    /// PIN pad instead. Esc on a second
    /// screen also ends that cast: the sender's windows on it come back only
    /// when its virtual monitor goes away.
    fn handle_keys(&mut self, ctx: &egui::Context, question: Option<question::Question>) {
        let locked = self.room.as_ref().is_some_and(RoomLock::is_locked);
        if let Some(room) = &mut self.room {
            if room.pad_is_open() {
                return; // the pad takes the keys
            }
            if room.is_locked() {
                let wants_out = ctx.input_mut(|i| {
                    // Consumed, so the pad opened now does not read it as Cancel.
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        | i.key_pressed(egui::Key::F11)
                        | i.key_pressed(egui::Key::F)
                });
                if wants_out {
                    room.open_pad();
                    return;
                }
            }
        }
        if let Some(question) = question {
            let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            // Not in the first moment, when Esc may have been meant for the page
            // before; and never "yes".
            if esc && self.questions.armed(Instant::now()) {
                info!("Esc pressed: saying no to the question on screen");
                self.refuse(question);
            }
        }
        self.shell_actions(ctx, locked);
        let leave = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if leave {
            if let Some(connection) = self.second_screen.take() {
                info!("Esc pressed: ending the second screen");
                self.disconnect(connection);
            }
        }
        if leave && is_fullscreen(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    /// Whether somebody is waiting for an answer that this window would
    /// show: the same questions `question::pending` puts on screen.
    pub fn wants_attention(&self) -> bool {
        let (status, files, clipboard, phone) = (
            self.current_status(),
            self.files_view(),
            self.clipboard_view(),
            self.phone_view(),
        );
        !question::pending(&status, &files, &clipboard, &phone, self.is_showing_video()).is_empty()
            || question::apple(&self.apple_rx.view()).is_some()
    }

    /// Whether another device controls this computer now: what the "being
    /// controlled" indicator shows.
    pub fn is_controlled(&self) -> bool {
        self.phone_view().input.is_some()
    }

    /// Work which may not wait for a page to be drawn: the iPhone and Mac
    /// receiver counts wrong codes and changes its code here. Called by
    /// [`eframe::App::update`] on every frame, and by the PC app on every
    /// frame whatever page it shows, so this goes on while the Receive page
    /// is hidden. Dropping the window (receiving off) stops it all.
    pub fn poll_background(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        if self.apple.is_on() {
            self.apple.poll();
            // Events come from another thread, and a wait for a new code
            // has to end on time: look again soon.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = ctx;
    }

    /// Whether the iPhone and Mac code is in the middle of the screen now.
    fn showing_apple_code(&self) -> bool {
        #[cfg(target_os = "linux")]
        let showing = self.apple.showing_code();
        #[cfg(not(target_os = "linux"))]
        let showing = false;
        showing || self.apple_rx.view().code.is_some()
    }

    /// Tells if anybody's screen is being shown now.
    pub fn is_showing_video(&self) -> bool {
        self.net.as_ref().is_some_and(|n| !n.tiles().is_empty())
    }
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Set each frame while room mode is locked; [`toggle_fullscreen`] then does
/// nothing, wherever it is called from.
fn fullscreen_lock_id() -> egui::Id {
    egui::Id::new("openplay-room-fullscreen-lock")
}

fn toggle_fullscreen(ctx: &egui::Context) {
    if ctx.data(|d| d.get_temp::<bool>(fullscreen_lock_id()).unwrap_or(false)) {
        return;
    }
    let next = !is_fullscreen(ctx);
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(next));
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

impl ReceiverWindow {
    /// Reads the addresses for "Not listed there?" from the system again.
    fn find_addresses(&mut self) {
        self.local_address = local_address();
        self.vpn_address = netaddr::vpn_address();
    }

    /// Room mode's part of a frame: keep the window fullscreen and open while
    /// locked, and track idleness. Returns whether to dim this frame. A code
    /// for an iPhone or Mac on screen counts as activity: it is never dimmed.
    fn room_frame(&mut self, ctx: &egui::Context, status: &Status, streaming: bool) -> bool {
        let showing_code = self.showing_apple_code();
        // The note about another version must be readable: no dim layer on it.
        let version_note = self.refused_other_version();
        let Some(room) = &mut self.room else {
            return false;
        };
        let locked = room.is_locked();
        ctx.data_mut(|d| d.insert_temp(fullscreen_lock_id(), locked));
        if locked {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                room.open_pad();
            }
            // Back to fullscreen if the window manager or a stray toggle left it.
            if ctx.input(|i| i.viewport().fullscreen == Some(false)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
        }

        let now = Instant::now();
        // Decided before waking, so the touch that wakes the screen lands on
        // the dim layer and not on a button under it.
        let dimmed = room.is_dimmed(now)
            && !streaming
            && !showing_code
            && !version_note
            && matches!(status, Status::Waiting);
        let active = streaming
            || showing_code
            || version_note
            || !matches!(status, Status::Waiting)
            || ctx.input(|i| {
                !i.events.is_empty() || i.pointer.any_down() || i.pointer.delta() != Vec2::ZERO
            });
        if active {
            room.wake(now);
        } else if dimmed && !locked {
            // An admin who walked away: lock again.
            room.lock();
        }
        dimmed
    }
}

/// Darkens the whole window and takes the click that wakes it.
fn dim_overlay(ctx: &egui::Context) {
    egui::Area::new(egui::Id::new("room-dim"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            let rect = ctx.screen_rect();
            ui.allocate_rect(rect, egui::Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(220));
        });
}

impl eframe::App for ReceiverWindow {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

impl ReceiverWindow {
    /// One frame of the whole window.
    fn draw(&mut self, ctx: &egui::Context) {
        let texts = page::raise_text(ctx);
        self.draw_all(ctx);
        page::restore_text(ctx, texts);
    }

    fn draw_all(&mut self, ctx: &egui::Context) {
        // First, so that a code which just appeared is never dimmed.
        self.poll_background(ctx);
        let status = self.current_status();
        let tiles = self.net.as_ref().map(NetHandle::tiles).unwrap_or_default();
        let apple = self.apple_rx.view();
        // An Apple device's picture, when no OpenPlay sender is on screen
        // (the two never cast at once: `crate::airplay_rx`).
        let apple_casting = tiles.is_empty() && apple.casting.is_some();
        let dimmed = self.room_frame(ctx, &status, !tiles.is_empty() || apple_casting);

        self.views.retain(|id, _| tiles.iter().any(|t| t.id == *id));
        self.board.retain(&tiles);
        #[cfg(feature = "captions")]
        self.sync_captions(&tiles);
        if !tiles.iter().any(|t| Some(t.id) == self.focused) {
            self.focused = None;
        }
        if !tiles.iter().any(|t| Some(t.id) == self.second_screen) {
            self.second_screen = None;
        }

        let streaming = !tiles.is_empty();
        // Black behind video, so that the side bars of a non-16:9 stream do not
        // glow on a TV.
        let fill = if streaming || apple_casting {
            Color32::BLACK
        } else {
            theme::BACKGROUND
        };

        // Decided before anything is drawn, from one reading of the files and
        // the clipboard.
        let files = self.files_view();
        let clipboard = self.clipboard_view();
        let phone = self.phone_view();
        let mut waiting = question::pending(&status, &files, &clipboard, &phone, streaming);
        waiting.extend(question::apple(&apple));
        let question = self.questions.show(&waiting, Instant::now());
        page::set_question_number(ctx, self.questions.number());
        if let Some(net) = &self.net {
            net.set_question_on_screen(question.is_some());
        }
        self.handle_keys(ctx, question);
        if question.is_some() {
            self.block_answer_keys(ctx);
        }

        let room = self.room.is_some();
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(fill))
            .show(ctx, |ui| {
                if streaming {
                    self.video_page(ui, &tiles);
                    return;
                }
                // An Apple device's prompt or code: each named by its id.
                match (question, &apple.ask, &apple.code) {
                    (Some(question::Question::AppleCast(t)), Some(ask), _) if ask.id == t => {
                        let ask = ask.clone();
                        page::question_page(ui, room, |ui| self.apple_consent(ui, &ask));
                        return;
                    }
                    (Some(question::Question::AppleCode(t)), _, Some((id, code))) if *id == t => {
                        let code = code.clone();
                        page::question_page(ui, room, |ui| self.apple_code(ui, t, &code));
                        return;
                    }
                    _ => {}
                }
                if let Some(name) = apple.casting.as_deref().filter(|_| apple_casting) {
                    self.apple_video_page(ui, name);
                    return;
                }
                match &status {
                    Status::Waiting => self.waiting_page(ui),
                    Status::PendingConsent {
                        sender_name,
                        connection,
                        via_relay,
                        files_only,
                    } => page::question_page(ui, room, |ui| {
                        self.consent(ui, sender_name, *connection, *via_relay, *files_only)
                    }),
                    Status::ShowingCode {
                        sender_name,
                        code,
                        connection,
                        via_relay,
                    } => page::question_page(ui, room, |ui| {
                        self.code(ui, sender_name, code, *connection, *via_relay);
                    }),
                    Status::Failed { reason } => self.failed_page(ui, reason),
                }
            });

        if streaming
            && matches!(
                question,
                Some(question::Question::Cast(_) | question::Question::Code(_))
            )
        {
            self.floating_question(ctx, &status);
        }
        if streaming {
            self.reach_overlay(ctx);
        }
        // Files come only from a device that is casting, so over the video.
        self.files_overlay(ctx, &files, question);
        self.clipboard_overlay(ctx, &clipboard, question, phone.input.is_some());
        // The indicators are drawn whatever page is up.
        self.phone_overlay(ctx, &phone, question);
        self.link_overlay(ctx, &phone, question);

        // Only over the waiting page: a question or a cast has the screen first.
        #[cfg(target_os = "linux")]
        if !streaming && matches!(status, Status::Waiting) {
            self.apple.pin_window(ctx, room);
        }

        if dimmed {
            dim_overlay(ctx);
        }
        #[cfg(feature = "captions")]
        self.model_panel(ctx, &tiles);
        self.room_pin_pad(ctx);
        self.show_shell(ctx);

        // Status and frames are written from signaling and GStreamer threads,
        // which cannot wake the UI. So repaint on a timer: fast while video is
        // coming, slow when idle, so a waiting receiver does not keep a core of
        // a TV box busy.
        let interval = if streaming || apple_casting {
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
    use crate::net::{NoticesPeer, PhoneView};

    /// Consent review: whatever question is in the slot, the session is
    /// told, so touch control pauses over it.
    #[test]
    fn the_session_is_told_when_a_question_is_on_screen() {
        let ctx = egui::Context::default();
        let (net, _sent) = NetHandle::for_test(Default::default());
        let status = net.status();
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
        let on_screen = |w: &ReceiverWindow| w.net.as_ref().unwrap().phone().question_on_screen;

        *status.lock().unwrap() = Status::PendingConsent {
            sender_name: "Guest".into(),
            connection: ConnectionId::for_test(1),
            via_relay: false,
            files_only: false,
        };
        let _ = ctx.run(egui::RawInput::default(), |ctx| w.draw(ctx));
        assert!(on_screen(&w));

        *status.lock().unwrap() = Status::Waiting;
        let _ = ctx.run(egui::RawInput::default(), |ctx| w.draw(ctx));
        assert!(!on_screen(&w));
    }

    /// Consent review: a device that controls this computer cannot turn on
    /// "Show this phone's notices" (its own or another's).
    #[test]
    fn the_notices_switch_is_locked_while_another_device_controls() {
        fn click_switch(controlled: bool) -> Option<String> {
            let ctx = egui::Context::default();
            let (net, mut sent) = NetHandle::for_test(Default::default());
            let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), Some(net), false);
            let peer = ConnectionId::for_test(2);
            let view = PhoneView {
                input: controlled.then(|| crate::net::InputShown {
                    connection: ConnectionId::for_test(1),
                    text: "Phone controls this computer".into(),
                    paused: false,
                    hint: "",
                    drawn: true,
                }),
                notices: vec![NoticesPeer {
                    connection: peer,
                    sender_name: "Other phone".into(),
                    show: false,
                    connected: true,
                }],
                ..Default::default()
            };
            let screen = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            ));
            let mut frame = |events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    screen_rect: screen,
                    events,
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| w.phone_overlay(ctx, &view, None));
                out.shapes.iter().find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Show this phone's notices" => {
                        Some(t.pos + egui::vec2(4.0, 4.0))
                    }
                    _ => None,
                })
            };
            // A new egui window is laid out before it is drawn.
            let at = (0..3)
                .find_map(|_| frame(vec![]))
                .expect("the switch is drawn");
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(at), button(true)]);
            frame(vec![button(false)]);
            frame(vec![]);
            std::iter::from_fn(&mut sent)
                .find(|(c, _)| *c == peer)
                .map(|(_, s)| s)
        }
        assert_eq!(click_switch(false).as_deref(), Some("notices true"));
        assert_eq!(
            click_switch(true),
            None,
            "a controlled computer took the click"
        );
    }

    #[test]
    fn room_mode_never_dims_over_a_code_being_shown() {
        let ctx = egui::Context::default();
        let mut w = ReceiverWindow::new(&ctx, AppConfig::default(), None, false);
        let idle = Instant::now()
            .checked_sub(room::DIM_AFTER + Duration::from_secs(1))
            .expect("the clock is far enough from its start");
        w.room = Some(RoomLock::new("2468".into(), idle));
        let mut dimmed = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            dimmed = Some(w.room_frame(ctx, &Status::Waiting, false));
        });
        assert_eq!(dimmed, Some(true), "an idle room dims");

        #[cfg(target_os = "linux")]
        {
            w.room = Some(RoomLock::new("2468".into(), idle));
            let dir = tempfile::tempdir().unwrap();
            w.apple.show_code_for_test(dir.path());
            assert!(w.showing_apple_code());
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                dimmed = Some(w.room_frame(ctx, &Status::Waiting, false));
            });
            assert_eq!(dimmed, Some(false), "the dim layer covered the code");
            let room = w.room.as_ref().unwrap();
            assert!(!room.is_dimmed(Instant::now()), "a shown code is activity");
        }
    }
}
