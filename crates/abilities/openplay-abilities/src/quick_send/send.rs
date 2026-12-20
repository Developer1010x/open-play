//! The sending end of a transfer: files on disk in, frames out.
//!
//! [`SendPlan`] is made first, away from the channel: it lists the files,
//! skipping links and anything that is not a plain file, and computes each
//! file's SHA-256, because the offer must carry it. [`Sender`] then hands out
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

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use thiserror::Error;

use super::frame::{Control, FailCode, FileEntry, Frame, FRAME_VERSION, MAX_DATA_BYTES};
use super::name::sanitize_file_name;

/// Most file bytes sent and not yet confirmed. 32 full data frames: under the
/// receiver's unread limit of 1 MiB, with room left for control frames.
pub const WINDOW_BYTES: u64 = 512 * 1024;

/// Why a list of files could not be prepared. Never holds a name or a path.
#[derive(Debug, Error)]
pub enum PlanError {
    #[error("nothing to send")]
    Empty,
    /// A file or folder name the receiver would refuse. Refused here first,
    /// before anything is hashed or offered.
    #[error("a file or folder has a name that cannot be sent")]
    BadName,
    #[error("too many folders inside each other")]
    TooDeep,
    #[error("the files could not be read")]
    Io(#[from] io::Error),
}

/// Folders deeper than this are refused before anything is read. The
/// receiver's own limit decides; this only stops a runaway walk.
const MAX_WALK_DEPTH: usize = 32;

struct Planned {
    source: PathBuf,
    entry: FileEntry,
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
    pub fn from_paths(paths: &[PathBuf]) -> Result<Self, PlanError> {
        let mut plan = SendPlan {
            files: Vec::new(),
            total: 0,
            skipped: 0,
        };
        for path in paths {
            let name = name_of(path)?;
            plan.add(path, vec![name], 0)?;
        }
        if plan.files.is_empty() {
            return Err(PlanError::Empty);
        }
        Ok(plan)
    }

    fn add(&mut self, source: &Path, path: Vec<String>, depth: usize) -> Result<(), PlanError> {
        // The link itself is looked at, never what it points to.
        let meta = fs::symlink_metadata(source)?;
        if meta.is_file() {
            let (size, sha256) = hash_file(source)?;
            self.total = self.total.saturating_add(size);
            self.files.push(Planned {
                source: source.to_path_buf(),
                entry: FileEntry { path, size, sha256 },
            });
        } else if meta.is_dir() {
            if depth >= MAX_WALK_DEPTH {
                return Err(PlanError::TooDeep);
            }
            // Sorted, so the same folder always gives the same offer.
            let mut children: Vec<PathBuf> = fs::read_dir(source)?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<io::Result<_>>()?;
            children.sort();
            for child in children {
                let mut below = path.clone();
                below.push(name_of(&child)?);
                self.add(&child, below, depth + 1)?;
            }
        } else {
            self.skipped += 1;
        }
        Ok(())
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

/// The last name of `path`, if the receiver would take it as it is.
fn name_of(path: &Path) -> Result<String, PlanError> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(PlanError::BadName)?;
    // The receiver refuses a name it would have to change. Find out now.
    match sanitize_file_name(name) {
        Ok(clean) if clean == name => Ok(clean),
        _ => Err(PlanError::BadName),
    }
}

fn hash_file(path: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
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
        let mut queue = offer_frames(&plan);
        queue.reverse();
        Self {
            plan,
            queue,
            stage: Stage::Offering,
            next: 0,
            sent: 0,
            acked: 0,
            confirmed: 0,
        }
    }

    /// File bytes the receiver has confirmed, and the total.
    pub fn progress(&self) -> (u64, u64) {
        (self.acked, self.plan.total)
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
                let opened = File::open(&planned.source).ok().filter(|file| {
                    file.metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.len() == planned.entry.size)
                });
                let Some(file) = opened else {
                    return self.source_changed();
                };
                let left = planned.entry.size;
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
                let room = WINDOW_BYTES.saturating_sub(self.sent - self.acked);
                if room == 0 {
                    return Ok(None);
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
            Control::Accept if matches!(self.stage, Stage::AwaitingDecision) => {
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
fn offer_frames(plan: &SendPlan) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut part: Vec<FileEntry> = Vec::new();
    let mut seq = 0u32;
    let encode = |seq: u32, files: Vec<FileEntry>| {
        Frame::Control(Control::OfferPart {
            v: FRAME_VERSION,
            seq,
            files,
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
