//! The receiving end of a transfer: frames in, files on disk, frames out.
//!
//! [`Receiver`] is given every message that arrives on one `files` data
//! channel. It rebuilds the offer, asks [`QuickSend`] (the rules) at every
//! step, writes each file into a temporary file, and moves it into place only
//! after the rules have verified its size and checksum. What it wants sent
//! back (`accept`, `ack`, `file_ok`...) collects in an outbox the caller
//! drains with [`Receiver::take_outgoing`].
//!
//! It has no channel, no clock and no window of its own: the caller passes the
//! time in, and carries the frames. So both ends can be run against each other
//! in a test with no network.
//!
//! Nothing is written before a person accepts. Every way a transfer can end
//! badly deletes the file in progress; files already in place stay.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use openpresser::{BlockKind, Decoder};

use super::block::{Assembly, BLOCK_FRAME_TYPE, COMPRESSION_NAME};
use super::dest::{create_folder_root, create_temp, ensure_subdir, install};
use super::frame::{Control, FailCode, FileEntry, Frame};
use super::transfer::{
    Decision, FailReason, FileOffer, IncomingOffer, OfferError, QuickSend, ReceiveError, TransferId,
};
use crate::input::Millis;
use crate::Abilities;

/// Most bytes of offer frames accepted for one transfer. Under the unread
/// limit of a data channel, so a whole offer fits even if nothing reads it
/// for a moment.
pub const MAX_OFFER_BYTES: usize = 512 * 1024;

/// How many written bytes between two `ack`s. Small against the sender's
/// window, so the sender is never starved; large enough not to answer every
/// frame.
pub const ACK_EVERY_BYTES: u64 = 64 * 1024;

/// What a call changed, for the caller to act on.
#[derive(Debug, PartialEq, Eq)]
pub enum ReceiverEvent {
    /// Nothing the caller needs to do, besides sending the outbox.
    Nothing,
    /// A complete offer passed the rules. Show it and ask a person, then call
    /// [`Receiver::decide`].
    Offer(IncomingOffer),
    /// One file is in place.
    FileSaved { index: usize },
    /// Every file is in place. The transfer is over.
    Done { files: usize },
    /// The sender withdrew. The transfer is over.
    Cancelled,
    /// The transfer is over, with the reason sent to the sender.
    Failed(FailCode),
    /// The peer sent something that is not part of the protocol. Close the
    /// channel. Nothing more is sent.
    CloseChannel,
}

enum Stage {
    /// Offer parts are arriving.
    Collecting {
        files: Vec<FileOffer>,
        bytes: usize,
        next_seq: u32,
    },
    /// Waiting for a person.
    Offered(TransferId),
    /// Accepted: between files, or inside one.
    Receiving(TransferId),
    /// Over, for any reason. Every later frame closes the channel.
    Over,
}

struct OpenFile {
    index: usize,
    folder: PathBuf,
    temp: PathBuf,
    file: File,
    /// The compressed block being put together, freed with the file.
    block: Assembly,
}

/// What restoring compressed blocks takes, kept from one block to the next.
#[derive(Default)]
struct Unpacker {
    decoder: Decoder,
    plain: Vec<u8>,
    /// Makes the next block panic where the decoder runs.
    #[cfg(test)]
    panics: bool,
}

impl Unpacker {
    /// Restores one block into `plain`. False if it cannot be restored.
    ///
    /// A panic in the decoder counts as that too: the caller holds the lock
    /// on the transfer rules, and a panic passing through it would poison the
    /// lock and end Quick Send until the app starts again. No input is known
    /// to make the decoder panic. After `false` this must not be used again.
    fn restore(&mut self, packed: &[u8], plain_len: usize) -> bool {
        let Unpacker { decoder, plain, .. } = self;
        #[cfg(test)]
        let panics = self.panics;
        catch_unwind(AssertUnwindSafe(|| {
            #[cfg(test)]
            assert!(!panics, "a decoder panic, made by a test");
            decoder
                .decompress_block(BlockKind::Packed, packed, plain_len, plain)
                .is_ok()
        }))
        .unwrap_or(false)
    }
}

/// One incoming transfer on one `files` channel.
pub struct Receiver {
    base: PathBuf,
    device_id: String,
    display_name: String,
    stage: Stage,
    open: Option<OpenFile>,
    /// The folder made for each top-level folder name of this transfer.
    roots: HashMap<String, PathBuf>,
    written: u64,
    acked: u64,
    saved: usize,
    outbox: Vec<Vec<u8>>,
    /// The sender offered a compressed format this build reads.
    offered_compression: bool,
    /// Set once that was accepted; only then is `0x03` read.
    unpacker: Option<Box<Unpacker>>,
}

