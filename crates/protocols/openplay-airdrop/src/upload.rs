//! Unpacking an upload: gzip, then cpio, then files, as the bytes arrive.
//! Nothing is held whole in memory, and nothing reaches its final name
//! before the whole archive was read and found good.
//!
//! The sender is not trusted. Only the files the accepted offer announced
//! may arrive; only plain files and folders; every name goes through Quick
//! Send's `sanitize_file_name`; the total size, the number of entries and
//! how far the archive may expand are bounded. Files are written to hidden
//! `.part` names and moved into place with Quick Send's `install`, which
//! never overwrites. Nothing is opened, run or previewed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use flate2::read::GzDecoder;
use openplay_abilities::quick_send::{create_folder_root, ensure_subdir, install, DestError};
use tokio::sync::mpsc;

use crate::cpio::{self, CpioError, Kind};
use crate::limits::{Limits, RATIO_SLACK};
use crate::message::{plain_name, OfferedFile};

/// Why an upload was refused or ended. Never holds a name or a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UploadError {
    #[error("the upload is not a gzip cpio archive, or ends in the middle")]
    BadArchive,
    #[error("the upload is larger than allowed")]
    TooBig,
    #[error("the upload expands far more than a real file would")]
    Bomb,
    #[error("the upload has more files or folders than allowed")]
    TooManyFiles,
    #[error("a path in the upload is absolute, leaves its folder or is not a plain name")]
    BadPath,
    #[error("the upload has a file the accepted offer did not announce")]
    NotAnnounced,
    #[error("the upload has a link, a device or another thing that is not a file or folder")]
    NotRegular,
    #[error("the upload has the same file twice")]
    Duplicate,
    #[error("the upload has no file")]
    Empty,
    #[error("the sender sent nothing for too long")]
    Stalled,
    #[error("the upload took too long")]
    TooLong,
    #[error("the connection failed during the upload")]
    Connection,
    #[error("the file could not be written ({0:?})")]
    Disk(io::ErrorKind),
}

/// A file that was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFile {
    pub path: PathBuf,
    pub bytes: u64,
}

impl From<io::Error> for UploadError {
    /// An error from the reading side: ours if we put one in, else the
    /// archive's.
    fn from(e: io::Error) -> Self {
        e.get_ref()
            .and_then(|inner| inner.downcast_ref::<UploadError>())
            .copied()
            .unwrap_or(UploadError::BadArchive)
    }
}

impl From<CpioError> for UploadError {
    fn from(e: CpioError) -> Self {
        match e {
            CpioError::Io(e) => e.into(),
            _ => UploadError::BadArchive,
        }
    }
}

impl From<DestError> for UploadError {
    fn from(e: DestError) -> Self {
        match e {
            DestError::Name(_) => UploadError::BadPath,
            DestError::Io(e) => UploadError::Disk(e.kind()),
            _ => UploadError::Disk(io::ErrorKind::Other),
        }
    }
}

fn disk(e: io::Error) -> UploadError {
    UploadError::Disk(e.kind())
}

/// Counts the packed bytes read.
struct Counted<R> {
    inner: R,
    bytes: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

/// The unpacked stream, stopped when it is too large or expands too much.
struct Guarded<R: Read> {
    gz: GzDecoder<Counted<R>>,
    out: u64,
    max: u64,
    ratio: u64,
}

impl<R: Read> Read for Guarded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.gz.read(buf)?;
        self.out += n as u64;
        if self.out > self.max {
            return Err(io::Error::other(UploadError::TooBig));
        }
        let packed = self.gz.get_ref().bytes;
        if self.out
            > packed
                .saturating_mul(self.ratio)
                .saturating_add(RATIO_SLACK)
        {
            return Err(io::Error::other(UploadError::Bomb));
        }
        Ok(n)
    }
}

