//! The one incoming transfer and its state machine. Pure: no disk, no clock
//! of its own (every call that needs time is given `now`), no network.

use sha2::{Digest, Sha256};
use thiserror::Error;

use super::name::{sanitize_file_name, NameError, MAX_NAME_BYTES};
use crate::input::Millis;
use crate::{Abilities, Ability};

/// Names one transfer. Minted here, never taken from the sender, so an answer
/// or a chunk meant for one transfer cannot be applied to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferId(u64);

impl TransferId {
    pub fn value(self) -> u64 {
        self.0
    }
    #[cfg(test)]
    pub(crate) fn for_test(n: u64) -> Self {
        Self(n)
    }
}

/// What a transfer is doing. `Declined`, `Verified` and `Failed` are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    /// Waiting for a person. Nothing is accepted and nothing is written.
    Offered,
    /// A person said yes; waiting for the next file to start.
    Accepted,
    /// Bytes of one file are arriving.
    Receiving,
    Declined,
    /// Every file arrived whole and matched its checksum.
    Verified,
    Failed(FailReason),
}

/// Why a transfer ended badly. After any of these the caller deletes the
/// temporary file of the file in progress; files already installed stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    /// More bytes than the announced size were sent.
    Overrun,
    /// The file ended with fewer bytes than announced.
    Short,
    /// The SHA-256 did not match.
    BadChecksum,
    /// No byte arrived for `Limits::stall_ms`.
    Stalled,
    /// The sender withdrew, the session ended, or Stop was pressed.
    Cancelled,
}

/// Limits checked on the offer, before anyone is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub max_name_bytes: usize,
    /// Most names in one file's path: its folders plus the file name.
    pub max_depth: usize,
    /// Most bytes in one file's whole path, counting one byte between names.
    pub max_path_bytes: usize,
    /// A file in progress with no byte for this long fails. It never accepts
    /// anything; an offer waiting for a person has no limit.
    pub stall_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: 100,
            max_total_bytes: 2 * 1024 * 1024 * 1024,
            max_name_bytes: MAX_NAME_BYTES,
            max_depth: 8,
            max_path_bytes: 1024,
            stall_ms: 60_000,
        }
    }
}

/// One file as announced: where it goes, its exact size and SHA-256.
#[derive(Clone, PartialEq, Eq)]
pub struct FileOffer {
    /// The folders the file sits in, from the top one down. Empty for a file
    /// sent by itself. Each is one plain name and is checked like `name`; a
    /// path with separators is not a folder list and is refused.
    pub dir: Vec<String>,
    pub name: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

impl std::fmt::Debug for FileOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileOffer { .. }")
    }
}

/// What to put on screen for a pending offer.
#[derive(Clone, PartialEq, Eq)]
pub struct IncomingOffer {
    pub id: TransferId,
    /// `<name> (name chosen by the sender) wants to send you 2 files (1500 bytes)`.
    pub text: String,
    /// The paths that will be used and their sizes. Every name in a path is
    /// already sanitised; the names are joined with `/` for showing only.
    pub files: Vec<(String, u64)>,
    pub total_bytes: u64,
}

impl std::fmt::Debug for IncomingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IncomingOffer { .. }")
    }
}

/// Why an offer got no prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OfferError {
    /// Another transfer is open. It is never replaced.
    #[error("another transfer is in progress")]
    Busy,
    /// The device has no [`Ability::Files`] grant.
    #[error("this device may not send files")]
    NotGranted,
    #[error("the sender's name or id is not acceptable")]
    InvalidName,
    #[error("no files were offered")]
    NoFiles,
    #[error("too many files")]
    TooManyFiles,
    #[error("the files are too big")]
    TooBig,
    #[error("a file name is not acceptable: {0}")]
    FileName(NameError),
    /// A file sits in more folders than [`Limits::max_depth`] allows.
    #[error("a file is in too many folders")]
    TooDeep,
    /// A file's whole path is longer than [`Limits::max_path_bytes`].
    #[error("a file's path is too long")]
    PathTooLong,
}

/// What a person's answer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Accepted,
    /// Declined, or the grant was stopped meanwhile. Nothing was written.
    Declined,
    /// No such open offer.
    Stale,
}

/// Why a call during receiving did not go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ReceiveError {
    /// No such transfer, or it already ended.
    #[error("no such transfer")]
    Stale,
    /// Not in the state this call needs (for example data before Allow).
    #[error("not ready for that")]
    WrongState,
    /// The transfer ended with this reason; delete the temporary file.
    #[error("the transfer failed: {0:?}")]
    Failed(FailReason),
}

