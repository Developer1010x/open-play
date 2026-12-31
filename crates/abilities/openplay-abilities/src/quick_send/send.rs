//! The sending end of a transfer: files on disk in, frames out.
//!
//! [`SendPlan`] is made first, away from the channel: it lists the files,
//! skipping links and anything that is not a plain file, checks the list
//! against the receiver's [`Limits`] before reading a byte, and then computes
//! each file's SHA-256, because the offer must carry it. [`Sender`] then hands out
//! one frame at a time through [`Sender::next_frame`] and is told what comes
//! back through [`Sender::on_frame`].
//!
//! The sender never runs ahead of the receiver: it keeps at most
//! [`WINDOW_BYTES`] of file data sent but not yet confirmed by an `ack`. A
//! receiver that writes slowly therefore slows the sender down, and its
//! channel is not flooded.
//!
//! Like the receiving end it has no channel of its own. The caller sends the
//! frames, and if the channel is busy it keeps the frame and tries again.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};
use thiserror::Error;

use super::block::{BlockJob, PackedBlock, Work, BLOCK_BYTES, COMPRESSION_NAME};
use super::frame::{Control, FailCode, FileEntry, Frame, FRAME_VERSION, MAX_DATA_BYTES};
use super::name::{sanitize_file_name, NameError};
use super::transfer::Limits;

/// Most file bytes sent and not yet confirmed. 32 full data frames: under the
/// receiver's unread limit of 1 MiB, with room left for control frames.
pub const WINDOW_BYTES: u64 = 512 * 1024;

/// After this many blocks of one file that did not shrink, with none that
/// did, the rest of the file goes without trying.
const PROBE_BLOCKS: u32 = 4;

/// What is wrong with a name that cannot be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    /// The name is not text (not valid UTF-8), or the path has no last name.
    NotText,
    /// The receiver would have to change it: a space at the start, or a
    /// space or a dot at the end.
    Ends,
    /// A rule of [`sanitize_file_name`] refuses it.
    Rule(NameError),
}

/// A file or folder name that cannot be sent, and why. The name is for the
/// person who chose it, on this device only.
#[derive(Clone, PartialEq, Eq)]
pub struct BadName {
    /// The name as it is on disk, with what is not text replaced.
    pub name: String,
    pub problem: NameProblem,
}

// By hand: the name must never reach a log.
impl std::fmt::Debug for BadName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BadName")
            .field("problem", &self.problem)
            .finish_non_exhaustive()
    }
}

/// Why a list of files could not be prepared. Its text and its `Debug` never
/// hold a name or a path; [`BadName::name`] is the only name in it.
#[derive(Debug, Error)]
pub enum PlanError {
    #[error("nothing to send")]
    Empty,
    /// Nothing to send, and links or special files were left out: what was
    /// chosen holds nothing else.
    #[error("nothing to send: only links or special files, which are skipped")]
    OnlySkipped,
    /// A file or folder name the receiver would refuse. Refused here first,
    /// before anything is hashed or offered.
    #[error("a file or folder has a name that cannot be sent")]
    BadName(BadName),
    #[error("too many folders inside each other")]
    TooDeep,
    /// More files than [`Limits::max_files`].
    #[error("too many files")]
    TooMany,
    /// More bytes than [`Limits::max_total_bytes`].
    #[error("the files are too large")]
    TooBig,
    /// A path longer than [`Limits::max_path_bytes`].
    #[error("a file's path is too long")]
    PathTooLong,
    /// The person cancelled while the files were being read.
    #[error("cancelled")]
    Cancelled,
    #[error("the files could not be read")]
    Io(#[from] io::Error),
}

struct Planned {
    source: PathBuf,
    entry: FileEntry,
    /// The file that was hashed, so the one opened to send can be checked.
    id: FileId,
}

/// Which file on disk an open file is. On Unix the device and inode: a file
/// moved or linked into the path in its place has others. Elsewhere there is
/// no stable way to ask, and only the no-follow open and the size are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileId {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileId {
    fn of(meta: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                dev: meta.dev(),
                ino: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            Self {}
        }
    }
}

