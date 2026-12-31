//! Quick Send, both ends against each other with no network (card #96,
//! transfer slice 1). The frames one end produces are handed to the other by
//! the test, in order, which is what an ordered, reliable data channel does.
//!
//! Also here: the tests that drive one end by hand with frames a well-behaved
//! peer would never send, and the "hostile file name" test the issue asks for.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    Channel, ChannelError, Control, FailCode, FileEntry, Flush, Frame, Limits, Outbox, PlanError,
    QuickSend, Receiver, ReceiverEvent, SendError, SendPlan, Sender, SenderEvent, ACK_EVERY_BYTES,
    FRAME_VERSION, MAX_DATA_BYTES, MAX_OFFER_BYTES, WINDOW_BYTES,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use sha2::{Digest, Sha256};

const DEVICE: &str = "dev";
const NAME: &str = "Laptop";

/// Abilities where `DEVICE` holds a Files grant.
fn granted() -> Abilities {
    let mut abilities = Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
    let id = abilities
        .request(DEVICE, NAME, Ability::Files, Scope::Session)
        .unwrap()
        .id();
    abilities.decide(id, true);
    abilities
}

fn sha(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Bytes that are not all the same, so a shifted or repeated chunk shows.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) ^ (i >> 8) as u8)
        .collect()
}

fn control(control: Control) -> Vec<u8> {
    Frame::Control(control).encode().unwrap()
}

fn data(bytes: &[u8]) -> Vec<u8> {
    Frame::Data(bytes).encode().unwrap()
}

fn decode(frame: &[u8]) -> Control {
    match Frame::decode(frame).unwrap() {
        Frame::Control(control) => control,
        Frame::Data(_) => panic!("a receiver sent file data"),
    }
}

/// Every name in `dir`, relative to it, sorted. Folders end in `/`.
fn listing(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let shown = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                // Windows writes these with `\`; the tests compare with `/`.
                .replace('\\', "/");
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                out.push(format!("{shown}/"));
                walk(root, &path, out);
            } else {
                out.push(shown);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// One receiving device: its rules, its grants, its clock and its folder.
struct Desk {
    rules: QuickSend,
    abilities: Abilities,
    now: Millis,
    dir: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        Self {
            rules: QuickSend::new(Limits::default()),
            abilities: granted(),
            now: Millis(1_000),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn receiver(&self) -> Receiver {
        Receiver::new(self.dir.path(), DEVICE, NAME)
    }

    fn feed(&mut self, receiver: &mut Receiver, frame: &[u8]) -> ReceiverEvent {
        receiver.on_frame(&mut self.rules, &self.abilities, frame, self.now)
    }

    fn decide(&mut self, receiver: &mut Receiver, allow: bool) -> ReceiverEvent {
        receiver.decide(&mut self.rules, &self.abilities, allow, self.now)
    }

    /// Offers one file by hand and accepts it. Returns the frames the
    /// receiver sent so far.
    fn accept_one(&mut self, receiver: &mut Receiver, path: &[&str], size: u64, sha256: [u8; 32]) {
        let entry = FileEntry {
            path: path.iter().map(|p| p.to_string()).collect(),
            size,
            sha256,
        };
        let part = control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry],
        });
        assert_eq!(self.feed(receiver, &part), ReceiverEvent::Nothing);
        let end = control(Control::OfferEnd {
            count: 1,
            total: size,
        });
        assert!(matches!(self.feed(receiver, &end), ReceiverEvent::Offer(_)));
        assert_eq!(self.decide(receiver, true), ReceiverEvent::Nothing);
        assert_eq!(
            decode(&receiver.take_outgoing()[0]),
            Control::Accept { z: None }
        );
    }

    fn files(&self) -> Vec<String> {
        listing(self.dir.path())
    }
}

/// What both ends reported while they ran.
#[derive(Default)]
struct Outcome {
    sender: Vec<SenderEvent>,
    receiver: Vec<ReceiverEvent>,
    /// Most file bytes that were sent and not yet confirmed, at any moment.
    most_unconfirmed: u64,
}

/// Runs the two ends until neither has anything more to say. `allow` is the
/// person's answer to the offer.
fn run(desk: &mut Desk, sender: &mut Sender, receiver: &mut Receiver, allow: bool) -> Outcome {
    let mut outcome = Outcome::default();
    loop {
        let mut moved = false;
        while let Some(frame) = sender.next_frame().expect("the source files are unchanged") {
            moved = true;
            if matches!(Frame::decode(&frame), Ok(Frame::Data(_))) {
                let (confirmed, _) = sender.progress();
                let sent = receiver.written() + (frame.len() as u64 - 1);
                outcome.most_unconfirmed = outcome.most_unconfirmed.max(sent - confirmed);
            }
            match desk.feed(receiver, &frame) {
                ReceiverEvent::Nothing => {}
                ReceiverEvent::Offer(offer) => {
                    outcome.receiver.push(ReceiverEvent::Offer(offer));
                    let answered = desk.decide(receiver, allow);
                    if answered != ReceiverEvent::Nothing {
                        outcome.receiver.push(answered);
                    }
                }
                event => outcome.receiver.push(event),
            }
            // The receiver answers as it goes, as it would on a real channel.
            for reply in receiver.take_outgoing() {
                let event = sender.on_frame(&reply);
                if event != SenderEvent::Nothing {
                    outcome.sender.push(event);
                }
            }
        }
        if !moved {
            return outcome;
        }
    }
}

// ── The whole path, both ends ───────────────────────────────────────────────