/// The file the caller may now create a temporary file for.
#[derive(Clone, PartialEq, Eq)]
pub struct StartedFile {
    pub index: usize,
    /// The folders to create, top one first. Already sanitised.
    pub dir: Vec<String>,
    pub name: String,
    pub size: u64,
}

// By hand: the name was chosen by the sender and must not reach a log.
impl std::fmt::Debug for StartedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartedFile")
            .field("index", &self.index)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// A file that arrived whole with the right checksum. The caller now calls
/// [`super::install`] with `name`. Only now may the temp file be renamed.
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedFile {
    pub index: usize,
    /// The folders the file goes in, top one first. Already sanitised.
    pub dir: Vec<String>,
    pub name: String,
    /// This was the last file: the transfer is `Verified` and the slot is free.
    pub transfer_done: bool,
}

impl std::fmt::Debug for VerifiedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedFile")
            .field("index", &self.index)
            .field("transfer_done", &self.transfer_done)
            .finish_non_exhaustive()
    }
}

struct Entry {
    dir: Vec<String>,
    name: String,
    size: u64,
    sha256: [u8; 32],
}

struct Active {
    id: TransferId,
    device_id: String,
    files: Vec<Entry>,
    state: TransferState,
    next: usize,
    received: u64,
    hasher: Sha256,
    last_progress: Millis,
}

/// The one incoming Quick Send transfer. Follows `LinkPrompt` (`link.rs`):
/// one at a time, a second offer gets [`OfferError::Busy`], and only a
/// person's answer accepts.
#[derive(Default)]
pub struct QuickSend {
    limits: Limits,
    active: Option<Active>,
    closed: Option<(TransferId, TransferState)>,
    next_id: u64,
}

impl std::fmt::Debug for QuickSend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("QuickSend { .. }")
    }
}

impl QuickSend {
    /// No transfer open, with these limits.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    /// True while a transfer is open (offered, accepted or receiving).
    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    /// The state of transfer `id`: its live state, or its final one if it was
    /// the most recent to end.
    pub fn state(&self, id: TransferId) -> Option<TransferState> {
        match (&self.active, self.closed) {
            (Some(a), _) if a.id == id => Some(a.state),
            (_, Some((c, s))) if c == id => Some(s),
            _ => None,
        }
    }

    /// A device announces files. Needs its `Files` grant, and still asks the
    /// person for this transfer: a grant never accepts anything by itself.
    /// Limits and every name are checked here, before anyone is asked.
    pub fn offer(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        display_name: &str,
        files: &[FileOffer],
        now: Millis,
    ) -> Result<IncomingOffer, OfferError> {
        if !abilities.is_granted(device_id, Ability::Files) {
            return Err(OfferError::NotGranted);
        }
        if self.active.is_some() {
            return Err(OfferError::Busy);
        }
        openplay_protocol::check_name("display_name", display_name)
            .and_then(|()| openplay_protocol::check_name("device_id", device_id))
            .map_err(|_| OfferError::InvalidName)?;
        if files.is_empty() {
            return Err(OfferError::NoFiles);
        }
        if files.len() > self.limits.max_files {
            return Err(OfferError::TooManyFiles);
        }
        let mut total = 0u64;
        let mut entries = Vec::with_capacity(files.len());
        for f in files {
            total = total.checked_add(f.size).ok_or(OfferError::TooBig)?;
            if total > self.limits.max_total_bytes {
                return Err(OfferError::TooBig);
            }
            let name = self.checked_name(&f.name)?;
            if f.dir.len() >= self.limits.max_depth {
                return Err(OfferError::TooDeep);
            }
            let dir = f
                .dir
                .iter()
                .map(|folder| self.checked_name(folder))
                .collect::<Result<Vec<_>, _>>()?;
            // One byte between names, as a path would have.
            let path_bytes = dir.iter().map(|d| d.len() + 1).sum::<usize>() + name.len();
            if path_bytes > self.limits.max_path_bytes {
                return Err(OfferError::PathTooLong);
            }
            entries.push(Entry {
                dir,
                name,
                size: f.size,
                sha256: f.sha256,
            });
        }
        self.next_id += 1;
        let id = TransferId(self.next_id);
        let count = entries.len();
        let text = format!(
            "{display_name} (name chosen by the sender) wants to send you {count} file{} ({total} bytes)",
            if count == 1 { "" } else { "s" }
        );
        let shown = entries
            .iter()
            .map(|e| {
                let mut path = e.dir.join("/");
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(&e.name);
                (path, e.size)
            })
            .collect();
        self.active = Some(Active {
            id,
            device_id: device_id.to_string(),
            files: entries,
            state: TransferState::Offered,
            next: 0,
            received: 0,
            hasher: Sha256::new(),
            last_progress: now,
        });
        Ok(IncomingOffer {
            id,
            text,
            files: shown,
            total_bytes: total,
        })
    }