/// Opens a plain file for reading without following a link at the last
/// name, and checks what was opened, not what the path names: a plain file,
/// and the very file `expected` says. Never blocks on a FIFO
/// planted in the path.
fn open_plain(path: &Path, expected: FileId) -> io::Result<(File, Metadata)> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never its target.
        opts.custom_flags(0x0020_0000);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || FileId::of(&meta) != expected {
        return Err(io::Error::other("not the file that was chosen"));
    }
    Ok((file, meta))
}

/// The files of one transfer, each with its size and checksum.
pub struct SendPlan {
    files: Vec<Planned>,
    total: u64,
    skipped: usize,
}

// By hand: a plan is a list of the user's paths.
impl std::fmt::Debug for SendPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendPlan")
            .field("files", &self.files.len())
            .field("total", &self.total)
            .field("skipped", &self.skipped)
            .finish()
    }
}

impl SendPlan {
    /// Lists and hashes the files and folders at `paths`.
    ///
    /// A file goes by itself. A folder goes whole, under its own name. Links
    /// are never followed and never sent, so a link inside a chosen folder
    /// cannot pull in a file from outside it; neither are sockets, devices
    /// and the like. [`SendPlan::skipped`] says how many were left out. Empty
    /// folders are not sent.
    ///
    /// This reads every file once. Call it off the thread that draws.
    /// Checks against the receiver's default [`Limits`] and cannot be
    /// stopped; see [`SendPlan::from_paths_with`].
    pub fn from_paths(paths: &[PathBuf]) -> Result<Self, PlanError> {
        Self::from_paths_with(paths, &Limits::default(), &AtomicBool::new(false))
    }

    /// As [`SendPlan::from_paths`], refusing what a receiver with `limits`
    /// would refuse, from the listing alone, before any file is read. Setting
    /// `stop` ends the reading soon after with [`PlanError::Cancelled`].
    pub fn from_paths_with(
        paths: &[PathBuf],
        limits: &Limits,
        stop: &AtomicBool,
    ) -> Result<Self, PlanError> {
        let walk = Walk::list(paths, limits, stop)?;
        let mut plan = SendPlan {
            files: Vec::with_capacity(walk.found.len()),
            total: 0,
            skipped: walk.skipped,
        };
        for (source, path, id) in walk.found {
            // A file that grew since it was listed still counts, and is not
            // read past what the limit leaves.
            let budget = limits.max_total_bytes.saturating_sub(plan.total);
            let (size, sha256) = hash_file(&source, id, stop, budget)?;
            plan.total += size;
            plan.files.push(Planned {
                source,
                entry: FileEntry { path, size, sha256 },
                id,
            });
        }
        Ok(plan)
    }

    /// Whether `paths` could be sent, from the listing alone: no file is read.
    /// For asking nobody about files that will be refused here anyway. The
    /// files are listed again by [`SendPlan::from_paths_with`].
    pub fn check(paths: &[PathBuf], limits: &Limits, stop: &AtomicBool) -> Result<(), PlanError> {
        Walk::list(paths, limits, stop).map(|_| ())
    }

    /// How many files will be sent.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Their total size in bytes.
    pub fn total_bytes(&self) -> u64 {
        self.total
    }

    /// How many links and special files were left out.
    pub fn skipped(&self) -> usize {
        self.skipped
    }
}

/// The listing, before anything is read: the same checks, in the same
/// terms, as the receiver's `QuickSend::offer`.
struct Walk<'a> {
    limits: &'a Limits,
    stop: &'a AtomicBool,
    found: Vec<(PathBuf, Vec<String>, FileId)>,
    total: u64,
    skipped: usize,
}

impl<'a> Walk<'a> {
    fn list(
        paths: &[PathBuf],
        limits: &'a Limits,
        stop: &'a AtomicBool,
    ) -> Result<Self, PlanError> {
        let mut walk = Walk {
            limits,
            stop,
            found: Vec::new(),
            total: 0,
            skipped: 0,
        };
        for path in paths {
            let name = walk.name_of(path)?;
            walk.add(path, vec![name])?;
        }
        if walk.found.is_empty() {
            return Err(if walk.skipped > 0 {
                PlanError::OnlySkipped
            } else {
                PlanError::Empty
            });
        }
        Ok(walk)
    }