#[test]
fn files_and_a_folder_arrive_intact() {
    let source = tempfile::tempdir().unwrap();
    let big = pattern(300 * 1024 + 17, 7);
    fs::write(source.path().join("notes.txt"), b"hello").unwrap();
    fs::write(source.path().join("empty.bin"), b"").unwrap();
    let photos = source.path().join("Photos");
    fs::create_dir_all(photos.join("2026")).unwrap();
    fs::create_dir(photos.join("nothing-in-here")).unwrap();
    fs::write(photos.join("x.jpg"), &big).unwrap();
    fs::write(photos.join("2026/y.jpg"), pattern(MAX_DATA_BYTES, 3)).unwrap();

    let mut desk = Desk::new();
    // The receiving user already has a Photos folder and a notes.txt.
    fs::create_dir(desk.dir.path().join("Photos")).unwrap();
    fs::write(desk.dir.path().join("Photos/mine.jpg"), b"mine").unwrap();
    fs::write(desk.dir.path().join("notes.txt"), b"my own notes").unwrap();

    let plan = SendPlan::from_paths(&[
        source.path().join("notes.txt"),
        source.path().join("empty.bin"),
        photos.clone(),
    ])
    .unwrap();
    assert_eq!(plan.file_count(), 4);
    assert_eq!(plan.skipped(), 0);
    let total = plan.total_bytes();

    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    let outcome = run(&mut desk, &mut sender, &mut receiver, true);

    assert_eq!(outcome.sender, [SenderEvent::Accepted, SenderEvent::Done]);
    assert_eq!(
        outcome.receiver.last(),
        Some(&ReceiverEvent::Done { files: 4 })
    );
    assert!(sender.is_over() && receiver.is_over());
    assert_eq!(sender.progress(), (total, total));
    assert!(!desk.rules.is_busy(), "the one slot must be free again");

    // Nothing of the user's own was touched, and nothing was merged into it.
    assert_eq!(
        desk.files(),
        [
            "Photos (1)/",
            "Photos (1)/2026/",
            "Photos (1)/2026/y.jpg",
            "Photos (1)/x.jpg",
            "Photos/",
            "Photos/mine.jpg",
            "empty.bin",
            "notes (1).txt",
            "notes.txt",
        ]
    );
    let at = |name: &str| fs::read(desk.dir.path().join(name)).unwrap();
    assert_eq!(at("notes.txt"), b"my own notes");
    assert_eq!(at("notes (1).txt"), b"hello");
    assert_eq!(at("empty.bin"), b"");
    assert_eq!(at("Photos/mine.jpg"), b"mine");
    assert_eq!(at("Photos (1)/x.jpg"), big);
    assert_eq!(at("Photos (1)/2026/y.jpg"), pattern(MAX_DATA_BYTES, 3));
}

#[test]
fn the_sender_never_runs_ahead_of_the_receiver() {
    let source = tempfile::tempdir().unwrap();
    let size = (3 * WINDOW_BYTES) as usize;
    fs::write(source.path().join("big.bin"), pattern(size, 1)).unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("big.bin")]).unwrap();

    // With a receiver that answers: the window holds at every moment.
    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    let outcome = run(&mut desk, &mut sender, &mut receiver, true);
    assert_eq!(outcome.sender.last(), Some(&SenderEvent::Done));
    assert!(
        outcome.most_unconfirmed <= ACK_EVERY_BYTES + MAX_DATA_BYTES as u64,
        "{} bytes were unconfirmed at once",
        outcome.most_unconfirmed
    );

    // With a receiver that goes silent after accepting: the sender stops at
    // the window and waits, however long.
    let plan = SendPlan::from_paths(&[source.path().join("big.bin")]).unwrap();
    let mut sender = Sender::new(plan);
    while sender.next_frame().unwrap().is_some() {}
    assert_eq!(
        sender.on_frame(&control(Control::Accept { z: None })),
        SenderEvent::Accepted
    );
    let mut sent = 0u64;
    while let Some(frame) = sender.next_frame().unwrap() {
        if let Ok(Frame::Data(bytes)) = Frame::decode(&frame) {
            sent += bytes.len() as u64;
        }
    }
    assert_eq!(sent, WINDOW_BYTES);
    assert!(
        sender.next_frame().unwrap().is_none(),
        "it must wait, not send"
    );

    // One ack makes exactly that much room.
    let ack = control(Control::Ack { bytes: 1000 });
    assert_eq!(sender.on_frame(&ack), SenderEvent::Nothing);
    let mut more = 0u64;
    while let Some(frame) = sender.next_frame().unwrap() {
        if let Ok(Frame::Data(bytes)) = Frame::decode(&frame) {
            more += bytes.len() as u64;
        }
    }
    assert_eq!(more, 1000);
}

#[test]
fn a_declined_offer_writes_nothing() {
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a.txt"), b"hello").unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("a.txt")]).unwrap();

    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    let outcome = run(&mut desk, &mut sender, &mut receiver, false);

    assert_eq!(outcome.sender, [SenderEvent::Declined]);
    assert!(desk.files().is_empty());
    assert!(!desk.rules.is_busy());
    assert!(
        sender.next_frame().unwrap().is_none(),
        "no file byte after a no"
    );
}

#[test]
fn a_long_list_of_files_is_offered_in_several_parts() {
    let source = tempfile::tempdir().unwrap();
    let folder = source.path().join("many");
    fs::create_dir(&folder).unwrap();
    for n in 0..90 {
        // Long names, so the list does not fit one 16 KiB frame.
        fs::write(
            folder.join(format!("{n:03}-{}.txt", "n".repeat(150))),
            [n as u8],
        )
        .unwrap();
    }
    let plan = SendPlan::from_paths(&[folder]).unwrap();
    let mut sender = Sender::new(plan);
    let mut parts = 0;
    let mut frames = Vec::new();
    while let Some(frame) = sender.next_frame().unwrap() {
        if matches!(decode(&frame), Control::OfferPart { .. }) {
            parts += 1;
        }
        frames.push(frame);
    }
    assert!(parts > 1, "expected several offer parts, got {parts}");

    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    let mut offered = 0;
    for frame in &frames {
        if let ReceiverEvent::Offer(offer) = desk.feed(&mut receiver, frame) {
            offered = offer.files.len();
        }
    }
    assert_eq!(offered, 90);
}

// ── Hostile names: the test the issue asks for ──────────────────────────────