// By hand: the fields hold paths and names chosen by the sender.
impl std::fmt::Debug for Receiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Receiver { .. }")
    }
}

impl Receiver {
    /// A receiver that saves into `base` (the Downloads folder, or a folder
    /// inside it). `device_id` and `display_name` are those of the session
    /// this channel belongs to, never values from the channel itself.
    pub fn new(base: impl Into<PathBuf>, device_id: &str, display_name: &str) -> Self {
        Self {
            base: base.into(),
            device_id: device_id.to_string(),
            display_name: display_name.to_string(),
            stage: Stage::Collecting {
                files: Vec::new(),
                bytes: 0,
                next_seq: 0,
            },
            open: None,
            roots: HashMap::new(),
            written: 0,
            acked: 0,
            saved: 0,
            outbox: Vec::new(),
            offered_compression: false,
            unpacker: None,
        }
    }

    /// The frames to send to the peer, in order. Send all of them.
    pub fn take_outgoing(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.outbox)
    }

    /// File bytes written so far in this transfer.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// True while a transfer accepted with compressed blocks is running.
    pub fn compression_agreed(&self) -> bool {
        self.unpacker.is_some()
    }

    /// True once the transfer is over, for any reason.
    pub fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Over)
    }

    /// One message arrived on the channel.
    pub fn on_frame(
        &mut self,
        rules: &mut QuickSend,
        abilities: &Abilities,
        message: &[u8],
        now: Millis,
    ) -> ReceiverEvent {
        if message.first() == Some(&BLOCK_FRAME_TYPE) {
            return self.on_block(rules, message, now);
        }
        let Ok(frame) = Frame::decode(message) else {
            return self.close(rules);
        };
        match frame {
            Frame::Data(bytes) => self.on_data(rules, bytes, now),
            Frame::Control(Control::OfferPart { seq, files, z, .. }) => {
                if seq == 0 && matches!(self.stage, Stage::Collecting { .. }) {
                    self.offered_compression = z.iter().any(|name| name == COMPRESSION_NAME);
                }
                self.on_offer_part(rules, seq, files, message.len())
            }
            Frame::Control(Control::OfferEnd { count, total }) => {
                self.on_offer_end(rules, abilities, count, total, now)
            }
            Frame::Control(Control::FileBegin { index }) => self.on_file_begin(rules, index, now),
            Frame::Control(Control::FileEnd { index }) => self.on_file_end(rules, index, now),
            Frame::Control(Control::Cancel) => {
                if self.is_over() {
                    return self.close(rules);
                }
                self.abandon(rules);
                ReceiverEvent::Cancelled
            }
            // Only a receiver sends these. From a sender they are not protocol.
            Frame::Control(
                Control::Accept { .. }
                | Control::Decline
                | Control::Ack { .. }
                | Control::FileOk { .. }
                | Control::Done
                | Control::Fail { .. },
            ) => self.close(rules),
        }
    }

    /// A person answered the offer.
    pub fn decide(
        &mut self,
        rules: &mut QuickSend,
        abilities: &Abilities,
        allow: bool,
        now: Millis,
    ) -> ReceiverEvent {
        let Stage::Offered(id) = self.stage else {
            return ReceiverEvent::Nothing;
        };
        match rules.decide(abilities, id, allow, now) {
            Decision::Accepted => {
                self.stage = Stage::Receiving(id);
                let z = self.offered_compression.then(|| {
                    self.unpacker = Some(Box::default());
                    COMPRESSION_NAME.to_string()
                });
                self.send(Control::Accept { z });
                ReceiverEvent::Nothing
            }
            Decision::Declined | Decision::Stale => {
                self.stage = Stage::Over;
                self.send(Control::Decline);
                ReceiverEvent::Cancelled
            }
        }
    }

    /// Time passed. A transfer with no byte for too long fails here.
    pub fn tick(&mut self, rules: &mut QuickSend, now: Millis) -> ReceiverEvent {
        if !matches!(self.stage, Stage::Receiving(_)) {
            return ReceiverEvent::Nothing;
        }
        match rules.tick(now) {
            Some(reason) => self.fail(rules, fail_code(reason)),
            None => ReceiverEvent::Nothing,
        }
    }

    /// The person here pressed Cancel. Tells the sender and cleans up.
    pub fn cancel(&mut self, rules: &mut QuickSend) {
        if self.is_over() {
            return;
        }
        self.send(Control::Cancel);
        self.abandon(rules);
    }

    /// The channel or the session is gone, or Stop was pressed for this
    /// device. Cleans up and sends nothing: there is nobody to send to.
    pub fn end(&mut self, rules: &mut QuickSend) {
        if !self.is_over() {
            self.abandon(rules);
        }
    }

    fn on_offer_part(
        &mut self,
        rules: &mut QuickSend,
        seq: u32,
        part: Vec<FileEntry>,
        frame_bytes: usize,
    ) -> ReceiverEvent {
        let Stage::Collecting {
            files,
            bytes,
            next_seq,
        } = &mut self.stage
        else {
            return self.close(rules);
        };
        if seq != *next_seq {
            return self.close(rules);
        }
        *next_seq += 1;
        *bytes += frame_bytes;
        if *bytes > MAX_OFFER_BYTES {
            return self.fail(rules, FailCode::Offer);
        }
        for entry in part {
            // The last name is the file, the ones before it its folders.
            let mut dir = entry.path;
            let Some(name) = dir.pop() else {
                return self.fail(rules, FailCode::Offer);
            };
            files.push(FileOffer {
                dir,
                name,
                size: entry.size,
                sha256: entry.sha256,
            });
        }
        ReceiverEvent::Nothing
    }

    fn on_offer_end(
        &mut self,
        rules: &mut QuickSend,
        abilities: &Abilities,
        count: u32,
        total: u64,
        now: Millis,
    ) -> ReceiverEvent {
        let Stage::Collecting { files, .. } = &mut self.stage else {
            return self.close(rules);
        };
        let files = std::mem::take(files);
        // What the sender says it sent must be what arrived.
        let announced = files
            .iter()
            .try_fold(0u64, |sum, f| sum.checked_add(f.size));
        if u32::try_from(files.len()) != Ok(count) || announced != Some(total) {
            return self.fail(rules, FailCode::Offer);
        }
        match rules.offer(abilities, &self.device_id, &self.display_name, &files, now) {
            Ok(offer) => {
                self.stage = Stage::Offered(offer.id);
                ReceiverEvent::Offer(offer)
            }
            Err(OfferError::Busy) => self.fail(rules, FailCode::Busy),
            Err(_) => self.fail(rules, FailCode::Offer),
        }
    }

    fn on_file_begin(&mut self, rules: &mut QuickSend, index: u32, now: Millis) -> ReceiverEvent {
        let Stage::Receiving(id) = self.stage else {
            return self.close(rules);
        };
        if self.open.is_some() {
            return self.fail(rules, FailCode::Protocol);
        }
        let started = match rules.begin_file(id, now) {
            Ok(started) => started,
            Err(e) => return self.receive_error(rules, e),
        };
        // The rules number the files themselves. The sender's number is only
        // checked against that, never used.
        if usize::try_from(index) != Ok(started.index) {
            return self.fail(rules, FailCode::Protocol);
        }
        let opened = self
            .folder_for(&started.dir)
            .and_then(|folder| Ok((create_temp(&folder, id, started.index)?, folder)));
        match opened {
            Ok(((temp, file), folder)) => {
                self.open = Some(OpenFile {
                    index: started.index,
                    folder,
                    temp,
                    file,
                    block: Assembly::default(),
                });
                ReceiverEvent::Nothing
            }
            Err(_) => self.fail(rules, FailCode::Disk),
        }
    }

    fn on_data(&mut self, rules: &mut QuickSend, bytes: &[u8], now: Millis) -> ReceiverEvent {
        let Stage::Receiving(id) = self.stage else {
            return self.close(rules);
        };
        let Some(open) = &self.open else {
            return self.fail(rules, FailCode::Protocol);
        };
        // Plain bytes in the middle of a block would be out of order.
        if open.block.is_pending() {
            return self.close(rules);
        }
        self.take_bytes(rules, id, bytes, now)
    }

    /// A `0x03` frame. Only the whole block counts as progress: its bytes go
    /// to the rules once it is restored.
    fn on_block(&mut self, rules: &mut QuickSend, message: &[u8], now: Millis) -> ReceiverEvent {
        let (Stage::Receiving(id), Some(_)) = (&self.stage, &self.unpacker) else {
            return self.close(rules);
        };
        let id = *id;
        let owed = rules.bytes_owed_for_current_file(id);
        let (Some(open), Some(owed)) = (self.open.as_mut(), owed) else {
            return self.fail(rules, FailCode::Protocol);
        };
        // Taken out so that the plain bytes can be handed on; `abandon` then
        // has nothing left of it to free.
        let Some(mut unpacker) = self.unpacker.take() else {
            return self.close(rules);
        };
        let restored = match open.block.push(message, owed) {
            Err(_) => return self.close(rules),
            Ok(None) => {
                self.unpacker = Some(unpacker);
                return ReceiverEvent::Nothing;
            }
            Ok(Some((plain_len, packed))) => unpacker.restore(packed, plain_len),
        };
        if !restored {
            // The unpacker is dropped here, whatever state it is in.
            return self.fail(rules, FailCode::BadCompressedBlock);
        }
        let event = self.take_bytes(rules, id, &unpacker.plain, now);
        if !self.is_over() {
            self.unpacker = Some(unpacker);
        }
        event
    }

    /// Checks, writes and counts plain bytes of the file in progress.
    fn take_bytes(
        &mut self,
        rules: &mut QuickSend,
        id: TransferId,
        bytes: &[u8],
        now: Millis,
    ) -> ReceiverEvent {
        // The rules first: a byte over the announced size is never written.
        if let Err(e) = rules.chunk(id, bytes, now) {
            return self.receive_error(rules, e);
        }
        let written = self
            .open
            .as_mut()
            .is_some_and(|open| open.file.write_all(bytes).is_ok());
        if !written {
            return self.fail(rules, FailCode::Disk);
        }
        self.written += bytes.len() as u64;
        if self.written - self.acked >= ACK_EVERY_BYTES {
            self.ack();
        }
        ReceiverEvent::Nothing
    }

    fn on_file_end(&mut self, rules: &mut QuickSend, index: u32, now: Millis) -> ReceiverEvent {
        let Stage::Receiving(id) = self.stage else {
            return self.close(rules);
        };
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.block.is_pending())
        {
            return self.close(rules);
        }
        let Some(open) = self.open.take() else {
            return self.fail(rules, FailCode::Protocol);
        };
        if usize::try_from(index) != Ok(open.index) {
            let _ = fs::remove_file(&open.temp);
            return self.fail(rules, FailCode::Protocol);
        }
        let verified = match rules.end_file(id) {
            Ok(verified) => verified,
            Err(e) => {
                let _ = fs::remove_file(&open.temp);
                return self.receive_error(rules, e);
            }
        };
        // Everything on disk before the file gets its real name.
        let OpenFile {
            folder, temp, file, ..
        } = open;
        let in_place = file
            .sync_all()
            .is_ok()
            .then(|| install(&temp, &folder, &verified.name).ok())
            .flatten();
        if in_place.is_none() {
            let _ = fs::remove_file(&temp);
            return self.fail(rules, FailCode::Disk);
        }
        // Writing to disk took as long as it took. The sender cannot send the
        // next file before it hears `FileOk`, so that wait is not its silence.
        rules.file_saved(now);
        self.saved += 1;
        self.ack();
        self.send(Control::FileOk { index });
        if verified.transfer_done {
            self.stage = Stage::Over;
            self.send(Control::Done);
            return ReceiverEvent::Done { files: self.saved };
        }
        ReceiverEvent::FileSaved {
            index: verified.index,
        }
    }

    /// The folder a file goes in: `base` for a file sent by itself, or the
    /// folders named in `dir`, below a top folder made new for this transfer.
    fn folder_for(&mut self, dir: &[String]) -> Result<PathBuf, super::dest::DestError> {
        let Some((top, below)) = dir.split_first() else {
            return Ok(self.base.clone());
        };
        let mut folder = match self.roots.get(top) {
            Some(root) => root.clone(),
            None => {
                let root = create_folder_root(&self.base, top)?;
                self.roots.insert(top.clone(), root.clone());
                root
            }
        };
        for name in below {
            folder = ensure_subdir(&folder, name)?;
        }
        Ok(folder)
    }

    fn receive_error(&mut self, rules: &mut QuickSend, error: ReceiveError) -> ReceiverEvent {
        match error {
            ReceiveError::Failed(reason) => self.fail(rules, fail_code(reason)),
            ReceiveError::Stale | ReceiveError::WrongState => self.fail(rules, FailCode::Protocol),
        }
    }

    /// Ends the transfer and tells the sender why.
    fn fail(&mut self, rules: &mut QuickSend, code: FailCode) -> ReceiverEvent {
        self.send(Control::Fail { reason: code });
        self.abandon(rules);
        ReceiverEvent::Failed(code)
    }

    /// Ends the transfer because the peer is not speaking the protocol.
    /// Nothing is sent: the caller closes the channel.
    fn close(&mut self, rules: &mut QuickSend) -> ReceiverEvent {
        self.abandon(rules);
        ReceiverEvent::CloseChannel
    }

    /// Frees the rules' slot if this transfer holds it, and deletes the file
    /// in progress. Files already in place stay.
    fn abandon(&mut self, rules: &mut QuickSend) {
        if let Stage::Offered(id) | Stage::Receiving(id) = self.stage {
            rules.cancel(id);
        }
        self.stage = Stage::Over;
        self.unpacker = None;
        if let Some(open) = self.open.take() {
            drop(open.file);
            let _ = fs::remove_file(&open.temp);
        }
    }

    fn ack(&mut self) {
        self.acked = self.written;
        self.send(Control::Ack {
            bytes: self.written,
        });
    }

    fn send(&mut self, control: Control) {
        // A control frame this small always fits in one message.
        if let Ok(bytes) = Frame::Control(control).encode() {
            self.outbox.push(bytes);
        }
    }
}

