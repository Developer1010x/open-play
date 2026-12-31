//! Quick Send compression (`docs/quick-send-compression.md`): both ends
//! against each other with no network, and a receiver given hand-made `0x03`
//! frames that a well-behaved sender would not send.

use std::fs;
use std::path::PathBuf;

use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    Control, FailCode, FileEntry, Frame, Limits, QuickSend, Receiver, ReceiverEvent, SendPlan,
    Sender, SenderEvent, BLOCK_BYTES, BLOCK_FRAME_TYPE, COMPRESSION_NAME, FRAME_VERSION,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use openpresser::{BlockKind, Encoder};
use sha2::{Digest, Sha256};

const DEVICE: &str = "dev";
/// Size of the file the hand-made offers announce.
const ANNOUNCED: u64 = 200_000;

fn granted() -> Abilities {
    let mut abilities = Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
    let id = abilities
        .request(DEVICE, "Laptop", Ability::Files, Scope::Session)
        .unwrap()
        .id();
    abilities.decide(id, true);
    abilities
}

/// Text that compresses well.
fn text(len: usize) -> Vec<u8> {
    (0..)
        .flat_map(|i: u32| format!("line {i}: the quick brown fox\n").into_bytes())
        .take(len)
        .collect()
}

/// Bytes that do not compress.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

fn control(control: Control) -> Vec<u8> {
    Frame::Control(control).encode().unwrap()
}

fn read(frame: &[u8]) -> Control {
    match Frame::decode(frame) {
        Ok(Frame::Control(control)) => control,
        _ => panic!("not a control frame"),
    }
}