    /// The person answered. Only an open `Offered` transfer can be accepted,
    /// and the grant is checked again, so a Stop pressed meanwhile wins.
    pub fn decide(
        &mut self,
        abilities: &Abilities,
        id: TransferId,
        allow: bool,
        now: Millis,
    ) -> Decision {
        let Some(a) = self
            .active
            .as_mut()
            .filter(|a| a.id == id && a.state == TransferState::Offered)
        else {
            return Decision::Stale;
        };
        if allow && abilities.is_granted(&a.device_id, Ability::Files) {
            a.state = TransferState::Accepted;
            a.last_progress = now;
            return Decision::Accepted;
        }
        self.close(TransferState::Declined);
        Decision::Declined
    }

    /// Start the next file. The caller then creates its temp file.
    pub fn begin_file(&mut self, id: TransferId, now: Millis) -> Result<StartedFile, ReceiveError> {
        let a = self.get(id)?;
        if a.state != TransferState::Accepted {
            return Err(ReceiveError::WrongState);
        }
        let e = &a.files[a.next];
        let started = StartedFile {
            index: a.next,
            dir: e.dir.clone(),
            name: e.name.clone(),
            size: e.size,
        };
        a.state = TransferState::Receiving;
        a.received = 0;
        a.hasher = Sha256::new();
        a.last_progress = now;
        Ok(started)
    }

    /// Bytes of the current file. More than the announced size fails the whole
    /// transfer at once, before the extra bytes are counted or hashed.
    pub fn chunk(&mut self, id: TransferId, data: &[u8], now: Millis) -> Result<(), ReceiveError> {
        let a = self.get(id)?;
        if a.state != TransferState::Receiving {
            return Err(ReceiveError::WrongState);
        }
        let size = a.files[a.next].size;
        let new_total = a.received.checked_add(data.len() as u64);
        if new_total.is_none_or(|t| t > size) {
            return Err(self.fail(FailReason::Overrun));
        }
        a.received += data.len() as u64;
        a.hasher.update(data);
        // An empty chunk is not progress: it must not hold the one slot open.
        if !data.is_empty() {
            a.last_progress = now;
        }
        Ok(())
    }

    /// How many bytes the file in progress still lacks. `None` if no file of
    /// transfer `id` is in progress.
    pub fn bytes_owed_for_current_file(&self, id: TransferId) -> Option<u64> {
        let a = self.active.as_ref().filter(|a| a.id == id)?;
        (a.state == TransferState::Receiving).then(|| a.files[a.next].size - a.received)
    }

    /// The sender says the current file is complete. Size and SHA-256 are
    /// checked here; only on success does the caller rename the temp file.
    pub fn end_file(&mut self, id: TransferId) -> Result<VerifiedFile, ReceiveError> {
        let a = self.get(id)?;
        if a.state != TransferState::Receiving {
            return Err(ReceiveError::WrongState);
        }
        let e = &a.files[a.next];
        if a.received != e.size {
            return Err(self.fail(FailReason::Short));
        }
        let digest: [u8; 32] = a.hasher.finalize_reset().into();
        if digest != e.sha256 {
            return Err(self.fail(FailReason::BadChecksum));
        }
        let index = a.next;
        let dir = e.dir.clone();
        let name = e.name.clone();
        a.next += 1;
        let transfer_done = a.next == a.files.len();
        if transfer_done {
            self.close(TransferState::Verified);
        } else {
            a.state = TransferState::Accepted;
        }
        Ok(VerifiedFile {
            index,
            dir,
            name,
            transfer_done,
        })
    }

    /// A file reached its real name at `now`. The time the disk took is not the
    /// sender's silence, so the stall clock starts again from here.
    pub fn file_saved(&mut self, now: Millis) {
        if let Some(a) = self.active.as_mut() {
            if a.state == TransferState::Accepted {
                a.last_progress = now;
            }
        }
    }