    fn add(&mut self, source: &Path, path: Vec<String>) -> Result<(), PlanError> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(PlanError::Cancelled);
        }
        // Folders plus the file name; a folder deeper than that can hold
        // nothing the receiver takes, so the walk stops there too.
        if path.len() > self.limits.max_depth {
            return Err(PlanError::TooDeep);
        }
        // The link itself is looked at, never what it points to.
        let meta = fs::symlink_metadata(source)?;
        if meta.is_file() {
            // One byte between names, as the receiver counts.
            let bytes = path.iter().map(String::len).sum::<usize>() + path.len() - 1;
            if bytes > self.limits.max_path_bytes {
                return Err(PlanError::PathTooLong);
            }
            if self.found.len() >= self.limits.max_files {
                return Err(PlanError::TooMany);
            }
            self.total = self.total.saturating_add(meta.len());
            if self.total > self.limits.max_total_bytes {
                return Err(PlanError::TooBig);
            }
            self.found
                .push((source.to_path_buf(), path, FileId::of(&meta)));
        } else if meta.is_dir() {
            // Sorted, so the same folder always gives the same offer.
            let mut children: Vec<PathBuf> = fs::read_dir(source)?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<io::Result<_>>()?;
            children.sort();
            for child in children {
                let mut below = path.clone();
                below.push(self.name_of(&child)?);
                self.add(&child, below)?;
            }
        } else {
            self.skipped += 1;
        }
        Ok(())
    }

    /// The last name of `path`, if the receiver would take it as it is.
    fn name_of(&self, path: &Path) -> Result<String, PlanError> {
        let bad = |name: &std::ffi::OsStr, problem| {
            PlanError::BadName(BadName {
                name: name.to_string_lossy().into_owned(),
                problem,
            })
        };
        let Some(on_disk) = path.file_name() else {
            return Err(bad(path.as_os_str(), NameProblem::NotText));
        };
        let Some(name) = on_disk.to_str() else {
            return Err(bad(on_disk, NameProblem::NotText));
        };
        // The receiver refuses a name it would have to change. Find out now.
        let problem = match sanitize_file_name(name) {
            Err(rule) => NameProblem::Rule(rule),
            Ok(clean) if clean != name => NameProblem::Ends,
            Ok(clean) if clean.len() > self.limits.max_name_bytes => {
                NameProblem::Rule(NameError::TooLong)
            }
            Ok(clean) => return Ok(clean),
        };
        Err(bad(on_disk, problem))
    }
}

/// Hashes the file that was listed as `id`, and nothing put in its place.
/// More than `budget` bytes is [`PlanError::TooBig`], found as soon as it is
/// read, so a file that keeps growing is not read to its end.
fn hash_file(
    path: &Path,
    id: FileId,
    stop: &AtomicBool,
    budget: u64,
) -> Result<(u64, [u8; 32]), PlanError> {
    let (mut file, _) = open_plain(path, id)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(PlanError::Cancelled);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > budget {
            return Err(PlanError::TooBig);
        }
        hasher.update(&buffer[..read]);
    }
    Ok((size, hasher.finalize().into()))
}

/// What a frame from the receiver changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderEvent {
    /// Nothing the caller needs to do. Call [`Sender::next_frame`] again.
    Nothing,
    /// The person at the other device accepted. File data follows.
    Accepted,
    /// The person at the other device declined.
    Declined,
    /// Every file is in place at the receiver. The transfer is over.
    Done,
    /// The receiver cancelled. The transfer is over.
    Cancelled,
    /// The receiver ended the transfer, with its reason.
    Failed(FailCode),
    /// The peer sent something that is not part of the protocol. Close the
    /// channel.
    CloseChannel,
}

/// Why no frame could be produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SendError {
    /// A file is not what it was when it was hashed. The receiver has been
    /// told to cancel; nothing more is sent.
    #[error("a file changed or could not be read while it was being sent")]
    SourceChanged,
}

enum Stage {
    /// Offer frames are going out.
    Offering,
    /// Waiting for a person at the receiver.
    AwaitingDecision,
    /// `file_begin` for the file at `next` goes out next.
    Begin,
    /// Data of the open file is going out.
    Data {
        file: File,
        left: u64,
    },
    /// `file_end` for the file at `next` goes out next.
    End,
    /// Everything is sent. Waiting for `done`.
    AwaitingDone,
    Over,
}