/// An offer with a name that tries to leave the folder, or that the file
/// system would treat specially, is refused whole, before anyone is asked,
/// and nothing at all is created.
#[test]
fn a_hostile_file_name_is_refused_and_nothing_is_written() {
    let too_long = "a".repeat(300);
    let hostile: Vec<Vec<&str>> = vec![
        vec!["..", "..", "etc", "x"],
        vec!["a", "..", "..", "b"],
        vec![".."],
        vec!["."],
        vec![""],
        vec![],
        vec!["/etc/passwd"],
        vec!["a/b"],
        vec!["ok", "../../up.txt"],
        vec!["C:\\x"],
        vec!["C:", "x"],
        vec!["a\\b"],
        vec!["con.txt"],
        vec!["NUL"],
        vec!["x\0y"],
        vec!["evil\u{202e}txt.exe"],
        vec!["name:stream"],
        vec![too_long.as_str()],
        vec!["ok", too_long.as_str(), "f.txt"],
        vec!["a", "b", "c", "d", "e", "f", "g", "h", "i.txt"],
    ];
    for path in hostile {
        let mut desk = Desk::new();
        // A good file first in the same offer: it must not be written either.
        let good = FileEntry {
            path: vec!["good.txt".into()],
            size: 1,
            sha256: sha(b"g"),
        };
        let bad = FileEntry {
            path: path.iter().map(|p| p.to_string()).collect(),
            size: 1,
            sha256: sha(b"b"),
        };
        let mut receiver = desk.receiver();
        let part = control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![good, bad],
        });
        let first = desk.feed(&mut receiver, &part);
        let event = if first == ReceiverEvent::Nothing {
            let end = control(Control::OfferEnd { count: 2, total: 2 });
            desk.feed(&mut receiver, &end)
        } else {
            first
        };

        assert_eq!(event, ReceiverEvent::Failed(FailCode::Offer), "{path:?}");
        assert!(receiver.is_over());
        assert!(!desk.rules.is_busy(), "{path:?} left the slot taken");
        assert!(
            desk.files().is_empty(),
            "{path:?} created {:?}",
            desk.files()
        );
        assert_eq!(
            decode(receiver.take_outgoing().last().unwrap()),
            Control::Fail {
                reason: FailCode::Offer
            }
        );
        // And nothing more is accepted on this channel afterwards.
        let begin = control(Control::FileBegin { index: 0 });
        assert_eq!(
            desk.feed(&mut receiver, &begin),
            ReceiverEvent::CloseChannel
        );
        assert!(desk.files().is_empty());
    }
}

/// The sender refuses such a name too, before it reads or offers anything.
#[cfg(unix)]
#[test]
fn the_sender_does_not_offer_a_name_the_receiver_would_refuse() {
    let source = tempfile::tempdir().unwrap();
    for bad in ["name:stream", "con.txt", " leading-space", "trailing-dot."] {
        let path = source.path().join(bad);
        fs::write(&path, b"x").unwrap();
        assert!(
            SendPlan::from_paths(std::slice::from_ref(&path)).is_err(),
            "{bad:?}"
        );
        fs::remove_file(path).unwrap();
    }
}

/// A link inside a chosen folder is left out, so it cannot pull in a file
/// from outside that folder.
#[cfg(unix)]
#[test]
fn links_and_special_files_are_not_sent() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.key"), b"private").unwrap();
    let source = tempfile::tempdir().unwrap();
    let folder = source.path().join("share");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("ok.txt"), b"fine").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.key"), folder.join("link.key")).unwrap();
    std::os::unix::fs::symlink(outside.path(), folder.join("link-dir")).unwrap();

    let plan = SendPlan::from_paths(&[folder]).unwrap();
    assert_eq!(plan.file_count(), 1);
    assert_eq!(plan.skipped(), 2);

    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    run(&mut desk, &mut sender, &mut receiver, true);
    assert_eq!(desk.files(), ["share/", "share/ok.txt"]);

    // A link chosen directly is not followed either.
    let direct = source.path().join("direct.key");
    std::os::unix::fs::symlink(outside.path().join("secret.key"), &direct).unwrap();
    assert!(
        SendPlan::from_paths(&[direct]).is_err(),
        "nothing left to send"
    );
}

// ── A sender that lies or stops ─────────────────────────────────────────────

#[test]
fn more_bytes_than_announced_fail_and_leave_nothing() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["a.bin"], 10, sha(&[1; 10]));
    let begin = control(Control::FileBegin { index: 0 });
    assert_eq!(desk.feed(&mut receiver, &begin), ReceiverEvent::Nothing);
    assert_eq!(
        desk.feed(&mut receiver, &data(&[1; 11])),
        ReceiverEvent::Failed(FailCode::Overrun)
    );
    assert!(desk.files().is_empty(), "{:?}", desk.files());
    assert!(!desk.rules.is_busy());
}

/// A half file left in the folder by a run of the program that was killed
/// must not stop the first transfer of a later run. Transfer ids start at 1
/// in every run, so the old name `.openplay-1-0.part` would be met again.
#[test]
fn a_half_file_left_by_an_earlier_run_does_not_block_a_transfer() {
    let mut desk = Desk::new();
    let leftover = desk.dir.path().join(".openplay-1-0.part");
    fs::write(&leftover, b"half a file from last time").unwrap();

    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["a.bin"], 3, sha(b"abc"));
    let begin = control(Control::FileBegin { index: 0 });
    assert_eq!(desk.feed(&mut receiver, &begin), ReceiverEvent::Nothing);
    desk.feed(&mut receiver, &data(b"abc"));
    let done = desk.feed(&mut receiver, &control(Control::FileEnd { index: 0 }));
    assert_eq!(done, ReceiverEvent::Done { files: 1 });
    assert_eq!(fs::read(desk.dir.path().join("a.bin")).unwrap(), b"abc");
    // The leftover is not ours to judge: it is left as it was.
    assert_eq!(fs::read(&leftover).unwrap(), b"half a file from last time");
}