/// Removes what a failed upload made: its half files, then the folders it
/// created (only if empty: `remove_dir` removes nothing else).
#[derive(Default)]
struct Staging {
    temps: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    keep: bool,
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        for temp in &self.temps {
            let _ = fs::remove_file(temp);
        }
        for folder in self.folders.iter().rev() {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// A value chosen once per run of the program, so that a half file a
/// killed run left behind is never taken for one of this run's.
fn run_mark() -> u32 {
    static MARK: OnceLock<u32> = OnceLock::new();
    *MARK.get_or_init(rand::random)
}

/// Every half file of this crate starts with this. Quick Send's own start
/// with `.openplay-` and have exactly three parts between that and `.part`
/// (`<mark>-<id>-<index>`); ours have four, the first being this word, which
/// is not 8 hexadecimal digits. So Quick Send's sweep never matches one of
/// ours, and ours (which demands the word) never matches one of Quick
/// Send's: tests on both sides hold that. `sanitize_file_name` refuses any
/// name that starts with `.openplay-`, so a sender cannot use either.
const PART_PREFIX: &str = ".openplay-airdrop-";

/// A half file in `parent`: hidden, ending in `.part`, never over anything
/// (`create_new` does not follow a link), owner-only on Unix.
fn create_temp(parent: &Path, transfer: u64, index: usize) -> Result<(PathBuf, File), UploadError> {
    let parent = parent.canonicalize().map_err(disk)?;
    let path = parent.join(format!(
        "{PART_PREFIX}{:08x}-{transfer}-{index}.part",
        run_mark()
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path).map_err(disk)?;
    Ok((path, file))
}

/// Most folder entries [`remove_stale_parts`] looks at.
const MAX_SWEEP_ENTRIES: usize = 20_000;

/// How much older than the longest upload a half file must be before
/// [`remove_stale_parts`] may remove it.
pub const STALE_MARGIN: Duration = Duration::from_secs(10 * 60);

/// Removes the half files that earlier runs, killed in the middle of an
/// upload, left in `dest` and the folders below it; returns how many went.
///
/// Only a file this crate made goes: a plain file (never a link or a
/// folder), named exactly as `create_temp` names one, with the mark of
/// another run, owner-only on Unix, and untouched for `older_than`. Give it
/// more than the longest an upload may take ([`Limits::upload_time`] plus
/// [`STALE_MARGIN`]): the first file of an upload waits, untouched, until
/// the last one has arrived, and another program on this computer may be
/// receiving into the same folder. Links are never followed, the walk goes
/// `max_depth` folders down and no further, and it stops after a bounded
/// number of entries. An error leaves a file where it is.
pub fn remove_stale_parts(dest: &Path, older_than: Duration, max_depth: usize) -> usize {
    fn is_stale_name(name: &std::ffi::OsStr) -> bool {
        let Some(rest) = name
            .to_str()
            .and_then(|n| n.strip_prefix(PART_PREFIX))
            .and_then(|n| n.strip_suffix(".part"))
        else {
            return false;
        };
        let mut parts = rest.split('-');
        let (Some(mark), Some(transfer), Some(index), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        mark.len() == 8
            && mark.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && digits(transfer)
            && digits(index)
            && mark != format!("{:08x}", run_mark())
    }
    fn owner_only(meta: &fs::Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o777 == 0o600
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            true
        }
    }
    fn sweep(dir: &Path, older_than: Duration, depth: usize, seen: &mut usize) -> usize {
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            *seen += 1;
            if *seen > MAX_SWEEP_ENTRIES {
                break;
            }
            let path = entry.path();
            // The entry itself, never what a link points to.
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                if depth > 0 {
                    removed += sweep(&path, older_than, depth - 1, seen);
                }
            } else if meta.is_file()
                && is_stale_name(&entry.file_name())
                && owner_only(&meta)
                && meta
                    .modified()
                    .ok()
                    .and_then(|at| at.elapsed().ok())
                    .is_some_and(|age| age >= older_than)
                && fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }
    let mut seen = 0;
    sweep(dest, older_than, max_depth, &mut seen)
}

/// The names of an archive path, each one checked, or `None` for the
/// archive's own top (`.`).
fn split(path: &str, max_depth: usize) -> Result<Option<Vec<String>>, UploadError> {
    if path == "." || path == "./" {
        return Ok(None);
    }
    let path = path.strip_prefix("./").unwrap_or(path);
    let mut parts = Vec::new();
    // An absolute path starts with an empty name and is refused with the
    // rest: empty, `.`, `..`, a name that starts with a dot, and whatever
    // `sanitize_file_name` refuses.
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(UploadError::BadPath);
        }
        parts.push(plain_name(part).ok_or(UploadError::BadPath)?);
        if parts.len() > max_depth {
            return Err(UploadError::BadPath);
        }
    }
    Ok(Some(parts))
}