/// Where compressing stands.
enum Packer {
    /// Not agreed: every byte goes plain.
    Off,
    /// Agreed, and no block in hand.
    Free(Box<Work>),
    /// A block is read and waits for [`Sender::take_block`].
    Waiting(Box<Work>),
    /// The block is with the caller; nothing more is read until it is back.
    Out,
}

/// One outgoing transfer on one `files` channel.
pub struct Sender {
    plan: SendPlan,
    /// Frames ready to go, next one last.
    queue: Vec<Vec<u8>>,
    stage: Stage,
    /// Which file is being sent.
    next: usize,
    sent: u64,
    acked: u64,
    /// How many `file_ok` have arrived.
    confirmed: usize,
    /// The offer names a compressed format.
    offers_compression: bool,
    packer: Packer,
    /// Blocks of this file that were compressed, and whether one shrank.
    tried: u32,
    shrank: bool,
}

// By hand: the plan holds the user's paths.
impl std::fmt::Debug for Sender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sender { .. }")
    }
}

impl Sender {
    /// Starts a transfer. The offer goes out first.
    pub fn new(plan: SendPlan) -> Self {
        Self::with(plan, false)
    }

    /// As [`Sender::new`], and offers to send compressed. It does so only if
    /// the receiver agrees. The caller must then carry out every
    /// [`Sender::take_block`].
    pub fn compressing(plan: SendPlan) -> Self {
        Self::with(plan, true)
    }

    fn with(plan: SendPlan, offers_compression: bool) -> Self {
        let mut queue = offer_frames(&plan, offers_compression);
        queue.reverse();
        Self {
            plan,
            queue,
            stage: Stage::Offering,
            next: 0,
            sent: 0,
            acked: 0,
            confirmed: 0,
            offers_compression,
            packer: Packer::Off,
            tried: 0,
            shrank: false,
        }
    }

    /// File bytes the receiver has confirmed, and the total.
    pub fn progress(&self) -> (u64, u64) {
        (self.acked, self.plan.total)
    }

    /// True once the receiver has agreed to compressed blocks. A block that
    /// does not shrink still goes plain.
    pub fn compression_agreed(&self) -> bool {
        !matches!(self.packer, Packer::Off)
    }