#[test]
fn fewer_bytes_than_announced_fail_and_leave_nothing() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["a.bin"], 10, sha(&[1; 10]));
    desk.feed(&mut receiver, &control(Control::FileBegin { index: 0 }));
    assert_eq!(
        desk.feed(&mut receiver, &data(&[1; 9])),
        ReceiverEvent::Nothing
    );
    let end = control(Control::FileEnd { index: 0 });
    assert_eq!(
        desk.feed(&mut receiver, &end),
        ReceiverEvent::Failed(FailCode::Short)
    );
    assert!(desk.files().is_empty(), "{:?}", desk.files());
}

#[test]
fn a_wrong_checksum_fails_and_the_file_is_never_put_in_place() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["Docs", "a.bin"], 4, sha(b"good"));
    desk.feed(&mut receiver, &control(Control::FileBegin { index: 0 }));
    desk.feed(&mut receiver, &data(b"evil"));
    let end = control(Control::FileEnd { index: 0 });
    assert_eq!(
        desk.feed(&mut receiver, &end),
        ReceiverEvent::Failed(FailCode::BadChecksum)
    );
    // The folder made for the transfer may stay; no file is in it.
    assert_eq!(desk.files(), ["Docs/"]);
    assert_eq!(
        decode(receiver.take_outgoing().last().unwrap()),
        Control::Fail {
            reason: FailCode::BadChecksum
        }
    );
}

#[test]
fn a_sender_that_goes_quiet_mid_file_fails_after_the_stall_time() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["a.bin"], 10, sha(&[1; 10]));
    desk.feed(&mut receiver, &control(Control::FileBegin { index: 0 }));
    desk.feed(&mut receiver, &data(&[1; 5]));

    let stall = Limits::default().stall_ms;
    let just_before = desk.now.plus(stall - 1);
    assert_eq!(
        receiver.tick(&mut desk.rules, just_before),
        ReceiverEvent::Nothing
    );
    let at_limit = desk.now.plus(stall);
    assert_eq!(
        receiver.tick(&mut desk.rules, at_limit),
        ReceiverEvent::Failed(FailCode::Stalled)
    );
    assert!(desk.files().is_empty());
    assert!(!desk.rules.is_busy());
}

/// An offer waiting for a person has no time limit: nothing is accepted or
/// refused because a clock moved.
#[test]
fn an_offer_waits_for_a_person_however_long() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    let entry = FileEntry {
        path: vec!["a.bin".into()],
        size: 1,
        sha256: sha(b"x"),
    };
    desk.feed(
        &mut receiver,
        &control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry],
        }),
    );
    desk.feed(
        &mut receiver,
        &control(Control::OfferEnd { count: 1, total: 1 }),
    );
    let much_later = desk.now.plus(10 * 24 * 3600 * 1000);
    assert_eq!(
        receiver.tick(&mut desk.rules, much_later),
        ReceiverEvent::Nothing
    );
    assert!(!receiver.is_over());
    assert!(desk.rules.is_busy());
    assert!(desk.files().is_empty());
}

// ── Cancel and Stop, from either side ───────────────────────────────────────

#[test]
fn the_sender_cancelling_mid_file_removes_the_half_file() {
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("done.txt"), b"first").unwrap();
    fs::write(source.path().join("half.bin"), pattern(200_000, 5)).unwrap();
    let plan = SendPlan::from_paths(&[
        source.path().join("done.txt"),
        source.path().join("half.bin"),
    ])
    .unwrap();

    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    // Run by hand until some bytes of the second file have been written.
    let mut data_frames = 0;
    while data_frames < 4 {
        let frame = sender.next_frame().unwrap().expect("more to send");
        if matches!(Frame::decode(&frame), Ok(Frame::Data(_))) {
            data_frames += 1;
        }
        if let ReceiverEvent::Offer(_) = desk.feed(&mut receiver, &frame) {
            desk.decide(&mut receiver, true);
        }
        for reply in receiver.take_outgoing() {
            sender.on_frame(&reply);
        }
    }
    assert!(desk.files().iter().any(|name| name.ends_with(".part")));

    sender.cancel();
    let cancel = sender.next_frame().unwrap().expect("the cancel frame");
    assert_eq!(decode(&cancel), Control::Cancel);
    assert!(sender.next_frame().unwrap().is_none());
    assert!(sender.is_over());

    assert_eq!(desk.feed(&mut receiver, &cancel), ReceiverEvent::Cancelled);
    // The file that was complete stays; the half one is gone.
    assert_eq!(desk.files(), ["done.txt"]);
    assert!(!desk.rules.is_busy());
}

#[test]
fn the_receiver_cancelling_stops_the_sender() {
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a.bin"), pattern(100_000, 9)).unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("a.bin")]).unwrap();

    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    for _ in 0..5 {
        let frame = sender.next_frame().unwrap().expect("more to send");
        if let ReceiverEvent::Offer(_) = desk.feed(&mut receiver, &frame) {
            desk.decide(&mut receiver, true);
        }
        for reply in receiver.take_outgoing() {
            sender.on_frame(&reply);
        }
    }
    receiver.cancel(&mut desk.rules);
    let out = receiver.take_outgoing();
    assert_eq!(decode(out.last().unwrap()), Control::Cancel);
    assert_eq!(sender.on_frame(out.last().unwrap()), SenderEvent::Cancelled);
    assert!(
        sender.next_frame().unwrap().is_none(),
        "nothing after a cancel"
    );
    assert!(desk.files().is_empty());
    assert!(!desk.rules.is_busy());
}

/// Stop for the device, or the cast ending: the slot is freed and the half
/// file removed, with nothing sent, because the channel is gone.
#[test]
fn the_session_ending_mid_file_cleans_up_and_says_nothing() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(&mut receiver, &["a.bin"], 10, sha(&[1; 10]));
    desk.feed(&mut receiver, &control(Control::FileBegin { index: 0 }));
    desk.feed(&mut receiver, &data(&[1; 5]));
    assert_eq!(desk.files().len(), 1);

    receiver.end(&mut desk.rules);
    assert!(receiver.take_outgoing().is_empty());
    assert!(desk.files().is_empty());
    assert!(!desk.rules.is_busy());
    assert!(receiver.is_over());
}