    /// Time passes. A file in progress with no byte for `stall_ms` fails. An
    /// offer waiting for a person is never touched, and a clock that jumps
    /// either way accepts nothing. Returns the failure, if any.
    pub fn tick(&mut self, now: Millis) -> Option<FailReason> {
        let a = self.active.as_ref()?;
        let waiting_on_sender =
            matches!(a.state, TransferState::Accepted | TransferState::Receiving);
        if waiting_on_sender && now.since(a.last_progress) >= self.limits.stall_ms {
            self.close(TransferState::Failed(FailReason::Stalled));
            return Some(FailReason::Stalled);
        }
        None
    }

    /// The sender withdrew transfer `id`. True if it was the open one.
    pub fn cancel(&mut self, id: TransferId) -> bool {
        self.end_matching(|a| a.id == id)
    }

    /// The session with `device_id` ended, or Stop was pressed for it: its
    /// transfer ends. Another device's transfer stays.
    pub fn end_session(&mut self, device_id: &str) -> bool {
        self.end_matching(|a| a.device_id == device_id)
    }

    fn end_matching(&mut self, f: impl Fn(&Active) -> bool) -> bool {
        let Some(a) = self.active.as_ref().filter(|a| f(a)) else {
            return false;
        };
        let state = if a.state == TransferState::Offered {
            TransferState::Declined
        } else {
            TransferState::Failed(FailReason::Cancelled)
        };
        self.close(state);
        true
    }

    /// One name from the sender, a file's or a folder's: sanitised, and
    /// within the length limit.
    fn checked_name(&self, raw: &str) -> Result<String, OfferError> {
        let name = sanitize_file_name(raw).map_err(OfferError::FileName)?;
        if name.len() > self.limits.max_name_bytes {
            return Err(OfferError::FileName(NameError::TooLong));
        }
        Ok(name)
    }

    fn get(&mut self, id: TransferId) -> Result<&mut Active, ReceiveError> {
        self.active
            .as_mut()
            .filter(|a| a.id == id)
            .ok_or(ReceiveError::Stale)
    }

    fn fail(&mut self, reason: FailReason) -> ReceiveError {
        self.close(TransferState::Failed(reason));
        ReceiveError::Failed(reason)
    }