    /// True once the transfer is over, for any reason.
    pub fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Over) && self.queue.is_empty()
    }

    /// The next frame to send, or `None` if there is nothing to send right
    /// now: waiting for the person, for an `ack`, for `done`, or over.
    ///
    /// The caller must send what it gets. If the channel is busy, keep the
    /// frame and send it later; do not ask for another one first.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, SendError> {
        if let Some(frame) = self.queue.pop() {
            if self.queue.is_empty() && matches!(self.stage, Stage::Offering) {
                self.stage = Stage::AwaitingDecision;
            }
            return Ok(Some(frame));
        }
        match &mut self.stage {
            Stage::Offering | Stage::AwaitingDecision | Stage::AwaitingDone | Stage::Over => {
                Ok(None)
            }
            Stage::Begin => {
                let planned = &self.plan.files[self.next];
                // The very file that was hashed, still its size: not a link
                // or another file moved into its place since.
                let opened = open_plain(&planned.source, planned.id)
                    .ok()
                    .filter(|(_, meta)| meta.len() == planned.entry.size);
                let Some((file, _)) = opened else {
                    return self.source_changed();
                };
                let left = planned.entry.size;
                (self.tried, self.shrank) = (0, false);
                self.stage = if left == 0 {
                    Stage::End
                } else {
                    Stage::Data { file, left }
                };
                Ok(Some(self.control(Control::FileBegin {
                    index: self.index(),
                })))
            }
            Stage::Data { file, left } => {
                // A block in hand goes first, whatever the window says.
                if matches!(self.packer, Packer::Waiting(_) | Packer::Out) {
                    return Ok(None);
                }
                let room = WINDOW_BYTES.saturating_sub(self.sent - self.acked);
                if room == 0 {
                    return Ok(None);
                }
                if self.tried < PROBE_BLOCKS || self.shrank {
                    match std::mem::replace(&mut self.packer, Packer::Out) {
                        Packer::Free(mut work) => {
                            // Only a whole block, once the window has room.
                            let want = (*left).min(BLOCK_BYTES as u64);
                            if room < want {
                                self.packer = Packer::Free(work);
                                return Ok(None);
                            }
                            work.plain.resize(want as usize, 0);
                            if file.read_exact(&mut work.plain).is_err() {
                                return self.source_changed();
                            }
                            *left -= want;
                            self.packer = Packer::Waiting(work);
                            return Ok(None);
                        }
                        other => self.packer = other,
                    }
                }
                let want = (*left).min(room).min(MAX_DATA_BYTES as u64) as usize;
                let mut buffer = vec![0u8; want];
                if file.read_exact(&mut buffer).is_err() {
                    return self.source_changed();
                }
                *left -= want as u64;
                if *left == 0 {
                    self.stage = Stage::End;
                }
                self.sent += want as u64;
                // A data frame of 1 to MAX_DATA_BYTES bytes always encodes.
                Ok(Frame::Data(&buffer).encode().ok())
            }
            Stage::End => {
                let frame = self.control(Control::FileEnd {
                    index: self.index(),
                });
                self.next += 1;
                self.stage = if self.next == self.plan.files.len() {
                    Stage::AwaitingDone
                } else {
                    Stage::Begin
                };
                Ok(Some(frame))
            }
        }
    }

    /// A block to compress, if one is waiting. Ask after sending what
    /// [`Sender::next_frame`] had. Compress it away from the task that
    /// carries the channel and give it back to [`Sender::block_ready`].
    pub fn take_block(&mut self) -> Option<BlockJob> {
        if !matches!(self.stage, Stage::Data { .. }) {
            return None;
        }
        match std::mem::replace(&mut self.packer, Packer::Out) {
            Packer::Waiting(work) => Some(BlockJob(work)),
            other => {
                self.packer = other;
                None
            }
        }
    }

    /// The block from [`Sender::take_block`] is compressed: its frames go
    /// next. Nothing happens if the transfer ended meanwhile.
    pub fn block_ready(&mut self, block: PackedBlock) {
        let Stage::Data { left, .. } = &self.stage else {
            return;
        };
        if !matches!(self.packer, Packer::Out) {
            return;
        }
        let finished = *left == 0;
        let (mut frames, shrank) = block.frames();
        frames.reverse();
        // Empty while a block was out: `next_frame` gave nothing.
        self.queue = frames;
        self.sent += block.work.plain.len() as u64;
        self.tried = self.tried.saturating_add(1);
        self.shrank |= shrank;
        self.packer = Packer::Free(block.work);
        if finished {
            self.stage = Stage::End;
        }
    }

    /// One message arrived from the receiver.
    pub fn on_frame(&mut self, message: &[u8]) -> SenderEvent {
        if matches!(self.stage, Stage::Over) {
            return SenderEvent::CloseChannel;
        }
        let Ok(Frame::Control(control)) = Frame::decode(message) else {
            // Unreadable, or file data: a receiver never sends file data.
            return self.stop(SenderEvent::CloseChannel);
        };
        match control {
            Control::Accept { z } if matches!(self.stage, Stage::AwaitingDecision) => {
                match z.as_deref() {
                    None => {}
                    Some(COMPRESSION_NAME) if self.offers_compression => {
                        self.packer = Packer::Free(Work::new());
                    }
                    // A format that was not offered.
                    Some(_) => return self.stop(SenderEvent::CloseChannel),
                }
                self.stage = Stage::Begin;
                SenderEvent::Accepted
            }
            Control::Decline if matches!(self.stage, Stage::AwaitingDecision) => {
                self.stop(SenderEvent::Declined)
            }
            // The count only goes up, and never past what was sent.
            Control::Ack { bytes } if bytes >= self.acked && bytes <= self.sent => {
                self.acked = bytes;
                SenderEvent::Nothing
            }
            // Files are confirmed in order, and only once they were sent.
            Control::FileOk { index }
                if usize::try_from(index) == Ok(self.confirmed) && self.confirmed < self.next =>
            {
                self.confirmed += 1;
                SenderEvent::Nothing
            }
            Control::Done
                if matches!(self.stage, Stage::AwaitingDone)
                    && self.confirmed == self.plan.files.len()
                    && self.acked == self.sent =>
            {
                self.stop(SenderEvent::Done)
            }
            Control::Cancel => self.stop(SenderEvent::Cancelled),
            Control::Fail { reason } => self.stop(SenderEvent::Failed(reason)),
            // In the wrong order, or something only a sender sends.
            _ => self.stop(SenderEvent::CloseChannel),
        }
    }

    /// The person here pressed Cancel. The next frame is `cancel`, and then
    /// nothing.
    pub fn cancel(&mut self) {
        if matches!(self.stage, Stage::Over) {
            return;
        }
        self.stage = Stage::Over;
        self.queue = vec![self.control(Control::Cancel)];
    }

    fn stop(&mut self, event: SenderEvent) -> SenderEvent {
        self.stage = Stage::Over;
        self.queue.clear();
        event
    }

    fn source_changed(&mut self) -> Result<Option<Vec<u8>>, SendError> {
        self.cancel();
        Err(SendError::SourceChanged)
    }

    fn index(&self) -> u32 {
        // An offer is far smaller than u32::MAX files.
        u32::try_from(self.next).unwrap_or(u32::MAX)
    }

    fn control(&self, control: Control) -> Vec<u8> {
        // These control frames are a few bytes and always fit.
        Frame::Control(control).encode().unwrap_or_default()
    }
}