/// One transfer at a time on a device. A second sender is told `busy`, and
/// the first is not disturbed.
#[test]
fn a_second_offer_while_one_is_open_is_told_busy() {
    let mut desk = Desk::new();
    let mut first = desk.receiver();
    desk.accept_one(&mut first, &["a.bin"], 3, sha(b"abc"));

    let mut second = desk.receiver();
    let entry = FileEntry {
        path: vec!["b.bin".into()],
        size: 1,
        sha256: sha(b"x"),
    };
    desk.feed(
        &mut second,
        &control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry],
        }),
    );
    let end = control(Control::OfferEnd { count: 1, total: 1 });
    assert_eq!(
        desk.feed(&mut second, &end),
        ReceiverEvent::Failed(FailCode::Busy)
    );

    // The first transfer still completes.
    desk.feed(&mut first, &control(Control::FileBegin { index: 0 }));
    desk.feed(&mut first, &data(b"abc"));
    let done = desk.feed(&mut first, &control(Control::FileEnd { index: 0 }));
    assert_eq!(done, ReceiverEvent::Done { files: 1 });
    assert_eq!(desk.files(), ["a.bin"]);
}

/// A device with no Files grant is refused, however good its offer.
#[test]
fn an_offer_from_a_device_without_the_grant_is_refused() {
    let mut desk = Desk::new();
    desk.abilities = Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
    let mut receiver = desk.receiver();
    let entry = FileEntry {
        path: vec!["a.bin".into()],
        size: 1,
        sha256: sha(b"x"),
    };
    desk.feed(
        &mut receiver,
        &control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry],
        }),
    );
    let end = control(Control::OfferEnd { count: 1, total: 1 });
    assert_eq!(
        desk.feed(&mut receiver, &end),
        ReceiverEvent::Failed(FailCode::Offer)
    );
    assert!(desk.files().is_empty());
}

// ── Out of order, or not the protocol ───────────────────────────────────────

#[test]
fn file_bytes_before_a_person_accepted_are_never_written() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    let entry = FileEntry {
        path: vec!["a.bin".into()],
        size: 3,
        sha256: sha(b"abc"),
    };
    desk.feed(
        &mut receiver,
        &control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry],
        }),
    );
    desk.feed(
        &mut receiver,
        &control(Control::OfferEnd { count: 1, total: 3 }),
    );
    // Offered, nobody answered yet, and the sender starts anyway.
    let begin = control(Control::FileBegin { index: 0 });
    assert_eq!(
        desk.feed(&mut receiver, &begin),
        ReceiverEvent::CloseChannel
    );
    assert!(desk.files().is_empty());
    assert!(!desk.rules.is_busy());
    assert!(
        receiver.take_outgoing().is_empty(),
        "nothing is said to such a peer"
    );
}

#[test]
fn the_receiver_closes_the_channel_on_anything_that_is_not_the_protocol() {
    let garbage: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x09, 1, 2, 3],
        b"\x01not json".to_vec(),
        b"\x01{\"t\":\"reboot\"}".to_vec(),
        // Messages only a receiver sends.
        control(Control::Accept { z: None }),
        control(Control::Ack { bytes: 1 }),
        control(Control::Done),
        control(Control::Fail {
            reason: FailCode::Disk,
        }),
        // An offer part out of order.
        control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 1,
            files: vec![],
        }),
        // Data with no offer at all.
        data(b"abc"),
    ];
    for frame in garbage {
        let mut desk = Desk::new();
        let mut receiver = desk.receiver();
        assert_eq!(
            desk.feed(&mut receiver, &frame),
            ReceiverEvent::CloseChannel,
            "{:?}",
            &frame[..frame.len().min(12)]
        );
        assert!(receiver.is_over());
        assert!(desk.files().is_empty());
    }
}

#[test]
fn an_offer_that_does_not_add_up_or_is_too_large_is_refused() {
    let entry = |n: u32| FileEntry {
        path: vec![format!("f{n}.bin")],
        size: 2,
        sha256: [0; 32],
    };
    // The count or the total at the end does not match the parts.
    for (count, total) in [(2, 2), (1, 3), (0, 2)] {
        let mut desk = Desk::new();
        let mut receiver = desk.receiver();
        desk.feed(
            &mut receiver,
            &control(Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: 0,
                files: vec![entry(0)],
            }),
        );
        let end = control(Control::OfferEnd { count, total });
        assert_eq!(
            desk.feed(&mut receiver, &end),
            ReceiverEvent::Failed(FailCode::Offer),
            "count {count}, total {total}"
        );
    }

    // More offer bytes than the limit, in parts that are each fine.
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    let part = |seq: u32| {
        control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq,
            files: (0..100).map(entry).collect(),
        })
    };
    let mut bytes = 0;
    let mut seq = 0;
    let event = loop {
        let frame = part(seq);
        bytes += frame.len();
        seq += 1;
        match desk.feed(&mut receiver, &frame) {
            ReceiverEvent::Nothing => assert!(bytes <= MAX_OFFER_BYTES),
            event => break event,
        }
    };
    assert_eq!(event, ReceiverEvent::Failed(FailCode::Offer));
    assert!(bytes > MAX_OFFER_BYTES);
}

