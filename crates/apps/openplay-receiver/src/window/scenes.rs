//! The window with made-up casts, questions and faults, for the layout tests
//! and for `examples/ui_shots.rs`. In no default build (feature `probe`).
//!
//! Nothing here opens a socket: the names, addresses and codes are invented, and
//! an answer given on such a window goes nowhere.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openplay_abilities::{Abilities, Ability, LinkPrompt, PromptId, Scope};
use openplay_common::AppConfig;
use openplay_signaling::ConnectionId;
use openplay_ui as theme;

use super::{ReceiverWindow, RoomLock};
use crate::net::{
    ClipboardAsk, FilesAsk, FilesView, InputShown, LinkPeer, LinkShown, NetHandle, PhoneAsk,
    PhoneView, ReachView, Status, Tile, TransferStage, TransferView, NOT_LISTED, NO_DIRECT,
};

/// Every scene, by the name [`scene`] takes.
pub const NAMES: &[&str] = &[
    "waiting",
    "waiting-more",
    "waiting-not-listed",
    "waiting-on",
    "waiting-on-more",
    "waiting-reach-notice",
    "waiting-version",
    "waiting-long-name",
    "waiting-apple-failed",
    "room",
    "room-more",
    "room-unlocked",
    "room-pin",
    "failed-not-listed",
    "failed-lost",
    "failed-no-way",
    "failed-cast-details",
    "failed-cast-details-room",
    "failed-not-listed-room",
    "failed-start",
    "failed-port",
    "consent",
    "consent-files",
    "consent-relay",
    "consent-long",
    "consent-room",
    "code",
    "code-relay",
    "code-room",
    "apple-consent",
    "apple-code",
    "files-ask",
    "files-ask-room",
    "files-offer",
    "files-offer-room",
    "clipboard-ask",
    "clipboard-ask-room",
    "input-ask",
    "camera-ask",
    "camera-ask-room",
    "notices-ask",
    "files-ask-controlled",
    "files-ask-controlled-room",
    "camera-ask-controlled",
    "link-ask",
    "link-open",
    "link-open-room",
    "link-open-controlled",
    "video-link",
    "video-link-controlled",
    "video-link-two",
    "consent-over-video",
    "consent-over-video-room",
    "code-over-video",
    "video",
    "video-room",
    "video-more",
    "video-drawing",
    "video-two",
    "video-files-only",
    "video-on",
    "apple-video",
];

/// The longest name a sender may give: 64 characters.
const LONG_NAME: &str = "Conference laptop of the second floor meeting room, east wing 12";
const NAME: &str = "Anna's laptop";
/// Begins like a bank's, and is on this network. The end says so.
pub(super) const LONG_HOST: &str = "www.bank.example.www.bank.example.www.bank.example.\
     www.bank.example.www.bank.example.www.bank.example.www.bank.example.\
     www.bank.example.www.bank.example.www.bank.example.xn--pple-43d.local";

/// A window as one of [`NAMES`] says.
pub struct Scene {
    window: ReceiverWindow,
    /// What the window asked the network side to do, one per call.
    #[cfg(test)]
    pub(super) sent: Box<dyn FnMut() -> Option<(ConnectionId, String)>>,
}

impl Scene {
    #[cfg(test)]
    pub(super) fn window(&mut self) -> &mut ReceiverWindow {
        &mut self.window
    }

    /// One frame of the window. A question's buttons are live at once, as they
    /// are after the first moment.
    pub fn draw(&mut self, ctx: &egui::Context) {
        self.window.questions.arm_for_test();
        // The controls over the picture hide when nothing moves.
        self.window.last_pointer_move = Instant::now();
        self.window.draw(ctx);
    }
}

fn tile(id: u64, name: &str) -> Tile {
    let (width, height) = (320u32, 180u32);
    // A slide: a dark title bar over a light page.
    let rgba = (0..width * height)
        .flat_map(|i| {
            if i / width < 28 {
                [38, 70, 120, 255]
            } else {
                [225, 229, 236, 255]
            }
        })
        .collect();
    let slot = crate::net::FrameSlot {
        frame: Some(openplay_pipeline::VideoFrame {
            width,
            height,
            rgba,
        }),
        sequence: 1,
    };
    Tile {
        id: ConnectionId::for_test(id),
        sender_name: name.to_string(),
        connected: true,
        frame: Arc::new(Mutex::new(slot)),
        counters: None,
        audio_only: false,
        audio: Some(openplay_pipeline::AudioControl::default()),
        files_only: false,
    }
}

/// A real prompt id: they are only made by asking.
fn prompt(ability: Ability) -> PromptId {
    let store = openplay_crypto::pairing::PairedStore::new(std::path::PathBuf::new());
    Abilities::new(store)
        .request("1", NAME, ability, Scope::Session)
        .expect("a prompt")
        .id()
}

fn phone_ask(ability: Ability) -> PhoneView {
    PhoneView {
        ask: Some(PhoneAsk {
            connection: ConnectionId::for_test(1),
            sender_name: LONG_NAME.into(),
            prompt: prompt(ability),
            ability,
            device: (ability == Ability::Camera).then(|| "OpenPlay camera (/dev/video9)".into()),
            via_internet: true,
        }),
        ..Default::default()
    }
}