/// The offer as frames: as many `offer_part`s as it takes, each as full as
/// one frame allows, then `offer_end`.
fn offer_frames(plan: &SendPlan, compression: bool) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut part: Vec<FileEntry> = Vec::new();
    let mut seq = 0u32;
    let encode = |seq: u32, files: Vec<FileEntry>| {
        let z = (compression && seq == 0)
            .then(|| COMPRESSION_NAME.to_string())
            .into_iter()
            .collect();
        Frame::Control(Control::OfferPart {
            v: FRAME_VERSION,
            seq,
            files,
            z,
        })
        .encode()
    };
    for planned in &plan.files {
        part.push(planned.entry.clone());
        if encode(seq, part.clone()).is_err() {
            // One entry too many for a frame: send the part without it.
            let last = part.pop();
            if let Ok(frame) = encode(seq, std::mem::take(&mut part)) {
                frames.push(frame);
                seq += 1;
            }
            part.extend(last);
        }
    }
    if let Ok(frame) = encode(seq, part) {
        frames.push(frame);
    }
    let end = Control::OfferEnd {
        count: u32::try_from(plan.files.len()).unwrap_or(u32::MAX),
        total: plan.total,
    };
    frames.extend(Frame::Control(end).encode());
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_file() -> (tempfile::TempDir, PathBuf, FileId) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        fs::write(&path, vec![7u8; 100 * 1024]).unwrap();
        let id = FileId::of(&fs::symlink_metadata(&path).unwrap());
        (dir, path, id)
    }

    #[test]
    fn hashing_stops_when_told_to() {
        let (_dir, path, id) = one_file();
        let stop = AtomicBool::new(true);
        assert!(matches!(
            hash_file(&path, id, &stop, u64::MAX),
            Err(PlanError::Cancelled)
        ));
        stop.store(false, Ordering::SeqCst);
        assert_eq!(hash_file(&path, id, &stop, u64::MAX).unwrap().0, 100 * 1024);
    }

    /// A file that grows while it is read stops at the byte budget, not at
    /// its end.
    #[test]
    fn hashing_stops_at_the_byte_budget() {
        let (_dir, path, id) = one_file();
        let go = AtomicBool::new(false);
        let over = hash_file(&path, id, &go, 100 * 1024 - 1);
        assert!(matches!(over, Err(PlanError::TooBig)), "{over:?}");
        assert_eq!(hash_file(&path, id, &go, 100 * 1024).unwrap().0, 100 * 1024);
    }

    #[test]
    fn listing_stops_when_told_to() {
        let (_dir, path, _) = one_file();
        let limits = Limits::default();
        let stop = AtomicBool::new(true);
        let mut walk = Walk {
            limits: &limits,
            stop: &stop,
            found: Vec::new(),
            total: 0,
            skipped: 0,
        };
        assert!(matches!(
            walk.add(&path, vec!["a.bin".into()]),
            Err(PlanError::Cancelled)
        ));
        assert!(walk.found.is_empty());
    }
}