#[test]
fn the_sender_closes_the_channel_on_anything_that_is_not_the_protocol() {
    let fresh = || {
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("a.bin"), pattern(50_000, 2)).unwrap();
        let plan = SendPlan::from_paths(&[source.path().join("a.bin")]).unwrap();
        let mut sender = Sender::new(plan);
        while sender.next_frame().unwrap().is_some() {}
        (sender, source)
    };
    let accepted = || {
        let (mut sender, source) = fresh();
        sender.on_frame(&control(Control::Accept { z: None }));
        while sender.next_frame().unwrap().is_some() {}
        (sender, source)
    };

    // Before the person answered.
    for frame in [
        control(Control::Done),
        control(Control::FileOk { index: 0 }),
        control(Control::Ack { bytes: 1 }),
        data(b"abc"),
        vec![0x07],
    ] {
        let (mut sender, _source) = fresh();
        assert_eq!(sender.on_frame(&frame), SenderEvent::CloseChannel);
        assert!(sender.is_over());
    }

    // After everything was sent.
    for frame in [
        // Confirms more than was sent.
        control(Control::Ack { bytes: 50_001 }),
        // A file out of order.
        control(Control::FileOk { index: 1 }),
        // "Done" before the file was confirmed.
        control(Control::Done),
        // A second accept.
        control(Control::Accept { z: None }),
        // Something only a sender says.
        control(Control::FileBegin { index: 0 }),
    ] {
        let (mut sender, _source) = accepted();
        assert_eq!(sender.on_frame(&frame), SenderEvent::CloseChannel);
        assert!(sender.next_frame().unwrap().is_none());
    }

    // An ack may not go backwards.
    let (mut sender, _source) = accepted();
    assert_eq!(
        sender.on_frame(&control(Control::Ack { bytes: 100 })),
        SenderEvent::Nothing
    );
    assert_eq!(
        sender.on_frame(&control(Control::Ack { bytes: 99 })),
        SenderEvent::CloseChannel
    );
}

#[test]
fn a_fail_from_the_receiver_ends_the_send_with_its_reason() {
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a.bin"), b"abc").unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("a.bin")]).unwrap();
    let mut sender = Sender::new(plan);
    while sender.next_frame().unwrap().is_some() {}
    let fail = control(Control::Fail {
        reason: FailCode::Busy,
    });
    assert_eq!(sender.on_frame(&fail), SenderEvent::Failed(FailCode::Busy));
    assert!(sender.is_over());
    assert!(sender.next_frame().unwrap().is_none());
}

/// The offer carries each file's checksum, so the file must still be what it
/// was. If it changed, the sender stops and tells the receiver to cancel.
#[test]
fn a_file_that_changed_after_it_was_hashed_is_not_sent() {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.bin");
    fs::write(&path, pattern(1000, 4)).unwrap();
    let plan = SendPlan::from_paths(std::slice::from_ref(&path)).unwrap();
    let mut sender = Sender::new(plan);
    while sender.next_frame().unwrap().is_some() {}
    sender.on_frame(&control(Control::Accept { z: None }));

    fs::write(&path, b"shorter now").unwrap();
    assert!(matches!(sender.next_frame(), Err(SendError::SourceChanged)));
    let cancel = sender.next_frame().unwrap().expect("the cancel frame");
    assert_eq!(decode(&cancel), Control::Cancel);
    assert!(sender.next_frame().unwrap().is_none());
}

#[test]
fn nothing_to_send_is_an_error() {
    let source = tempfile::tempdir().unwrap();
    assert!(SendPlan::from_paths(&[]).is_err());
    let empty = source.path().join("empty-folder");
    fs::create_dir(&empty).unwrap();
    assert!(SendPlan::from_paths(&[empty]).is_err());
    assert!(SendPlan::from_paths(&[source.path().join("missing.txt")]).is_err());
}

// ── The sender's own checks ─────────────────────────────────────────────────

/// Accepted, with the first file not opened yet. Only the Unix-only tests
/// below use it.
#[cfg(unix)]
fn accepted(sender: &mut Sender) {
    while sender.next_frame().unwrap().is_some() {}
    assert_eq!(
        sender.on_frame(&control(Control::Accept { z: None })),
        SenderEvent::Accepted
    );
}

/// The file was swapped for a link after it was hashed: the link is not
/// followed, so what it points to is never read or sent.
#[cfg(unix)]
#[test]
fn a_file_swapped_for_a_link_after_hashing_is_not_sent() {
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.key");
    fs::write(&secret, b"private!").unwrap();
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.txt");
    fs::write(&path, b"harmless").unwrap();
    let mut sender = Sender::new(SendPlan::from_paths(std::slice::from_ref(&path)).unwrap());
    accepted(&mut sender);

    // Same size, so a length check alone would let it through.
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&secret, &path).unwrap();
    assert!(matches!(sender.next_frame(), Err(SendError::SourceChanged)));
    assert_eq!(
        decode(&sender.next_frame().unwrap().unwrap()),
        Control::Cancel
    );
    assert!(sender.next_frame().unwrap().is_none());
}

/// Another file of the same size moved into its place: the file opened is
/// not the file that was hashed.
#[cfg(unix)]
#[test]
fn a_file_replaced_by_another_of_the_same_size_is_not_sent() {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.txt");
    fs::write(&path, b"harmless").unwrap();
    let mut sender = Sender::new(SendPlan::from_paths(std::slice::from_ref(&path)).unwrap());
    accepted(&mut sender);

    let other = source.path().join("other.txt");
    fs::write(&other, b"replaced").unwrap();
    fs::rename(&other, &path).unwrap();
    assert!(matches!(sender.next_frame(), Err(SendError::SourceChanged)));
}

/// A FIFO put in the file's place is refused at once: opening one to read
/// would otherwise wait for a writer for ever.
#[cfg(unix)]
#[test]
fn a_file_swapped_for_a_fifo_is_refused_without_waiting() {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.txt");
    fs::write(&path, b"harmless").unwrap();
    let mut sender = Sender::new(SendPlan::from_paths(std::slice::from_ref(&path)).unwrap());
    accepted(&mut sender);

    fs::remove_file(&path).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(matches!(sender.next_frame(), Err(SendError::SourceChanged)));
    });
    let refused = rx.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(
        refused,
        Ok(true),
        "the sender waited on the FIFO or sent it"
    );
}

/// Cancel while the files are still being read stops the reading.
#[test]
fn a_plan_stops_reading_when_told_to() {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.bin");
    fs::write(&path, pattern(200 * 1024, 3)).unwrap();
    let stop = AtomicBool::new(true);
    let planned = SendPlan::from_paths_with(std::slice::from_ref(&path), &Limits::default(), &stop);
    assert!(matches!(planned, Err(PlanError::Cancelled)), "{planned:?}");
    stop.store(false, Ordering::SeqCst);
    assert!(SendPlan::from_paths_with(&[path], &Limits::default(), &stop).is_ok());
}