    fn close(&mut self, state: TransferState) {
        if let Some(a) = self.active.take() {
            self.closed = Some((a.id, state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quick_send::{create_temp, install};
    use crate::Scope;
    use openplay_crypto::pairing::PairedStore;
    use std::fs;
    use std::io::Write;

    /// A clock the test owns.
    struct FakeClock(u64);
    impl FakeClock {
        fn now(&self) -> Millis {
            Millis(self.0)
        }
    }

    fn sha(data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }

    fn file(name: &str, data: &[u8]) -> FileOffer {
        FileOffer {
            dir: Vec::new(),
            name: name.into(),
            size: data.len() as u64,
            sha256: sha(data),
        }
    }

    /// The same, inside folders.
    fn file_in(dir: &[&str], name: &str, data: &[u8]) -> FileOffer {
        FileOffer {
            dir: dir.iter().map(|d| d.to_string()).collect(),
            ..file(name, data)
        }
    }

    /// Abilities where "dev" holds a Files grant.
    fn granted() -> Abilities {
        let mut ab = Abilities::new(PairedStore::new(std::path::PathBuf::from(
            "/nonexistent/paired.json",
        )));
        let id = ab
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        ab.decide(id, true);
        ab
    }

    fn offer_one(
        qs: &mut QuickSend,
        ab: &Abilities,
        clock: &FakeClock,
        data: &[u8],
    ) -> IncomingOffer {
        qs.offer(ab, "dev", "Laptop", &[file("a.txt", data)], clock.now())
            .unwrap()
    }

    #[test]
    fn happy_path_installs_only_after_verification() {
        let dir = tempfile::tempdir().unwrap();
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"hello world");
        assert_eq!(qs.state(o.id), Some(TransferState::Offered));
        assert_eq!(qs.decide(&ab, o.id, true, clock.now()), Decision::Accepted);
        let f = qs.begin_file(o.id, clock.now()).unwrap();
        assert_eq!((f.index, f.name.as_str(), f.size), (0, "a.txt", 11));
        let (temp, mut w) = create_temp(dir.path(), o.id, f.index).unwrap();
        for part in [&b"hello "[..], b"world"] {
            qs.chunk(o.id, part, clock.now()).unwrap();
            w.write_all(part).unwrap();
        }
        drop(w);
        assert!(!dir.path().join("a.txt").exists());
        let v = qs.end_file(o.id).unwrap();
        assert!(v.transfer_done);
        let dest = install(&temp, dir.path(), &v.name).unwrap();
        assert_eq!(fs::read(dest).unwrap(), b"hello world");
        assert_eq!(qs.state(o.id), Some(TransferState::Verified));
        assert!(!qs.is_busy());
    }

    #[test]
    fn bad_checksum_leaves_no_final_file() {
        let dir = tempfile::tempdir().unwrap();
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = qs
            .offer(
                &ab,
                "dev",
                "Laptop",
                &[file("a.txt", b"good data")],
                clock.now(),
            )
            .unwrap();
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        let (temp, mut w) = create_temp(dir.path(), o.id, 0).unwrap();
        qs.chunk(o.id, b"evil data", clock.now()).unwrap(); // same length
        w.write_all(b"evil data").unwrap();
        assert_eq!(
            qs.end_file(o.id),
            Err(ReceiveError::Failed(FailReason::BadChecksum))
        );
        // The caller deletes the temp on Failed; nothing was ever installed.
        fs::remove_file(&temp).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!qs.is_busy());
        assert_eq!(
            qs.state(o.id),
            Some(TransferState::Failed(FailReason::BadChecksum))
        );
    }

    #[test]
    fn more_bytes_than_announced_fails_at_once() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"12345");
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        qs.chunk(o.id, b"123", clock.now()).unwrap();
        assert_eq!(
            qs.chunk(o.id, b"456", clock.now()),
            Err(ReceiveError::Failed(FailReason::Overrun))
        );
        assert!(!qs.is_busy());
        // Nothing more is taken for it.
        assert_eq!(qs.chunk(o.id, b"x", clock.now()), Err(ReceiveError::Stale));
        // A huge length cannot overflow the count.
        let o2 = offer_one(&mut qs, &ab, &clock, b"1");
        qs.decide(&ab, o2.id, true, clock.now());
        qs.begin_file(o2.id, clock.now()).unwrap();
        assert!(qs.chunk(o2.id, &[0u8; 2], clock.now()).is_err());
    }