fn fail_code(reason: FailReason) -> FailCode {
    match reason {
        FailReason::Overrun => FailCode::Overrun,
        FailReason::Short => FailCode::Short,
        FailReason::BadChecksum => FailCode::BadChecksum,
        FailReason::Stalled => FailCode::Stalled,
        // The sender is told with `cancel`, not `fail`; this is not reached
        // from the calls above, and maps to the closest code if it ever is.
        FailReason::Cancelled => FailCode::Protocol,
    }
}

/// The folder a file was put in, for callers that show where things went.
/// Kept out of [`ReceiverEvent`] so that no path is in a `Debug` output.
impl Receiver {
    /// The top folders made for this transfer, one per folder that was sent.
    pub fn folders_made(&self) -> impl Iterator<Item = &Path> {
        self.roots.values().map(PathBuf::as_path)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use openpresser::Encoder;

    use super::*;
    use crate::quick_send::{Limits, FRAME_VERSION};
    use crate::{Ability, Scope};
    use openplay_crypto::pairing::PairedStore;

    /// A decoder that panics fails the transfer like any block that cannot be
    /// restored, and the lock the caller holds meanwhile stays usable.
    #[test]
    fn a_panic_in_the_decoder_fails_the_transfer_and_poisons_no_lock() {
        let dir = tempfile::tempdir().unwrap();
        let mut abilities =
            Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
        let prompt = abilities
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        // As the receiver app holds the rules: behind a lock, for each frame.
        let rules = Mutex::new(QuickSend::new(Limits::default()));
        let mut receiver = Receiver::new(dir.path(), "dev", "Laptop");
        let control = |control| Frame::Control(control).encode().unwrap();
        let plain = b"the quick brown fox ".repeat(100);
        for frame in [
            control(Control::OfferPart {
                v: FRAME_VERSION,
                seq: 0,
                files: vec![FileEntry {
                    path: vec!["a.txt".into()],
                    size: plain.len() as u64,
                    sha256: [0; 32],
                }],
                z: vec![COMPRESSION_NAME.to_string()],
            }),
            control(Control::OfferEnd {
                count: 1,
                total: plain.len() as u64,
            }),
        ] {
            receiver.on_frame(&mut rules.lock().unwrap(), &abilities, &frame, Millis(0));
        }
        receiver.decide(&mut rules.lock().unwrap(), &abilities, true, Millis(0));
        let begin = control(Control::FileBegin { index: 0 });
        receiver.on_frame(&mut rules.lock().unwrap(), &abilities, &begin, Millis(0));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "a half file");
        receiver.take_outgoing();

        // A good block, to a decoder that panics.
        let mut packed = Vec::new();
        assert_eq!(
            Encoder::new(32).compress_block(&plain, &mut packed),
            BlockKind::Packed
        );
        let mut block = vec![BLOCK_FRAME_TYPE, BlockKind::Packed.byte()];
        block.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        block.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        block.extend_from_slice(&packed);
        receiver
            .unpacker
            .as_mut()
            .expect("compression agreed")
            .panics = true;
        let event = receiver.on_frame(&mut rules.lock().unwrap(), &abilities, &block, Millis(0));

        assert_eq!(event, ReceiverEvent::Failed(FailCode::BadCompressedBlock));
        assert!(!rules.is_poisoned(), "the rules lock is poisoned");
        assert!(!rules.lock().unwrap().is_busy());
        assert!(receiver.is_over() && receiver.unpacker.is_none());
        assert_eq!(receiver.written(), 0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "a half file");
        let told = receiver.take_outgoing();
        assert_eq!(
            Frame::decode(told.last().unwrap()),
            Ok(Frame::Control(Control::Fail {
                reason: FailCode::BadCompressedBlock
            }))
        );
    }
}