/// Reads the gzip cpio archive from `packed` and saves its files in `dest`.
///
/// `announced` is what the accepted offer named. A file entry must be one of
/// its files, by its exact name and once; a folder of the offer becomes a
/// NEW folder in `dest` (never an existing one) with what the archive has
/// below it. On any error everything this call made is removed again.
///
/// It blocks: run it off the async threads.
pub fn unpack<R: Read>(
    packed: R,
    announced: &[OfferedFile],
    dest: &Path,
    limits: &Limits,
) -> Result<Vec<SavedFile>, UploadError> {
    static TRANSFER: AtomicU64 = AtomicU64::new(1);
    let transfer = TRANSFER.fetch_add(1, Ordering::Relaxed);

    let mut reader = cpio::Reader::new(Guarded {
        gz: GzDecoder::new(Counted {
            inner: packed,
            bytes: 0,
        }),
        out: 0,
        max: limits.max_upload_bytes,
        ratio: limits.max_ratio,
    });
    let mut staging = Staging::default();
    // The new folder made for each announced folder, once it is needed.
    let mut roots: Vec<Option<PathBuf>> = vec![None; announced.len()];
    let mut arrived = vec![false; announced.len()];
    let mut pending: Vec<Pending> = Vec::new();
    let mut folders = 0usize;
    let mut buf = vec![0u8; 64 * 1024];

    while let Some(entry) = reader.next_entry()? {
        let Some(parts) = split(&entry.path, limits.max_depth)? else {
            if entry.kind != Kind::Folder {
                return Err(UploadError::NotRegular);
            }
            continue;
        };
        if entry.kind == Kind::Other {
            return Err(UploadError::NotRegular);
        }
        let index = announced
            .iter()
            .position(|a| a.name == parts[0])
            .ok_or(UploadError::NotAnnounced)?;
        let is_file = entry.kind == Kind::File;

        let parent = if announced[index].is_folder {
            // A folder entry names a folder; a file entry is inside one.
            if is_file && parts.len() < 2 {
                return Err(UploadError::NotAnnounced);
            }
            let below = if is_file {
                &parts[1..parts.len() - 1]
            } else {
                &parts[1..]
            };
            folders += usize::from(!is_file);
            if folders > limits.max_files {
                return Err(UploadError::TooManyFiles);
            }
            let mut dir = match &roots[index] {
                Some(root) => root.clone(),
                None => {
                    let root = create_folder_root(dest, &announced[index].name)?;
                    staging.folders.push(root.clone());
                    roots[index] = Some(root.clone());
                    root
                }
            };
            for name in below {
                dir = ensure_subdir(&dir, name)?;
                staging.folders.push(dir.clone());
            }
            dir
        } else {
            if !is_file || parts.len() != 1 {
                return Err(UploadError::NotAnnounced);
            }
            if arrived[index] {
                return Err(UploadError::Duplicate);
            }
            arrived[index] = true;
            dest.to_path_buf()
        };
        if !is_file {
            continue;
        }

        if pending.len() >= limits.max_files {
            return Err(UploadError::TooManyFiles);
        }
        let (temp, mut file) = create_temp(&parent, transfer, pending.len())?;
        staging.temps.push(temp.clone());
        loop {
            let n = reader.read_data(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(disk)?;
        }
        file.flush().map_err(disk)?;
        let name = parts[parts.len() - 1].clone();
        pending.push((temp, parent, name, entry.size));
    }
    // What follows the end mark is padding. It is read to its end so that a
    // cut or oversized stream is still an error, and counted like the rest.
    io::copy(reader.get_mut(), &mut io::sink())?;

    if pending.is_empty() {
        return Err(UploadError::Empty);
    }
    let saved = install_all(pending, install)?;
    staging.keep = true;
    Ok(saved)
}

/// A half file, the folder it goes in, its name there, its size.
type Pending = (PathBuf, PathBuf, String, u64);

/// Moves every half file to its final name with `put` (Quick Send's
/// `install`; a test passes one that fails). All of them or none: if one
/// cannot be moved, the files already in place are removed again (each is a
/// name `install` made a moment ago, under which nothing existed before),
/// and so are the half files still waiting.
fn install_all(
    pending: Vec<Pending>,
    put: impl Fn(&Path, &Path, &str) -> Result<PathBuf, DestError>,
) -> Result<Vec<SavedFile>, UploadError> {
    let mut saved: Vec<SavedFile> = Vec::with_capacity(pending.len());
    let mut failed = None;
    for (temp, parent, name, bytes) in pending {
        if failed.is_some() {
            let _ = fs::remove_file(&temp);
            continue;
        }
        match put(&temp, &parent, &name) {
            Ok(path) => saved.push(SavedFile { path, bytes }),
            Err(e) => {
                let _ = fs::remove_file(&temp);
                failed = Some(e);
            }
        }
    }
    match failed {
        None => Ok(saved),
        Some(e) => {
            for file in &saved {
                let _ = fs::remove_file(&file.path);
            }
            Err(e.into())
        }
    }
}

/// The blocking end of the upload: reads the pieces the connection task
/// sends. An `Err` piece ends the unpacking with that error; a closed
/// channel is the end of the body.
pub struct ChannelReader {
    rx: mpsc::Receiver<Result<Vec<u8>, UploadError>>,
    piece: Vec<u8>,
    at: usize,
}

impl ChannelReader {
    pub fn new(rx: mpsc::Receiver<Result<Vec<u8>, UploadError>>) -> Self {
        Self {
            rx,
            piece: Vec::new(),
            at: 0,
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.piece.len() {
            match self.rx.blocking_recv() {
                Some(Ok(piece)) => {
                    self.piece = piece;
                    self.at = 0;
                }
                Some(Err(e)) => return Err(io::Error::other(e)),
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.piece.len() - self.at);
        buf[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Packs a cpio archive with gzip. For tests and a test client; nothing in
/// the receiver calls it.
pub fn gzip(archive: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to a Vec cannot fail.
    let _ = enc.write_all(archive);
    enc.finish().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpio::write::{end, newc, odc, DEVICE, FILE, FOLDER, SYMLINK};

    fn offer(items: &[(&str, bool)]) -> Vec<OfferedFile> {
        items
            .iter()
            .map(|(name, is_folder)| OfferedFile {
                name: (*name).into(),
                is_folder: *is_folder,
            })
            .collect()
    }

    /// Entries in the new format, with the end mark.
    fn archive(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut a = Vec::new();
        for (path, mode, data) in entries {
            newc(&mut a, path, *mode, data);
        }
        end(&mut a, true);
        a
    }

    fn run(
        dir: &Path,
        announced: &[(&str, bool)],
        entries: &[(&str, u32, &[u8])],
    ) -> Result<Vec<SavedFile>, UploadError> {
        unpack(
            &gzip(&archive(entries))[..],
            &offer(announced),
            dir,
            &Limits::default(),
        )
    }

    /// Every path below `dir`, sorted, folders with a closing `/`.
    fn tree(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let name = format!("{prefix}{}", e.file_name().to_string_lossy());
                if e.file_type().unwrap().is_dir() {
                    out.push(format!("{name}/"));
                    walk(&e.path(), &format!("{name}/"), out);
                } else {
                    out.push(name);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, "", &mut out);
        out.sort();
        out
    }

    #[test]
    fn announced_files_are_saved_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let saved = run(
            dir.path(),
            &[("a.txt", false), ("b.bin", false)],
            &[
                (".", FOLDER, b""),
                ("./a.txt", FILE, b"hello"),
                ("./b.bin", FILE, &big),
            ],
        )
        .unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!((saved[0].bytes, saved[1].bytes), (5, 300_000));
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(dir.path().join("b.bin")).unwrap(), big);
        assert_eq!(tree(dir.path()), ["a.txt", "b.bin"]);
    }

    #[test]
    fn the_old_format_is_read_too() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Vec::new();
        odc(&mut a, ".", FOLDER, b"");
        odc(&mut a, "./a.txt", FILE, b"hello");
        end(&mut a, false);
        a.extend_from_slice(&[0u8; 512]);
        let saved = unpack(
            &gzip(&a)[..],
            &offer(&[("a.txt", false)]),
            dir.path(),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(fs::read(&saved[0].path).unwrap(), b"hello");
    }

    #[test]
    fn nothing_is_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"mine").unwrap();
        fs::create_dir(dir.path().join("Trip")).unwrap();
        fs::write(dir.path().join("Trip").join("1.jpg"), b"mine").unwrap();
        let saved = run(
            dir.path(),
            &[("a.txt", false), ("Trip", true)],
            &[
                ("./a.txt", FILE, b"theirs"),
                ("./Trip", FOLDER, b""),
                ("./Trip/1.jpg", FILE, b"theirs"),
                ("./Trip/day 2", FOLDER, b""),
                ("./Trip/day 2/2.jpg", FILE, b"more"),
            ],
        )
        .unwrap();
        assert_eq!(saved.len(), 3);
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"mine");
        assert_eq!(fs::read(dir.path().join("Trip/1.jpg")).unwrap(), b"mine");
        assert_eq!(
            tree(dir.path()),
            [
                "Trip (1)/",
                "Trip (1)/1.jpg",
                "Trip (1)/day 2/",
                "Trip (1)/day 2/2.jpg",
                "Trip/",
                "Trip/1.jpg",
                "a (1).txt",
                "a.txt",
            ]
        );
        assert_eq!(fs::read(dir.path().join("a (1).txt")).unwrap(), b"theirs");
    }

    /// Each hostile archive is refused and leaves the folder as it was,
    /// even when good files came before the bad entry.
    #[test]
    fn hostile_archives_are_refused_and_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let out = outside.path().join("x").to_string_lossy().into_owned();
        let announced = [("a.txt", false), ("Trip", true)];
        let good = ("./a.txt", FILE, &b"ok"[..]);
        let cases: Vec<(&str, u32, &[u8], UploadError)> = vec![
            // Not in the offer.
            ("./b.txt", FILE, b"x", UploadError::NotAnnounced),
            ("./a.txt/x", FILE, b"x", UploadError::NotAnnounced),
            ("./a.txt", FOLDER, b"", UploadError::NotAnnounced),
            ("./Trip", FILE, b"x", UploadError::NotAnnounced),
            ("./A.TXT", FILE, b"x", UploadError::NotAnnounced),
            // The same file twice.
            ("./a.txt", FILE, b"x", UploadError::Duplicate),
            // Out of the folder.
            ("../a.txt", FILE, b"x", UploadError::BadPath),
            ("./Trip/../../x", FILE, b"x", UploadError::BadPath),
            ("./Trip/./x", FILE, b"x", UploadError::BadPath),
            ("./Trip//x", FILE, b"x", UploadError::BadPath),
            ("/etc/passwd", FILE, b"x", UploadError::BadPath),
            (&out, FILE, b"x", UploadError::BadPath),
            ("./Trip/..", FOLDER, b"", UploadError::BadPath),
            ("./Trip\\..\\x", FILE, b"x", UploadError::BadPath),
            ("C:\\x", FILE, b"x", UploadError::BadPath),
            ("./Trip/con", FILE, b"x", UploadError::BadPath),
            ("./Trip/a\u{202e}b", FILE, b"x", UploadError::BadPath),
            (
                "./Trip/.openplay-0-0-0.part",
                FILE,
                b"x",
                UploadError::BadPath,
            ),
            (
                "./Trip/a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p",
                FILE,
                b"x",
                UploadError::BadPath,
            ),
            // Not a file or a folder.
            ("./a.txt", SYMLINK, b"/etc/passwd", UploadError::NotRegular),
            ("./Trip/link", SYMLINK, b"..", UploadError::NotRegular),
            ("./Trip", SYMLINK, out.as_bytes(), UploadError::NotRegular),
            ("./Trip/dev", DEVICE, b"", UploadError::NotRegular),
            ("./Trip/pipe", 0o010644, b"", UploadError::NotRegular),
            ("./Trip/sock", 0o140644, b"", UploadError::NotRegular),
            ("./Trip/none", 0, b"", UploadError::NotRegular),
            (".", FILE, b"x", UploadError::NotRegular),
        ];
        for (path, mode, data, want) in cases {
            // After a good file, and after a good folder with a file in it.
            let first = if want == UploadError::Duplicate || path == "./a.txt" {
                good
            } else {
                ("./Trip/ok.jpg", FILE, &b"ok"[..])
            };
            let got = run(dir.path(), &announced, &[first, (path, mode, data)]);
            assert_eq!(got, Err(want), "{path:?}");
            assert!(tree(dir.path()).is_empty(), "{path:?} left something");
        }
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    /// Quick Send clears half files that its own earlier runs left, by name.
    /// It must not take one of ours for one of its own: ours may sit
    /// untouched for as long as the rest of an upload takes.
    #[test]
    fn quick_sends_sweep_leaves_our_half_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (temp, _file) = create_temp(dir.path(), 1, 0).unwrap();
        let removed =
            openplay_abilities::quick_send::remove_stale_temps(dir.path(), Duration::ZERO);
        assert_eq!(removed, 0);
        assert!(temp.exists(), "Quick Send's sweep removed our half file");
    }

    /// A file as `create_temp` makes it: owner-only on Unix.
    fn make(path: &Path) {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(path).unwrap();
    }

    #[test]
    fn our_sweep_removes_only_our_own_old_half_files() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        // A mark from another run of the program.
        let other = if run_mark() == 0x0bad_f00d {
            "0badf00e"
        } else {
            "0badf00d"
        };
        let old = base.join(format!(".openplay-airdrop-{other}-1-0.part"));
        make(&old);
        fs::create_dir_all(base.join("Trip").join("day 2")).unwrap();
        let nested = base
            .join("Trip")
            .join("day 2")
            .join(format!(".openplay-airdrop-{other}-3-2.part"));
        make(&nested);

        // Kept: this run's own, Quick Send's, and every name we never made.
        let (mine, _file) = create_temp(base, 7, 0).unwrap();
        let mut kept = vec![mine];
        for name in [
            format!(".openplay-{other}-1-0.part"),
            format!(".openplay-airdrop-{other}-1-0.part.txt"),
            // (Its own number: some file systems ignore case.)
            format!(".openplay-airdrop-{}-6-0.part", other.to_uppercase()),
            format!(".openplay-airdrop-{other}-x-0.part"),
            format!(".openplay-airdrop-{other}-1.part"),
            format!(".openplay-airdrop-{other}-1-0-0.part"),
            format!("openplay-airdrop-{other}-1-0.part"),
            "notes.part".to_string(),
        ] {
            let path = base.join(name);
            make(&path);
            kept.push(path);
        }
        let folder = base.join(format!(".openplay-airdrop-{other}-5-0.part"));
        fs::create_dir(&folder).unwrap();
        kept.push(folder);
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let open = base.join(format!(".openplay-airdrop-{other}-2-0.part"));
            make(&open);
            fs::set_permissions(&open, fs::Permissions::from_mode(0o644)).unwrap();
            kept.push(open);
            let target = outside.path().join("keep.txt");
            make(&target);
            let link = base.join(format!(".openplay-airdrop-{other}-4-0.part"));
            std::os::unix::fs::symlink(&target, &link).unwrap();
            kept.push(link);
            kept.push(target);
        }

        // A recent one may belong to an upload that is still running.
        assert_eq!(remove_stale_parts(base, Duration::from_secs(3600), 16), 0);
        assert!(old.exists() && nested.exists());

        // Not deeper than asked.
        assert_eq!(remove_stale_parts(base, Duration::ZERO, 1), 1);
        assert!(!old.exists() && nested.exists());
        assert_eq!(remove_stale_parts(base, Duration::ZERO, 16), 1);
        assert!(!nested.exists());
        for path in &kept {
            assert!(fs::symlink_metadata(path).is_ok(), "{path:?} was removed");
        }
        // Quick Send's own sweep takes its file and none of ours.
        make(&old);
        assert_eq!(
            openplay_abilities::quick_send::remove_stale_temps(base, Duration::ZERO),
            1
        );
        assert!(old.exists());
        assert!(!base.join(format!(".openplay-{other}-1-0.part")).exists());
        // A folder that is not there is no error.
        assert_eq!(
            remove_stale_parts(&base.join("missing"), Duration::ZERO, 16),
            0
        );
    }

    /// When moving the files into place fails partway, the ones already
    /// moved are taken away again: "failed" means nothing was kept.
    #[test]
    fn a_failure_while_installing_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("mine.txt"), b"mine").unwrap();
        let mut pending = Vec::new();
        for (i, name) in ["a.txt", "b.txt", "c.txt"].iter().enumerate() {
            let (temp, mut file) = create_temp(dir.path(), 9_999, i).unwrap();
            file.write_all(b"data").unwrap();
            pending.push((temp, dir.path().to_path_buf(), name.to_string(), 4));
        }
        let calls = std::cell::Cell::new(0);
        let result = install_all(pending, |temp, parent, name| {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                return Err(DestError::NoFreeName);
            }
            install(temp, parent, name)
        });
        assert!(matches!(result, Err(UploadError::Disk(_))));
        // Neither the two that were in place nor any half file is left; what
        // was there before is untouched.
        assert_eq!(tree(dir.path()), ["mine.txt"]);
        assert_eq!(fs::read(dir.path().join("mine.txt")).unwrap(), b"mine");
    }

    #[test]
    fn a_hidden_file_inside_a_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for path in ["./Trip/.bashrc", "./Trip/.config/x", "./Trip/.hidden"] {
            let kind = if path.ends_with("hidden") {
                FOLDER
            } else {
                FILE
            };
            assert_eq!(
                run(
                    dir.path(),
                    &[("Trip", true)],
                    &[("./Trip/ok.jpg", FILE, b"ok"), (path, kind, b"")]
                ),
                Err(UploadError::BadPath),
                "{path}"
            );
            assert!(tree(dir.path()).is_empty());
        }
    }

    #[test]
    fn archives_that_are_cut_empty_or_not_archives_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let announced = offer(&[("a.txt", false)]);
        let limits = Limits::default();
        let packed = gzip(&archive(&[("./a.txt", FILE, &[7u8; 5000])]));
        for cut in [
            0,
            1,
            9,
            10,
            packed.len() / 2,
            packed.len() - 9,
            packed.len() - 1,
        ] {
            assert_eq!(
                unpack(&packed[..cut], &announced, dir.path(), &limits),
                Err(UploadError::BadArchive),
                "cut at {cut}"
            );
        }
        // The archive without its end mark, in a whole gzip stream.
        let mut no_end = Vec::new();
        newc(&mut no_end, "./a.txt", FILE, b"hello");
        assert_eq!(
            unpack(&gzip(&no_end)[..], &announced, dir.path(), &limits),
            Err(UploadError::BadArchive)
        );
        // Not gzip; gzip of something that is not cpio; an archive of nothing.
        assert_eq!(
            unpack(
                &archive(&[("./a.txt", FILE, b"x")])[..],
                &announced,
                dir.path(),
                &limits
            ),
            Err(UploadError::BadArchive)
        );
        assert_eq!(
            unpack(
                &gzip(b"PK\x03\x04 this is a zip")[..],
                &announced,
                dir.path(),
                &limits
            ),
            Err(UploadError::BadArchive)
        );
        assert_eq!(
            run(dir.path(), &[("a.txt", false)], &[(".", FOLDER, b"")]),
            Err(UploadError::Empty)
        );
        assert!(tree(dir.path()).is_empty());
    }

    #[test]
    fn size_count_and_expansion_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let announced = offer(&[("a.bin", false), ("Trip", true)]);

        // Larger than the limit, though it does not expand much.
        let noise: Vec<u8> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let limits = Limits {
            max_upload_bytes: 100_000,
            ..Limits::default()
        };
        let packed = gzip(&archive(&[("./a.bin", FILE, &noise)]));
        assert_eq!(
            unpack(&packed[..], &announced, dir.path(), &limits),
            Err(UploadError::TooBig)
        );
        // The limit also counts what follows the end mark.
        let mut padded = archive(&[("./a.bin", FILE, b"x")]);
        padded.extend_from_slice(&noise);
        assert_eq!(
            unpack(&gzip(&padded)[..], &announced, dir.path(), &limits),
            Err(UploadError::TooBig)
        );

        // A bomb: 64 MiB of zeros packs to about 64 KiB. It is stopped long
        // before it is all written, under the default limits.
        let zeros = vec![0u8; 64 * 1024 * 1024];
        let bomb = gzip(&archive(&[("./a.bin", FILE, &zeros)]));
        assert!(bomb.len() < 200_000);
        assert_eq!(
            unpack(&bomb[..], &announced, dir.path(), &Limits::default()),
            Err(UploadError::Bomb)
        );
        // A header that claims a huge file over a few bytes is only cut short.
        let mut liar = Vec::new();
        newc(&mut liar, "./a.bin", FILE, b"abc");
        liar[6 + 6 * 8..6 + 7 * 8].copy_from_slice(b"ffffffff");
        assert_eq!(
            unpack(&gzip(&liar)[..], &announced, dir.path(), &Limits::default()),
            Err(UploadError::BadArchive)
        );

        // More files, or more folders, than allowed.
        let limits = Limits {
            max_files: 3,
            ..Limits::default()
        };
        let names: Vec<String> = (0..4).map(|i| format!("./Trip/{i}")).collect();
        let files: Vec<_> = names
            .iter()
            .map(|n| (n.as_str(), FILE, &b"x"[..]))
            .collect();
        assert_eq!(
            unpack(&gzip(&archive(&files))[..], &announced, dir.path(), &limits),
            Err(UploadError::TooManyFiles)
        );
        let dirs: Vec<_> = names
            .iter()
            .map(|n| (n.as_str(), FOLDER, &b""[..]))
            .collect();
        assert_eq!(
            unpack(&gzip(&archive(&dirs))[..], &announced, dir.path(), &limits),
            Err(UploadError::TooManyFiles)
        );
        assert!(unpack(
            &gzip(&archive(&files[..3]))[..],
            &announced,
            dir.path(),
            &limits
        )
        .is_ok());
        assert_eq!(tree(dir.path()).len(), 4);
    }

    /// A link already in the folder is a taken name, never a way out.
    #[cfg(unix)]
    #[test]
    fn a_link_planted_in_the_folder_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        fs::write(&victim, b"precious").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join("a.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("Trip")).unwrap();
        let saved = run(
            dir.path(),
            &[("a.txt", false), ("Trip", true)],
            &[("./a.txt", FILE, b"evil"), ("./Trip/x", FILE, b"evil")],
        )
        .unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"precious");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        let real = dir.path().canonicalize().unwrap();
        assert_eq!(saved[0].path, real.join("a (1).txt"));
        assert_eq!(saved[1].path, real.join("Trip (1)").join("x"));
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_file_is_not_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut a = Vec::new();
        newc(&mut a, "./a.txt", 0o104777, b"#!/bin/sh\n"); // set-uid, all may run
        end(&mut a, true);
        let saved = unpack(
            &gzip(&a)[..],
            &offer(&[("a.txt", false)]),
            dir.path(),
            &Limits::default(),
        )
        .unwrap();
        let mode = fs::metadata(&saved[0].path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
    }
}