/// What the receiver would refuse is refused here first, from the listing
/// alone, before a byte is read: the unreadable file is never opened.
#[test]
fn the_sender_refuses_what_the_receiver_would_before_reading_a_byte() {
    let source = tempfile::tempdir().unwrap();
    let share = source.path().join("share");
    fs::create_dir_all(share.join("deep")).unwrap();
    fs::write(share.join("a.txt"), b"12").unwrap();
    fs::write(share.join("b.txt"), b"34").unwrap();
    fs::write(share.join("deep").join("c.txt"), b"56").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(share.join("b.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    }
    let stop = AtomicBool::new(false);
    let plan =
        |limits: Limits| SendPlan::from_paths_with(std::slice::from_ref(&share), &limits, &stop);
    let base = Limits::default();
    assert!(matches!(
        plan(Limits {
            max_files: 2,
            ..base
        }),
        Err(PlanError::TooMany)
    ));
    assert!(matches!(
        plan(Limits {
            max_total_bytes: 5,
            ..base
        }),
        Err(PlanError::TooBig)
    ));
    // share/deep/c.txt is three names.
    assert!(matches!(
        plan(Limits {
            max_depth: 2,
            ..base
        }),
        Err(PlanError::TooDeep)
    ));
    // "share/deep/c.txt" is 16 bytes.
    assert!(matches!(
        plan(Limits {
            max_path_bytes: 15,
            ..base
        }),
        Err(PlanError::PathTooLong)
    ));
    assert!(matches!(
        plan(Limits {
            max_name_bytes: 4,
            ..base
        }),
        Err(PlanError::BadName(_))
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(share.join("b.txt"), fs::Permissions::from_mode(0o600)).unwrap();
    }
    // Exactly at every limit is fine, and the receiver takes the offer.
    let exact = Limits {
        max_files: 3,
        max_total_bytes: 6,
        max_depth: 3,
        max_path_bytes: 16,
        max_name_bytes: 5,
        ..base
    };
    let plan = plan(exact).unwrap();
    assert_eq!(plan.file_count(), 3);
    let mut desk = Desk::new();
    desk.rules = QuickSend::new(exact);
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    let outcome = run(&mut desk, &mut sender, &mut receiver, true);
    assert_eq!(outcome.sender.last(), Some(&SenderEvent::Done));
}

/// One file more than the receiver takes by default is refused by the sender.
#[test]
fn more_files_than_the_receiver_takes_are_refused_by_the_sender() {
    let source = tempfile::tempdir().unwrap();
    let share = source.path().join("share");
    fs::create_dir(&share).unwrap();
    for n in 0..=Limits::default().max_files {
        fs::write(share.join(format!("{n}.txt")), b"x").unwrap();
    }
    assert!(matches!(
        SendPlan::from_paths(&[share]),
        Err(PlanError::TooMany)
    ));
}

/// A name that cannot be sent is told with the name and with the rule it
/// breaks, so the person can be told which file to rename and why. Neither
/// the text of the error nor its `Debug` holds the name: both may be logged.
#[cfg(unix)]
#[test]
fn a_bad_name_is_told_with_the_name_and_the_rule_it_breaks() {
    use openplay_abilities::quick_send::{NameError, NameProblem};

    let source = tempfile::tempdir().unwrap();
    for (name, problem) in [
        ("back\\slash.txt", NameProblem::Rule(NameError::PathLike)),
        ("a:b.txt", NameProblem::Rule(NameError::PathLike)),
        (
            "line\nbreak.txt",
            NameProblem::Rule(NameError::HiddenCharacter),
        ),
        ("what?.txt", NameProblem::Rule(NameError::BadCharacter)),
        ("CON", NameProblem::Rule(NameError::Reserved)),
        ("end. ", NameProblem::Ends),
        (" start.txt", NameProblem::Ends),
    ] {
        let folder = source.path().join("share");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("good.txt"), b"x").unwrap();
        fs::write(folder.join(name), b"x").unwrap();
        let planned = SendPlan::from_paths(std::slice::from_ref(&folder));
        let Err(PlanError::BadName(bad)) = &planned else {
            panic!("{name:?} must be refused for its name");
        };
        assert_eq!((bad.name.as_str(), bad.problem), (name, problem));
        let error = planned.unwrap_err();
        let said = format!("{error} {error:?}");
        assert!(!said.contains(name.trim()), "{said}");
        fs::remove_dir_all(&folder).unwrap();
    }
}

/// A folder with nothing but a link in it has no file to send, and the
/// error says that something was skipped. An empty folder says only "empty".
#[cfg(unix)]
#[test]
fn a_folder_with_only_a_link_says_that_links_are_skipped() {
    let source = tempfile::tempdir().unwrap();
    let target = source.path().join("target.txt");
    fs::write(&target, b"x").unwrap();
    let only_link = source.path().join("only-link");
    fs::create_dir(&only_link).unwrap();
    std::os::unix::fs::symlink(&target, only_link.join("link.txt")).unwrap();
    assert!(matches!(
        SendPlan::from_paths(&[only_link]),
        Err(PlanError::OnlySkipped)
    ));

    let empty = source.path().join("empty");
    fs::create_dir(&empty).unwrap();
    assert!(matches!(
        SendPlan::from_paths(&[empty]),
        Err(PlanError::Empty)
    ));
}

// ── A channel that says "not now" ───────────────────────────────────────────

/// A channel that takes only so many messages before it is busy, and hands
/// what it took to the test.
struct Narrow {
    room: std::cell::Cell<usize>,
    taken: std::cell::RefCell<Vec<Vec<u8>>>,
    closed: std::cell::Cell<bool>,
}

impl Narrow {
    fn new() -> Self {
        Self {
            room: std::cell::Cell::new(0),
            taken: std::cell::RefCell::new(Vec::new()),
            closed: std::cell::Cell::new(false),
        }
    }

    fn take(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.taken.borrow_mut())
    }
}

impl Channel for Narrow {
    fn send(&self, message: &[u8]) -> Result<(), ChannelError> {
        if self.closed.get() {
            return Err(ChannelError::Closed);
        }
        if self.room.get() == 0 {
            return Err(ChannelError::Busy);
        }
        self.room.set(self.room.get() - 1);
        self.taken.borrow_mut().push(message.to_vec());
        Ok(())
    }
}

/// Both ends over channels that are busy most of the time: every frame still
/// arrives, once, in order, and the files are intact.
#[test]
fn a_busy_channel_delays_frames_and_never_drops_or_reorders_them() {
    let source = tempfile::tempdir().unwrap();
    let big = pattern(700_000, 11);
    fs::write(source.path().join("big.bin"), &big).unwrap();
    fs::write(source.path().join("small.txt"), b"small").unwrap();
    let plan = SendPlan::from_paths(&[
        source.path().join("big.bin"),
        source.path().join("small.txt"),
    ])
    .unwrap();

    let mut desk = Desk::new();
    let (mut sender, mut receiver) = (Sender::new(plan), desk.receiver());
    let (to_receiver, to_sender) = (Narrow::new(), Narrow::new());
    let (mut sender_box, mut receiver_box) = (Outbox::new(), Outbox::new());
    let mut events = Vec::new();
    let mut busy_answers = 0;

    for round in 0..10_000 {
        // Room for a few messages some rounds, for none in others.
        to_receiver.room.set(round % 3);
        to_sender.room.set((round + 1) % 2);

        if sender_box.pump_sender(&mut sender, &to_receiver).unwrap() == Flush::Busy {
            busy_answers += 1;
        }
        for frame in to_receiver.take() {
            if let ReceiverEvent::Offer(_) = desk.feed(&mut receiver, &frame) {
                desk.decide(&mut receiver, true);
            }
        }
        if receiver_box.flush_receiver(&mut receiver, &to_sender) == Flush::Busy {
            busy_answers += 1;
        }
        for frame in to_sender.take() {
            events.push(sender.on_frame(&frame));
        }
        if sender.is_over() && receiver.is_over() && receiver_box.is_empty() {
            break;
        }
    }

    assert_eq!(events.last(), Some(&SenderEvent::Done));
    assert!(!events.contains(&SenderEvent::CloseChannel));
    assert!(busy_answers > 10, "the channels were hardly ever busy");
    assert!(sender_box.is_empty() && receiver_box.is_empty());
    assert_eq!(desk.files(), ["big.bin", "small.txt"]);
    assert_eq!(fs::read(desk.dir.path().join("big.bin")).unwrap(), big);
}

#[test]
fn a_closed_channel_is_reported_and_the_frame_is_kept_not_lost() {
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a.txt"), b"hello").unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("a.txt")]).unwrap();
    let mut sender = Sender::new(plan);
    let channel = Narrow::new();
    let mut outbox = Outbox::new();

    channel.closed.set(true);
    assert_eq!(outbox.pump_sender(&mut sender, &channel), Ok(Flush::Closed));
    assert!(channel.take().is_empty());
    assert!(!outbox.is_empty());
    assert!(!format!("{outbox:?}").contains("a.txt"));
}

/// A file that changed is reported, and the `cancel` still reaches the peer.
#[test]
fn a_changed_file_is_reported_and_the_cancel_is_still_sent() {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("a.bin");
    fs::write(&path, pattern(1000, 4)).unwrap();
    let plan = SendPlan::from_paths(std::slice::from_ref(&path)).unwrap();
    let mut sender = Sender::new(plan);
    let channel = Narrow::new();
    channel.room.set(100);
    let mut outbox = Outbox::new();
    assert_eq!(outbox.pump_sender(&mut sender, &channel), Ok(Flush::Sent));
    sender.on_frame(&control(Control::Accept { z: None }));
    channel.take();

    fs::write(&path, b"shorter now").unwrap();
    assert!(matches!(
        outbox.pump_sender(&mut sender, &channel),
        Err(SendError::SourceChanged)
    ));
    let sent = channel.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(decode(&sent[0]), Control::Cancel);
    assert!(outbox.is_empty());
}

// ── Nothing private in logs ─────────────────────────────────────────────────

/// The transfer code handles file names and file bytes. None of it may log,
/// print or build a debug text from them.
#[test]
fn the_transfer_code_never_logs_or_prints() {
    const FORBIDDEN: [&str; 8] = [
        "tracing",
        "log::",
        "println!",
        "eprintln!",
        "dbg!",
        ":?}",
        "#?}",
        "format_args",
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/quick_send");
    for file in ["channel.rs", "frame.rs", "receive.rs", "send.rs"] {
        let text = fs::read_to_string(dir.join(file)).unwrap();
        // The unit tests at the end of a file may format what they like.
        let code = text.split("#[cfg(test)]").next().unwrap();
        for word in FORBIDDEN {
            assert!(!code.contains(word), "{file} contains `{word}`");
        }
    }
}

#[test]
fn nothing_from_the_peer_shows_in_debug_output() {
    let mut desk = Desk::new();
    let mut receiver = desk.receiver();
    desk.accept_one(
        &mut receiver,
        &["secret-folder", "secret-name.txt"],
        3,
        sha(b"abc"),
    );
    desk.feed(&mut receiver, &control(Control::FileBegin { index: 0 }));

    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("secret-name.txt"), b"abc").unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("secret-name.txt")]).unwrap();
    let shown = format!(
        "{receiver:?} {plan:?} {:?}",
        Sender::new(plan_again(&source))
    );
    assert!(!shown.contains("secret"), "{shown}");
}

fn plan_again(source: &tempfile::TempDir) -> SendPlan {
    SendPlan::from_paths(&[source.path().join("secret-name.txt")]).unwrap()
}