/// A link with the longest host and every warning, over a relayed cast.
fn link_shown() -> LinkShown {
    let store = openplay_crypto::pairing::PairedStore::new(std::path::PathBuf::new());
    let mut grants = Abilities::new(store);
    let ask = grants.request("1", LONG_NAME, Ability::Link, Scope::Session);
    let ask = ask.expect("a prompt").id();
    grants.decide(ask, true);
    let url = format!("https://{LONG_HOST}/{}", "agenda/".repeat(60));
    let offer = LinkPrompt::new().offer(&grants, "1", LONG_NAME, &url);
    LinkShown {
        connection: ConnectionId::for_test(1),
        sender_name: LONG_NAME.into(),
        via_internet: true,
        offer: offer.expect("a link that may be shown"),
    }
}

/// A device controls this computer, and waits while a question is up.
fn controls() -> Option<InputShown> {
    Some(InputShown {
        connection: ConnectionId::for_test(1),
        text: format!("{LONG_NAME} controls this computer"),
        paused: true,
        hint: "Move the mouse here to take control back.",
        drawn: true,
    })
}

fn consent(name: &str, via_relay: bool, files_only: bool) -> Status {
    Status::PendingConsent {
        sender_name: name.into(),
        connection: ConnectionId::for_test(9),
        via_relay,
        files_only,
    }
}

fn code(via_relay: bool) -> Status {
    Status::ShowingCode {
        sender_name: NAME.into(),
        code: "123456".into(),
        connection: ConnectionId::for_test(9),
        via_relay,
    }
}