/// The first frame of a block, with whatever header the test wants.
fn head(plain_len: u32, packed_len: u32, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![BLOCK_FRAME_TYPE, BlockKind::Packed.byte()];
    frame.extend_from_slice(&plain_len.to_le_bytes());
    frame.extend_from_slice(&packed_len.to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

fn pack(plain: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    assert_eq!(
        Encoder::new(32).compress_block(plain, &mut packed),
        BlockKind::Packed
    );
    packed
}

/// A receiver in the middle of the first file of an accepted offer.
struct Desk {
    dir: tempfile::TempDir,
    rules: QuickSend,
    abilities: Abilities,
    receiver: Receiver,
    /// What the receiver answered to the offer.
    accept: Control,
}

impl Desk {
    fn new(offered: &[&str]) -> Self {
        Self::with_file(offered, ANNOUNCED, [0; 32])
    }

    fn with_file(offered: &[&str], size: u64, sha256: [u8; 32]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk {
            rules: QuickSend::new(Limits::default()),
            abilities: granted(),
            receiver: Receiver::new(dir.path(), DEVICE, "Laptop"),
            accept: Control::Done,
            dir,
        };
        desk.feed(&control(Control::OfferPart {
            v: FRAME_VERSION,
            seq: 0,
            files: vec![FileEntry {
                path: vec!["a.txt".into()],
                size,
                sha256,
            }],
            z: offered.iter().map(|name| name.to_string()).collect(),
        }));
        desk.feed(&control(Control::OfferEnd {
            count: 1,
            total: size,
        }));
        desk.receiver
            .decide(&mut desk.rules, &desk.abilities, true, Millis(0));
        desk.accept = read(&desk.receiver.take_outgoing()[0]);
        desk.feed(&control(Control::FileBegin { index: 0 }));
        desk
    }

    fn feed(&mut self, frame: &[u8]) -> ReceiverEvent {
        self.receiver
            .on_frame(&mut self.rules, &self.abilities, frame, Millis(0))
    }

    fn files_left(&self) -> usize {
        fs::read_dir(self.dir.path()).unwrap().count()
    }

    /// The last frame closed the channel and removed the half file.
    fn assert_closed(&self, event: ReceiverEvent) {
        assert_eq!(event, ReceiverEvent::CloseChannel);
        assert_eq!(self.files_left(), 0);
        assert!(!self.rules.is_busy());
    }

    /// The last frame failed the transfer as a block that cannot be restored.
    fn assert_bad_block(&mut self, event: ReceiverEvent) {
        assert_eq!(event, ReceiverEvent::Failed(FailCode::BadCompressedBlock));
        assert_eq!(
            read(self.receiver.take_outgoing().last().unwrap()),
            Control::Fail {
                reason: FailCode::BadCompressedBlock
            }
        );
        assert_eq!(self.files_left(), 0);
        assert_eq!(self.receiver.written(), 0);
    }
}

#[test]
fn a_block_that_decodes_to_more_than_it_claims_is_refused() {
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let packed = pack(&text(BLOCK_BYTES));
    let event = desk.feed(&head(packed.len() as u32 + 1, packed.len() as u32, &packed));
    desk.assert_bad_block(event);
}

#[test]
fn random_bytes_as_a_block_are_refused() {
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let event = desk.feed(&head(65_536, 1_000, &noise(1_000)));
    desk.assert_bad_block(event);
}

#[test]
fn a_block_cut_short_is_refused() {
    let plain = text(BLOCK_BYTES);
    let packed = pack(&plain);
    // Cut, and announced as cut: the decoder finds it.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let cut = &packed[..packed.len() / 2];
    let event = desk.feed(&head(plain.len() as u32, cut.len() as u32, cut));
    desk.assert_bad_block(event);
    // Announced whole, and the frame carries less.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let event = desk.feed(&head(plain.len() as u32, packed.len() as u32, cut));
    desk.assert_closed(event);
}

#[test]
fn a_block_in_more_frames_than_it_needs_is_refused() {
    let body = noise(40_000);
    // A first frame that is not full.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let event = desk.feed(&head(65_536, 40_000, &body[..100]));
    desk.assert_closed(event);
    // A later one that is not full.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    assert_eq!(
        desk.feed(&head(65_536, 40_000, &body[..16_374])),
        ReceiverEvent::Nothing
    );
    let mut short = vec![BLOCK_FRAME_TYPE];
    short.extend_from_slice(&body[..100]);
    let event = desk.feed(&short);
    desk.assert_closed(event);
}

#[test]
fn lengths_out_of_range_are_refused() {
    for (plain_len, packed_len) in [
        (0, 0),
        (0, 10),
        (65_537, 10),
        (100, 0),
        (100, 100),
        (100, 101),
        (u32::MAX, u32::MAX),
    ] {
        let mut desk = Desk::new(&[COMPRESSION_NAME]);
        let payload = vec![0u8; packed_len.min(100) as usize];
        let event = desk.feed(&head(plain_len, packed_len, &payload));
        desk.assert_closed(event);
    }
    // More than the file still lacks.
    let mut desk = Desk::with_file(&[COMPRESSION_NAME], 100, [0; 32]);
    let event = desk.feed(&head(101, 10, &[0; 10]));
    desk.assert_closed(event);
    // An unknown kind, and frames too short to hold a header.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let mut frame = head(100, 1, &[0]);
    frame[1] = 2;
    let event = desk.feed(&frame);
    desk.assert_closed(event);
    for len in 1..10 {
        let mut desk = Desk::new(&[COMPRESSION_NAME]);
        let event = desk.feed(&head(100, 1, &[0])[..len]);
        desk.assert_closed(event);
    }
}

#[test]
fn a_block_when_compression_was_not_agreed_closes_the_channel() {
    let packed = pack(&text(1000));
    for offered in [&[][..], &["ppmo1"][..]] {
        let mut desk = Desk::new(offered);
        assert_eq!(desk.accept, Control::Accept { z: None });
        let event = desk.feed(&head(1000, packed.len() as u32, &packed));
        desk.assert_closed(event);
    }
}

#[test]
fn nothing_but_the_rest_of_a_block_may_follow_it() {
    for next in [
        Frame::Data(b"x").encode().unwrap(),
        control(Control::FileEnd { index: 0 }),
    ] {
        let mut desk = Desk::new(&[COMPRESSION_NAME]);
        desk.feed(&head(65_536, 40_000, &noise(16_374)));
        let event = desk.feed(&next);
        desk.assert_closed(event);
    }
    // Cancel is still taken, and frees everything.
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    desk.feed(&head(65_536, 40_000, &noise(16_374)));
    assert_eq!(
        desk.feed(&control(Control::Cancel)),
        ReceiverEvent::Cancelled
    );
    assert_eq!(desk.files_left(), 0);
}

/// The channel closes, or files are stopped, while a block is half here or
/// just written: the half file goes and the slot is free, as without
/// compression. Unpacking runs inside `on_frame`, so nothing is left running.
#[test]
fn a_channel_that_closes_during_a_block_leaves_no_half_file() {
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    desk.feed(&head(65_536, 40_000, &noise(16_374)));
    assert_eq!(desk.files_left(), 1);
    desk.receiver.end(&mut desk.rules);
    assert!(desk.receiver.is_over());
    assert_eq!(desk.files_left(), 0);
    assert!(!desk.rules.is_busy());

    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let plain = text(BLOCK_BYTES);
    let packed = pack(&plain);
    assert_eq!(
        desk.feed(&head(plain.len() as u32, packed.len() as u32, &packed)),
        ReceiverEvent::Nothing
    );
    assert_eq!(desk.receiver.written(), BLOCK_BYTES as u64);
    desk.receiver.end(&mut desk.rules);
    assert_eq!(desk.files_left(), 0);
    assert!(!desk.rules.is_busy());
}

#[test]
fn frames_of_an_unfinished_block_do_not_hold_off_the_stall_timer() {
    let mut desk = Desk::new(&[COMPRESSION_NAME]);
    let late = Millis(Limits::default().stall_ms);
    let event = desk.receiver.on_frame(
        &mut desk.rules,
        &desk.abilities,
        &head(65_536, 40_000, &noise(16_374)),
        Millis(late.0 - 1),
    );
    assert_eq!(event, ReceiverEvent::Nothing);
    assert_eq!(
        desk.receiver.tick(&mut desk.rules, late),
        ReceiverEvent::Failed(FailCode::Stalled)
    );
    assert_eq!(desk.files_left(), 0);
}

fn plan_of(files: &[(&str, Vec<u8>)]) -> (tempfile::TempDir, SendPlan) {
    let source = tempfile::tempdir().unwrap();
    let folder = source.path().join("Folder");
    fs::create_dir(&folder).unwrap();
    for (name, data) in files {
        fs::write(folder.join(name), data).unwrap();
    }
    let plan = SendPlan::from_paths(&[folder]).unwrap();
    (source, plan)
}

/// What one whole transfer used.
#[derive(Default)]
struct Seen {
    blocks: usize,
    block_frames: usize,
    jobs: usize,
}

/// Runs a transfer to its end. `to_receiver` may change each frame on the way.
fn transfer(
    files: &[(&str, Vec<u8>)],
    compressing: bool,
    to_receiver: impl Fn(Vec<u8>) -> Vec<u8>,
) -> Seen {
    let (_source, plan) = plan_of(files);
    let mut sender = if compressing {
        Sender::compressing(plan)
    } else {
        Sender::new(plan)
    };
    let downloads = tempfile::tempdir().unwrap();
    let abilities = granted();
    let mut rules = QuickSend::new(Limits::default());
    let mut receiver = Receiver::new(downloads.path(), DEVICE, "Laptop");
    let mut seen = Seen::default();
    let mut done = false;
    while !done {
        let mut moved = false;
        while let Some(frame) = sender.next_frame().unwrap() {
            moved = true;
            if frame[0] == BLOCK_FRAME_TYPE {
                seen.block_frames += 1;
                seen.blocks += usize::from(frame.len() >= 10 && frame[1] == 1);
            }
            let event = receiver.on_frame(&mut rules, &abilities, &to_receiver(frame), Millis(0));
            match event {
                ReceiverEvent::Offer(_) => {
                    receiver.decide(&mut rules, &abilities, true, Millis(0));
                }
                ReceiverEvent::CloseChannel | ReceiverEvent::Failed(_) => panic!("{event:?}"),
                _ => {}
            }
        }
        if let Some(job) = sender.take_block() {
            moved = true;
            seen.jobs += 1;
            assert!(
                sender.next_frame().unwrap().is_none(),
                "one block at a time"
            );
            sender.block_ready(job.compress());
        }
        for frame in receiver.take_outgoing() {
            moved = true;
            match sender.on_frame(&frame) {
                SenderEvent::Done => done = true,
                SenderEvent::Nothing | SenderEvent::Accepted => {}
                event => panic!("{event:?}"),
            }
        }
        assert!(moved || done, "the transfer is stuck");
    }
    for (name, data) in files {
        let saved = fs::read(downloads.path().join("Folder").join(name)).unwrap();
        assert_eq!(
            Sha256::digest(saved),
            Sha256::digest(data),
            "a file differs"
        );
    }
    seen
}

#[test]
fn text_is_sent_packed_and_arrives_equal() {
    let files = [
        ("a.txt", text(3 * BLOCK_BYTES + 17)),
        ("b.txt", text(5)),
        ("c.txt", Vec::new()),
        ("d.txt", text(20 * BLOCK_BYTES)),
    ];
    let seen = transfer(&files, true, |frame| frame);
    assert!(seen.blocks >= 23, "{} blocks", seen.blocks);
    assert!(seen.block_frames >= seen.blocks);
}

#[test]
fn noise_is_sent_plain_and_is_given_up_on() {
    let files = [("a.bin", noise(20 * BLOCK_BYTES))];
    let seen = transfer(&files, true, |frame| frame);
    assert_eq!(seen.block_frames, 0);
    assert_eq!(seen.jobs, 4, "no more than the probe");
}

/// A file that starts to shrink within the probe is compressed to its end,
/// noise and all.
#[test]
fn one_block_that_shrinks_keeps_the_file_compressing() {
    let mut data = noise(3 * BLOCK_BYTES);
    data.extend(text(BLOCK_BYTES));
    data.extend(noise(8 * BLOCK_BYTES));
    let seen = transfer(&[("a.bin", data)], true, |frame| frame);
    assert_eq!(seen.jobs, 12);
    assert_eq!(seen.blocks, 1);
}

/// A receiver from before this format ignores the `z` key: taking it out of
/// the offer is what such a receiver reads.
#[test]
fn a_new_sender_and_an_old_receiver_finish_plain() {
    let files = [("a.txt", text(2 * BLOCK_BYTES))];
    let without_z = |frame: Vec<u8>| {
        let offer = frame[0] == 1 && matches!(read(&frame), Control::OfferPart { .. });
        if !offer {
            return frame;
        }
        let Control::OfferPart { v, seq, files, .. } = read(&frame) else {
            unreachable!()
        };
        control(Control::OfferPart {
            v,
            seq,
            files,
            z: Vec::new(),
        })
    };
    let seen = transfer(&files, true, without_z);
    assert_eq!((seen.block_frames, seen.jobs), (0, 0));
}

#[test]
fn an_old_sender_and_a_new_receiver_finish_plain() {
    let files = [("a.txt", text(2 * BLOCK_BYTES))];
    let seen = transfer(&files, false, |frame| {
        assert!(!frame.windows(4).any(|w| w == br#""z":"#));
        frame
    });
    assert_eq!((seen.block_frames, seen.jobs), (0, 0));
}

/// Offers a file and gives the sender `accept`.
fn accepted(compressing: bool, z: Option<&str>) -> (tempfile::TempDir, Sender, SenderEvent) {
    let (source, plan) = plan_of(&[("a.txt", text(3 * BLOCK_BYTES))]);
    let mut sender = if compressing {
        Sender::compressing(plan)
    } else {
        Sender::new(plan)
    };
    while sender.next_frame().unwrap().is_some() {}
    let event = sender.on_frame(&control(Control::Accept {
        z: z.map(str::to_string),
    }));
    (source, sender, event)
}

#[test]
fn a_format_that_was_not_offered_closes_the_channel() {
    for (compressing, z) in [(false, COMPRESSION_NAME), (true, "ppmo1"), (true, "")] {
        let (_source, _sender, event) = accepted(compressing, Some(z));
        assert_eq!(event, SenderEvent::CloseChannel);
    }
}

#[test]
fn a_block_finished_after_cancel_is_not_sent() {
    let (_source, mut sender, _) = accepted(true, Some(COMPRESSION_NAME));
    sender.next_frame().unwrap().expect("file_begin");
    assert!(sender.next_frame().unwrap().is_none());
    let job = sender.take_block().expect("a block to compress");
    assert!(sender.take_block().is_none(), "one at a time");
    sender.cancel();
    sender.block_ready(job.compress());
    assert_eq!(
        read(&sender.next_frame().unwrap().unwrap()),
        Control::Cancel
    );
    assert!(sender.next_frame().unwrap().is_none());
    assert!(sender.take_block().is_none());
    assert!(sender.is_over());
}

#[test]
fn debug_output_of_a_block_holds_no_file_byte() {
    let (_source, mut sender, _) = accepted(true, Some(COMPRESSION_NAME));
    sender.next_frame().unwrap();
    sender.next_frame().unwrap();
    let job = sender.take_block().unwrap();
    let shown = format!("{job:?}");
    let done = format!("{:?}", job.compress());
    assert!(!shown.contains("fox") && !done.contains("fox"));
    assert_eq!(shown, "BlockJob(65536 bytes)");
}