    #[test]
    fn short_file_fails() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"12345");
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        qs.chunk(o.id, b"123", clock.now()).unwrap();
        assert_eq!(
            qs.end_file(o.id),
            Err(ReceiveError::Failed(FailReason::Short))
        );
    }

    #[test]
    fn decline_leaves_nothing_and_frees_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"x");
        assert_eq!(qs.decide(&ab, o.id, false, clock.now()), Decision::Declined);
        assert_eq!(qs.state(o.id), Some(TransferState::Declined));
        assert_eq!(qs.chunk(o.id, b"x", clock.now()), Err(ReceiveError::Stale));
        assert_eq!(qs.begin_file(o.id, clock.now()), Err(ReceiveError::Stale));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!qs.is_busy());
        // A second answer to the same offer is stale, not an accept.
        assert_eq!(qs.decide(&ab, o.id, true, clock.now()), Decision::Stale);
    }

    #[test]
    fn data_before_allow_is_refused() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"x");
        assert_eq!(
            qs.begin_file(o.id, clock.now()),
            Err(ReceiveError::WrongState)
        );
        assert_eq!(
            qs.chunk(o.id, b"x", clock.now()),
            Err(ReceiveError::WrongState)
        );
        assert_eq!(qs.end_file(o.id), Err(ReceiveError::WrongState));
        assert_eq!(qs.state(o.id), Some(TransferState::Offered));
    }

    #[test]
    fn a_second_offer_gets_busy_and_never_replaces() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"x");
        assert_eq!(
            qs.offer(&ab, "dev", "Laptop", &[file("b", b"y")], clock.now())
                .unwrap_err(),
            OfferError::Busy
        );
        assert_eq!(qs.state(o.id), Some(TransferState::Offered));
        // Busy also while accepted and receiving.
        qs.decide(&ab, o.id, true, clock.now());
        assert!(qs
            .offer(&ab, "dev", "Laptop", &[file("b", b"y")], clock.now())
            .is_err());
        qs.begin_file(o.id, clock.now()).unwrap();
        assert_eq!(
            qs.offer(&ab, "dev", "Laptop", &[file("b", b"y")], clock.now())
                .unwrap_err(),
            OfferError::Busy
        );
    }

    #[test]
    fn no_auto_accept_after_a_clock_jump() {
        let (ab, mut clock) = (granted(), FakeClock(1_000));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"x");
        for t in [u64::MAX, 0, 10_000_000_000, 5] {
            clock.0 = t;
            assert_eq!(qs.tick(clock.now()), None);
            assert_eq!(qs.state(o.id), Some(TransferState::Offered));
            assert_eq!(
                qs.begin_file(o.id, clock.now()),
                Err(ReceiveError::WrongState)
            );
        }
        assert!(qs.is_busy());
        // Only a person's answer accepts.
        assert_eq!(qs.decide(&ab, o.id, true, clock.now()), Decision::Accepted);
    }

    #[test]
    fn a_stalled_file_fails_and_a_backwards_clock_does_not() {
        let (ab, mut clock) = (granted(), FakeClock(1_000));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"abc");
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        clock.0 = 0;
        assert_eq!(qs.tick(clock.now()), None);
        clock.0 = 1_000 + 60_000;
        assert_eq!(qs.tick(clock.now()), Some(FailReason::Stalled));
        assert!(!qs.is_busy());
    }

    #[test]
    fn a_slow_disk_between_files_is_not_a_stall() {
        let (ab, mut clock) = (granted(), FakeClock(1_000));
        let mut qs = QuickSend::new(Limits::default());
        let o = qs
            .offer(
                &ab,
                "dev",
                "Laptop",
                &[file("a", b"x"), file("b", b"y")],
                clock.now(),
            )
            .unwrap();
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        qs.chunk(o.id, b"x", clock.now()).unwrap();
        qs.end_file(o.id).unwrap();
        // The disk takes 50 s; the stall limit is 60 s.
        clock.0 += 50_000;
        qs.file_saved(clock.now());
        clock.0 += 50_000;
        assert_eq!(qs.tick(clock.now()), None);
        clock.0 += 10_000;
        assert_eq!(qs.tick(clock.now()), Some(FailReason::Stalled));
    }

    #[test]
    fn empty_chunks_and_a_silent_accepted_sender_cannot_hold_the_slot() {
        // Empty chunks are not progress.
        let (ab, mut clock) = (granted(), FakeClock(1_000));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"abc");
        qs.decide(&ab, o.id, true, clock.now());
        qs.begin_file(o.id, clock.now()).unwrap();
        for step in 1..=3u64 {
            clock.0 = 1_000 + step * 30_000;
            qs.chunk(o.id, b"", clock.now()).unwrap();
        }
        assert_eq!(qs.tick(clock.now()), Some(FailReason::Stalled));
        assert!(!qs.is_busy());

        // Allowed, but the sender never starts a file.
        let mut qs = QuickSend::new(Limits::default());
        let clock = FakeClock(5_000);
        let o = offer_one(&mut qs, &ab, &clock, b"abc");
        qs.decide(&ab, o.id, true, clock.now());
        assert_eq!(qs.tick(Millis(5_000 + 59_999)), None);
        assert_eq!(qs.tick(Millis(5_000 + 60_000)), Some(FailReason::Stalled));
        assert!(!qs.is_busy());
    }

    #[test]
    fn an_offer_waiting_for_a_person_never_times_out_and_names_stay_out_of_debug() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = offer_one(&mut qs, &ab, &clock, b"abc");
        assert_eq!(qs.tick(Millis(u64::MAX)), None);
        assert!(qs.is_busy());
        qs.decide(&ab, o.id, true, clock.now());
        let started = qs.begin_file(o.id, clock.now()).unwrap();
        assert!(!format!("{started:?}").contains("a.txt"));
        let v = VerifiedFile {
            index: 0,
            dir: vec!["secret-folder".into()],
            name: "secret-name.txt".into(),
            transfer_done: true,
        };
        assert!(!format!("{v:?}").contains("secret"));
        let s = StartedFile {
            index: 0,
            dir: vec!["secret-folder".into()],
            name: "secret-name.txt".into(),
            size: 1,
        };
        assert!(!format!("{s:?}").contains("secret"));
    }

    #[test]
    fn a_grant_is_needed_and_stop_wins_over_allow() {
        let clock = FakeClock(0);
        let mut qs = QuickSend::new(Limits::default());
        let none = Abilities::new(PairedStore::new(std::path::PathBuf::from(
            "/nonexistent/paired.json",
        )));
        assert_eq!(
            qs.offer(&none, "dev", "Laptop", &[file("a", b"x")], clock.now())
                .unwrap_err(),
            OfferError::NotGranted
        );
        let mut ab = granted();
        let o = offer_one(&mut qs, &ab, &clock, b"x");
        ab.stop("dev", Ability::Files);
        assert_eq!(qs.decide(&ab, o.id, true, clock.now()), Decision::Declined);
        assert!(!qs.is_busy());
    }

    #[test]
    fn limits_and_bad_names_are_enforced_before_anyone_is_asked() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits {
            max_files: 2,
            max_total_bytes: 10,
            ..Limits::default()
        });
        let offer =
            |qs: &mut QuickSend, f: &[FileOffer]| qs.offer(&ab, "dev", "Laptop", f, clock.now());
        assert_eq!(offer(&mut qs, &[]).unwrap_err(), OfferError::NoFiles);
        let three = [file("a", b"1"), file("b", b"1"), file("c", b"1")];
        assert_eq!(
            offer(&mut qs, &three).unwrap_err(),
            OfferError::TooManyFiles
        );
        assert_eq!(
            offer(&mut qs, &[file("a", &[0; 11])]).unwrap_err(),
            OfferError::TooBig
        );
        let huge = |n: &str| FileOffer {
            dir: Vec::new(),
            name: n.into(),
            size: u64::MAX,
            sha256: [0; 32],
        };
        assert_eq!(
            offer(&mut qs, &[huge("a"), huge("b")]).unwrap_err(),
            OfferError::TooBig
        );
        for bad in ["../../etc/passwd", "/etc/passwd", "C:\\x", "a\0b", "CON"] {
            assert!(matches!(
                offer(&mut qs, &[file(bad, b"x")]).unwrap_err(),
                OfferError::FileName(_)
            ));
        }
        assert!(matches!(
            offer(&mut qs, &[file(&"a".repeat(5000), b"x")]).unwrap_err(),
            OfferError::FileName(NameError::TooLong)
        ));
        let mut tight = QuickSend::new(Limits {
            max_name_bytes: 3,
            ..Limits::default()
        });
        assert!(tight
            .offer(&ab, "dev", "Laptop", &[file("abcd", b"x")], clock.now())
            .is_err());
        // Refused offers leave no open transfer.
        assert!(!qs.is_busy());
        assert!(offer(&mut qs, &[file("a", b"1"), file("b", b"1")]).is_ok());
    }

    #[test]
    fn a_bad_sender_name_is_refused() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        assert_eq!(
            qs.offer(&ab, "dev", "Evil\u{202e}", &[file("a", b"x")], clock.now())
                .unwrap_err(),
            OfferError::InvalidName
        );
    }

    #[test]
    fn two_files_install_in_order_and_cancel_ends_one() {
        let dir = tempfile::tempdir().unwrap();
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let files = [file("a.txt", b"one"), file("a.txt", b"two")];
        let o = qs.offer(&ab, "dev", "Laptop", &files, clock.now()).unwrap();
        assert_eq!(o.total_bytes, 6);
        qs.decide(&ab, o.id, true, clock.now());
        let mut dests = Vec::new();
        for (i, data) in [&b"one"[..], b"two"].into_iter().enumerate() {
            let f = qs.begin_file(o.id, clock.now()).unwrap();
            assert_eq!(f.index, i);
            let (temp, mut w) = create_temp(dir.path(), o.id, i).unwrap();
            qs.chunk(o.id, data, clock.now()).unwrap();
            w.write_all(data).unwrap();
            drop(w);
            let v = qs.end_file(o.id).unwrap();
            assert_eq!(v.transfer_done, i == 1);
            dests.push(install(&temp, dir.path(), &v.name).unwrap());
        }
        assert_eq!(dests[0].file_name().unwrap(), "a.txt");
        assert_eq!(dests[1].file_name().unwrap(), "a (1).txt");

        let o = offer_one(&mut qs, &ab, &clock, b"x");
        assert!(!qs.cancel(TransferId::for_test(999)));
        assert!(!qs.end_session("someone else"));
        assert!(qs.end_session("dev"));
        assert_eq!(qs.state(o.id), Some(TransferState::Declined));
    }

    #[test]
    fn debug_never_prints_names() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let o = qs
            .offer(
                &ab,
                "dev",
                "Laptop",
                &[file("secret-name.txt", b"x")],
                clock.now(),
            )
            .unwrap();
        let shown = format!("{o:?} {qs:?} {:?}", file("secret-name.txt", b"x"));
        assert!(!shown.contains("secret"));
    }

    // ── Folders ──

    #[test]
    fn a_file_in_folders_keeps_its_place_from_offer_to_install() {
        let (ab, clock) = (granted(), FakeClock(0));
        let mut qs = QuickSend::new(Limits::default());
        let files = [
            file("top.txt", b"1"),
            file_in(&["Photos", "2026"], "a.jpg", b"22"),
        ];
        let o = qs.offer(&ab, "dev", "Laptop", &files, clock.now()).unwrap();
        assert_eq!(
            o.files,
            vec![
                ("top.txt".to_string(), 1),
                ("Photos/2026/a.jpg".to_string(), 2)
            ]
        );
        qs.decide(&ab, o.id, true, clock.now());

        let first = qs.begin_file(o.id, clock.now()).unwrap();
        assert!(first.dir.is_empty());
        qs.chunk(o.id, b"1", clock.now()).unwrap();
        assert!(qs.end_file(o.id).unwrap().dir.is_empty());

        let second = qs.begin_file(o.id, clock.now()).unwrap();
        assert_eq!(second.dir, ["Photos", "2026"]);
        assert_eq!(second.name, "a.jpg");
        qs.chunk(o.id, b"22", clock.now()).unwrap();
        let done = qs.end_file(o.id).unwrap();
        assert_eq!(done.dir, ["Photos", "2026"]);
        assert!(done.transfer_done);
    }

    /// A folder name is checked exactly like a file name. One bad folder
    /// refuses the whole offer, before anyone is asked.
    #[test]
    fn a_hostile_folder_name_refuses_the_whole_offer() {
        let (ab, clock) = (granted(), FakeClock(0));
        let too_long = "a".repeat(MAX_NAME_BYTES + 1);
        for bad in [
            "..",
            ".",
            "",
            "a/b",
            "a\\b",
            "C:",
            "con",
            "nul.txt",
            "evil\u{202e}",
            "x\0y",
            too_long.as_str(),
        ] {
            let mut qs = QuickSend::new(Limits::default());
            let offer = [
                file("ok.txt", b"1"),
                file_in(&["Photos", bad], "a.jpg", b"2"),
            ];
            let refused = qs.offer(&ab, "dev", "Laptop", &offer, clock.now());
            assert!(
                matches!(refused, Err(OfferError::FileName(_))),
                "folder {bad:?} gave {refused:?}"
            );
            assert!(!qs.is_busy(), "a refused offer must not hold the slot");
        }
    }

    #[test]
    fn depth_and_whole_path_length_are_limited() {
        let (ab, clock) = (granted(), FakeClock(0));
        let limits = Limits::default();
        let folders: Vec<String> = (0..limits.max_depth).map(|n| format!("d{n}")).collect();
        let dirs = |count: usize| {
            folders[..count]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        };

        // Folders plus the file name may be max_depth names, and no more.
        let mut qs = QuickSend::new(limits);
        let deepest = [file_in(&dirs(limits.max_depth - 1), "f", b"1")];
        assert!(qs
            .offer(&ab, "dev", "Laptop", &deepest, clock.now())
            .is_ok());
        let mut qs = QuickSend::new(limits);
        let too_deep = [file_in(&dirs(limits.max_depth), "f", b"1")];
        assert_eq!(
            qs.offer(&ab, "dev", "Laptop", &too_deep, clock.now())
                .unwrap_err(),
            OfferError::TooDeep
        );

        // Each name is within its own limit and the depth is allowed, but the
        // whole path is too long: 6 x 200 bytes is over 1024.
        let long = "n".repeat(MAX_NAME_BYTES);
        let six = [long.as_str(); 6];
        assert!(six.len() < limits.max_depth);
        let mut qs = QuickSend::new(limits);
        let too_long = [file_in(&six, "f.txt", b"1")];
        assert_eq!(
            qs.offer(&ab, "dev", "Laptop", &too_long, clock.now())
                .unwrap_err(),
            OfferError::PathTooLong
        );
        // One name fewer fits: 5 x 200 + 5 separators + 5 = 1010.
        let mut qs = QuickSend::new(limits);
        let fits = [file_in(&six[..5], "f.txt", b"1")];
        assert!(qs.offer(&ab, "dev", "Laptop", &fits, clock.now()).is_ok());
    }
}