/// Builds the scene `name`, or `None` if there is none of that name.
pub fn scene(ctx: &egui::Context, name: &str) -> Option<Scene> {
    if !NAMES.contains(&name) {
        return None;
    }
    let long = name == "waiting-long-name";
    let room = name.starts_with("room") || name.ends_with("-room");
    let config = AppConfig {
        display_name: if long { LONG_NAME } else { "Living room" }.into(),
        room_mode: room,
        // No opening animation over the page.
        reduce_motion: true,
        ..AppConfig::default()
    };
    let clipboard = crate::net::SharedClipboardView::default();
    let (net, sent) = NetHandle::for_test(Arc::clone(&clipboard));
    #[cfg(not(test))]
    drop(sent);
    let status = net.status();
    // Never written: no setting is changed on a scene.
    let shell = theme::Shell::new(
        ctx,
        theme::Host::Receiver,
        &config,
        std::env::temp_dir().join("openplay-scene.toml"),
    );
    let without_net = matches!(name, "failed-start" | "failed-port");
    let mut w = ReceiverWindow::new(ctx, config, (!without_net).then_some(net), false)
        .with_shell(shell)
        .with_start_error(match name {
            "failed-start" => Some("Failed to generate the TLS certificate: disk full".into()),
            "failed-port" => Some(format!(
                "{}: Failed to bind 0.0.0.0:7290: in use",
                crate::net::BIND_FAILED
            )),
            _ => None,
        });
    // Addresses set aside for examples, never this computer's own.
    w.local_address = Some(std::net::IpAddr::from([192, 0, 2, 20]));
    w.vpn_address = Some(std::net::IpAddr::from([100, 64, 0, 7]));
    let show = |next: Status| *status.lock().expect("status") = next;
    let failed = |reason: &str| {
        show(Status::Failed {
            reason: reason.into(),
        })
    };
    let ready = ReachView::Ready {
        id: openplay_reach::ReachId::random(),
        until: Instant::now() + Duration::from_secs(600),
    };
    if room {
        let mut room = RoomLock::new("2468".into(), Instant::now());
        match name {
            "room-unlocked" => {
                room.try_unlock("2468", Instant::now());
            }
            "room-pin" => room.open_pad(),
            _ => {}
        }
        w.room = Some(room);
    }
    w.open.more = matches!(
        name,
        "waiting-more" | "waiting-reach-notice" | "room-more" | "waiting-on-more" | "room-unlocked"
    );
    let net = w.net.as_ref();
    let cast = |tiles: Vec<Tile>, files: FilesView, phone: PhoneView| {
        if let Some(net) = net {
            net.show_for_test(tiles, files, phone);
        }
    };
    let one = || vec![tile(1, NAME)];
    let files_ask = || FilesView {
        ask: Some(FilesAsk {
            connection: ConnectionId::for_test(1),
            sender_name: LONG_NAME.into(),
            prompt: prompt(Ability::Files),
        }),
        transfer: None,
    };
    // The same question on a board in room mode, but for its size.
    match name.strip_suffix("-room").unwrap_or(name) {
        "waiting-not-listed" => w.open.not_listed = true,
        "waiting-on" | "waiting-on-more" => {
            if let Some(net) = net {
                net.reach_for_test(ready);
            }
            w.apple_rx.shown_on = true;
        }
        "waiting-reach-notice" => w.reach.asking = true,
        "waiting-version" => {
            if let Some(net) = net {
                net.refuse_version_for_test();
            }
        }
        "waiting-apple-failed" => w.apple_rx.fail_for_test("Could not start: no free port"),
        "failed-not-listed" => failed(NOT_LISTED),
        "failed-lost" => failed("Peer connection failed"),
        "failed-no-way" => failed(NO_DIRECT),
        "failed-cast-details" => {
            failed("Could not start video: no element \"avdec_h264\"");
            w.open.details = true;
        }
        "consent" => show(consent(NAME, false, false)),
        "consent-files" => show(consent(NAME, false, true)),
        "consent-relay" => show(consent(LONG_NAME, true, false)),
        "consent-long" => show(consent(&"W".repeat(64), false, false)),
        "code" => show(code(false)),
        "code-relay" => show(code(true)),
        "apple-consent" => {
            // The answer goes nowhere.
            drop(w.apple_rx.screen().ask_for_test(5));
        }
        "apple-code" => w.apple_rx.screen().show_code_for_test(5, "1234"),
        "apple-video" => w.apple_rx.screen().set_casting_for_test(Some(LONG_NAME)),
        "files-ask" => cast(one(), files_ask(), PhoneView::default()),
        "files-ask-controlled" => cast(
            one(),
            files_ask(),
            PhoneView {
                input: controls(),
                ..Default::default()
            },
        ),
        "camera-ask-controlled" => cast(
            one(),
            FilesView::default(),
            PhoneView {
                input: controls(),
                ..phone_ask(Ability::Camera)
            },
        ),
        "files-offer" => cast(
            one(),
            FilesView {
                ask: None,
                transfer: Some(TransferView {
                    connection: ConnectionId::for_test(1),
                    sender_name: LONG_NAME.into(),
                    stage: TransferStage::Offered {
                        offer: 1,
                        names: vec![
                            (
                                "holiday/IMG_0001 at the beach with everybody.jpg".into(),
                                4 << 20,
                            ),
                            ("notes.txt".into(), 900),
                            (format!("{}.pdf", "report".repeat(20)), 70 << 20),
                        ],
                        count: 12,
                        total: 90 << 20,
                    },
                }),
            },
            PhoneView::default(),
        ),
        "clipboard-ask" => {
            cast(one(), FilesView::default(), PhoneView::default());
            clipboard.lock().expect("clipboard").ask = Some(ClipboardAsk {
                connection: ConnectionId::for_test(1),
                sender_name: LONG_NAME.into(),
                prompt: prompt(Ability::Clipboard),
                via_internet: true,
            });
        }
        "input-ask" => cast(one(), FilesView::default(), phone_ask(Ability::Input)),
        "camera-ask" => cast(one(), FilesView::default(), phone_ask(Ability::Camera)),
        "notices-ask" => cast(one(), FilesView::default(), phone_ask(Ability::Notices)),
        "link-ask" => cast(one(), FilesView::default(), phone_ask(Ability::Link)),
        "link-open" | "link-open-controlled" => cast(
            one(),
            FilesView::default(),
            PhoneView {
                link: Some(link_shown()),
                input: controls().filter(|_| name == "link-open-controlled"),
                ..Default::default()
            },
        ),
        "video-link" | "video-link-controlled" | "video-link-two" => {
            let two = name == "video-link-two";
            let mut tiles = one();
            tiles.extend(two.then(|| tile(2, LONG_NAME)));
            let links = tiles.iter().map(|t| LinkPeer {
                connection: t.id,
                sender_name: t.sender_name.clone(),
                connected: true,
                via_internet: false,
            });
            let phone = PhoneView {
                links: links.collect(),
                input: controls()
                    .filter(|_| name == "video-link-controlled")
                    .map(|c| InputShown { paused: false, ..c }),
                ..Default::default()
            };
            cast(tiles, FilesView::default(), phone);
            let typed = "https://example.org".to_string();
            w.link_drafts.insert(ConnectionId::for_test(1), typed);
        }
        "consent-over-video" | "code-over-video" => {
            cast(one(), FilesView::default(), PhoneView::default());
            show(if name == "code-over-video" {
                code(true)
            } else {
                consent(LONG_NAME, true, false)
            });
        }
        "video" | "video-more" | "video-drawing" | "video-on" => {
            cast(one(), FilesView::default(), PhoneView::default());
            w.bar_more = name == "video-more";
            w.board.set_drawing(name == "video-drawing");
            if let (Some(net), "video-on") = (net, name) {
                net.reach_for_test(ready);
            }
        }
        "video-two" => cast(
            vec![tile(1, NAME), tile(2, LONG_NAME)],
            FilesView::default(),
            PhoneView::default(),
        ),
        "video-files-only" => {
            let mut files = tile(1, LONG_NAME);
            files.files_only = true;
            files.audio = None;
            files.frame = Default::default();
            cast(vec![files], FilesView::default(), PhoneView::default());
        }
        _ => {}
    }
    Some(Scene {
        window: w,
        #[cfg(test)]
        sent: Box::new(sent),
    })
}
