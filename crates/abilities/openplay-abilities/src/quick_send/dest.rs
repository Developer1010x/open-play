//! Where a received file goes: inside a base directory, never over anything.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::name::{sanitize_file_name, NameError};
use super::transfer::TransferId;

/// Why no destination could be given.
#[derive(Debug, Error)]
pub enum DestError {
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("the folder is not a usable directory")]
    BadBase,
    #[error("the temporary file is not a plain file inside the folder")]
    BadTemp,
    #[error("no free name was found")]
    NoFreeName,
    #[error("disk error: {0}")]
    Io(#[from] io::Error),
}

const MAX_TRIES: u32 = 10_000;

/// The directory itself, with symlinks resolved once, so every later check
/// compares against the real place. A base that is a symlink to a directory
/// is followed; everything below it is never followed (see [`choose_destination`]).
fn real_base(base: &Path) -> Result<PathBuf, DestError> {
    let real = base.canonicalize().map_err(|_| DestError::BadBase)?;
    if real.is_dir() {
        Ok(real)
    } else {
        Err(DestError::BadBase)
    }
}

/// "a.txt" -> "a.txt", "a (1).txt", "a (2).txt"...; ".rc" -> ".rc", ".rc (1)".
fn candidate(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// True if anything at all is at `path`, a dangling symlink included. The
/// link itself is looked at, never what it points to, so a link planted in
/// the folder makes that name taken instead of redirecting a write.
fn taken(path: &Path) -> Result<bool, DestError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The first free path for `name` directly inside `base`: `name`, then
/// `name (1)`, `name (2)`... The name is sanitised here too, so an unchecked
/// name cannot get through. The result's parent is always the real `base`.
/// This only names a path; [`install`] is what creates it without clobbering.
pub fn choose_destination(base: &Path, name: &str) -> Result<PathBuf, DestError> {
    let name = sanitize_file_name(name)?;
    let base = real_base(base)?;
    for n in 0..MAX_TRIES {
        let path = base.join(candidate(&name, n));
        debug_assert_eq!(path.parent(), Some(base.as_path()));
        if !taken(&path)? {
            return Ok(path);
        }
    }
    Err(DestError::NoFreeName)
}

/// Make a NEW folder for a received folder, directly inside `base`, and
/// return it: `name`, or `name (1)`, `name (2)`... if that is taken.
///
/// It never joins an existing folder. `create_dir` fails if anything at all
/// has the name, a link included, so the folder returned was made here, now,
/// and is empty. Everything of this transfer then goes inside it, with
/// [`ensure_subdir`] for the folders below.
pub fn create_folder_root(base: &Path, name: &str) -> Result<PathBuf, DestError> {
    let name = sanitize_file_name(name)?;
    let base = real_base(base)?;
    for n in 0..MAX_TRIES {
        // A folder name has no extension to keep: "v1.2" becomes "v1.2 (1)".
        let folder = if n == 0 {
            name.clone()
        } else {
            format!("{name} ({n})")
        };
        let path = base.join(folder);
        debug_assert_eq!(path.parent(), Some(base.as_path()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(DestError::NoFreeName)
}

/// The folder `name` directly inside `parent`: made now, or made earlier in
/// this transfer.
///
/// Call it only with a `parent` that is a folder from [`create_folder_root`]
/// or from this function. That is what makes "already there" safe: inside a
/// folder this transfer made, the only folders are the ones it made. A link
/// or a file with that name is refused, never followed.
pub fn ensure_subdir(parent: &Path, name: &str) -> Result<PathBuf, DestError> {
    let name = sanitize_file_name(name)?;
    let parent = real_base(parent)?;
    let path = parent.join(name);
    debug_assert_eq!(path.parent(), Some(parent.as_path()));
    match fs::create_dir(&path) {
        Ok(()) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // The link itself is looked at: a link to a folder is not a folder.
            if fs::symlink_metadata(&path)?.is_dir() {
                Ok(path)
            } else {
                Err(DestError::BadBase)
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// The temporary name for file `index` of a transfer, inside `base`. Hidden
/// and ending in `.part`, so a half-written file is never mistaken for a
/// finished one. The transfer id is receiver-minted, not from the sender.
///
/// The name also holds a value that differs from one run of the program to
/// the next. Transfer ids start again at 1 in every run, so without it a
/// half file left by a run that was killed would have the name of the first
/// file of every later run, and that transfer would fail.
pub fn temp_path(base: &Path, id: TransferId, index: usize) -> Result<PathBuf, DestError> {
    Ok(real_base(base)?.join(format!(
        ".openplay-{:08x}-{}-{index}.part",
        run_mark(),
        id.value()
    )))
}

/// A value chosen once per run of the program. It only has to differ between
/// runs; it protects nothing.
fn run_mark() -> u32 {
    static MARK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MARK.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        nanos ^ std::process::id().rotate_left(16)
    })
}

/// Create the temporary file, failing if anything is already there (a link
/// included: `create_new` never follows one). Owner-only on Unix.
pub fn create_temp(
    base: &Path,
    id: TransferId,
    index: usize,
) -> Result<(PathBuf, File), DestError> {
    let path = temp_path(base, id, index)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path)?;
    Ok((path, file))
}

/// Move a verified temporary file into place under a name that did not exist,
/// and return the final path. Call it only after [`crate::quick_send::QuickSend::end_file`]
/// returned a [`crate::quick_send::VerifiedFile`].
///
/// It never overwrites. The file is hard-linked to the new name, which fails
/// if the name exists, even if another program made it this instant; then the
/// temp name is removed. A file system with no hard links (FAT and exFAT, so
/// most USB sticks and memory cards) refuses that, and there the file is
/// renamed with "fail if the name is taken" instead (see [`rename_new`]).
/// That is measured on Linux only. On Apple systems the same call exists,
/// but whether their FAT and exFAT drivers honour it is not known; if not,
/// such a disk is refused there as before.
/// There is never a fallback to a rename that replaces: where neither way
/// exists this fails and the temp file stays.
pub fn install(temp: &Path, base: &Path, name: &str) -> Result<PathBuf, DestError> {
    let real = real_base(base)?;
    let meta = fs::symlink_metadata(temp).map_err(|_| DestError::BadTemp)?;
    if !meta.is_file() || temp.parent().map(|p| p.canonicalize().ok()) != Some(Some(real.clone())) {
        return Err(DestError::BadTemp);
    }
    for _ in 0..100 {
        let dest = choose_destination(&real, name)?;
        let linked = match fs::hard_link(temp, &dest) {
            Ok(()) => {
                fs::remove_file(temp)?;
                return Ok(dest);
            }
            Err(e) => e,
        };
        if linked.kind() == io::ErrorKind::AlreadyExists {
            continue;
        }
        // No hard links here, or some other failure. The rename either puts
        // the file under the free name, says the name was taken meanwhile,
        // or fails for the real reason.
        match rename_new(temp, &dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            // This system has no such rename: report why the link failed.
            Err(e) if e.kind() == io::ErrorKind::Unsupported => return Err(linked.into()),
            Err(e) => return Err(e.into()),
        }
    }
    Err(DestError::NoFreeName)
}

/// Free space, in bytes, on the disk that holds `dir`, as far as this user
/// may fill it. It is the disk the folder is really on, whichever that is.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub fn free_space(dir: &Path) -> io::Result<u64> {
    let disk = rustix::fs::statvfs(dir).map_err(io::Error::from)?;
    usable_bytes(disk.f_blocks, disk.f_bavail, disk.f_frsize)
        .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))
}

/// Free bytes from what the system reported, or `None` when the report says
/// nothing. Some file systems (network and FUSE mounts among them) answer
/// with all zeros: that is "not known", not "full", and must not make every
/// transfer look too big.
fn usable_bytes(blocks: u64, available: u64, block_size: u64) -> Option<u64> {
    if blocks == 0 || block_size == 0 {
        return None;
    }
    // Blocks an ordinary user may use, times the size of one block.
    Some(available.saturating_mul(block_size))
}

/// This system is not asked.
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
pub fn free_space(_dir: &Path) -> io::Result<u64> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Renames `from` to `to`, and fails with `AlreadyExists` if anything has the
/// name `to`. It never replaces. The check and the rename are one step in the
/// kernel, so another program cannot slip a file in between.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

/// No such call is used on this system.
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn rename_new(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let a = choose_destination(base, "a.txt").unwrap();
        assert_eq!(a.file_name().unwrap(), "a.txt");
        fs::write(&a, b"old").unwrap();
        let b = choose_destination(base, "a.txt").unwrap();
        assert_eq!(b.file_name().unwrap(), "a (1).txt");
        fs::write(&b, b"old").unwrap();
        assert_eq!(
            choose_destination(base, "a.txt")
                .unwrap()
                .file_name()
                .unwrap(),
            "a (2).txt"
        );
        fs::write(base.join(".rc"), b"x").unwrap();
        assert_eq!(
            choose_destination(base, ".rc")
                .unwrap()
                .file_name()
                .unwrap(),
            ".rc (1)"
        );
    }

    #[test]
    fn hostile_names_never_get_a_path() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../x", "/etc/passwd", "C:\\x", "a\0b", "CON"] {
            assert!(choose_destination(dir.path(), bad).is_err());
        }
        assert!(choose_destination(&dir.path().join("missing"), "a").is_err());
    }

    #[test]
    fn install_keeps_old_content_and_removes_temp() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        fs::write(base.join("a.txt"), b"old").unwrap();
        let (temp, mut f) = create_temp(base, TransferId::for_test(7), 0).unwrap();
        io::Write::write_all(&mut f, b"new").unwrap();
        drop(f);
        let dest = install(&temp, base, "a.txt").unwrap();
        assert_eq!(dest.file_name().unwrap(), "a (1).txt");
        assert_eq!(fs::read(base.join("a.txt")).unwrap(), b"old");
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert!(!temp.exists());
        // A second create of the same temp name is refused only while it exists.
        assert!(create_temp(base, TransferId::for_test(7), 0).is_ok());
        assert!(create_temp(base, TransferId::for_test(7), 0).is_err());
    }

    #[test]
    fn install_refuses_a_temp_outside_the_folder_or_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let base = dir.path();
        let stray = other.path().join("x.part");
        fs::write(&stray, b"x").unwrap();
        assert!(matches!(
            install(&stray, base, "a"),
            Err(DestError::BadTemp)
        ));
        assert!(stray.exists());
        #[cfg(unix)]
        {
            let link = base.join(".openplay-1-0.part");
            std::os::unix::fs::symlink(&stray, &link).unwrap();
            assert!(matches!(install(&link, base, "a"), Err(DestError::BadTemp)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_symlink_is_a_taken_name_not_a_way_out() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        fs::write(&victim, b"precious").unwrap();
        let base = dir.path();
        // A link to a file, a dangling link, and a link to a directory.
        std::os::unix::fs::symlink(&victim, base.join("a.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("nope"), base.join("b.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path(), base.join("d")).unwrap();

        let (temp, mut f) = create_temp(base, TransferId::for_test(1), 0).unwrap();
        io::Write::write_all(&mut f, b"evil").unwrap();
        drop(f);
        let dest = install(&temp, base, "a.txt").unwrap();
        assert_eq!(dest.file_name().unwrap(), "a (1).txt");
        assert_eq!(fs::read(&victim).unwrap(), b"precious");
        assert_eq!(
            choose_destination(base, "b.txt")
                .unwrap()
                .file_name()
                .unwrap(),
            "b (1).txt"
        );
        assert_eq!(
            choose_destination(base, "d").unwrap().file_name().unwrap(),
            "d (1)"
        );
        assert!(!outside.path().join("nope").exists());
        // Every result is directly inside the real folder.
        assert_eq!(dest.parent().unwrap(), base.canonicalize().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_base_that_is_a_symlink_resolves_to_the_real_folder() {
        let real = tempfile::tempdir().unwrap();
        let holder = tempfile::tempdir().unwrap();
        let link = holder.path().join("Downloads");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let p = choose_destination(&link, "a").unwrap();
        assert_eq!(p.parent().unwrap(), real.path().canonicalize().unwrap());
    }

    // ── Folders ──

    #[test]
    fn a_received_folder_is_always_a_new_folder() {
        let dir = tempfile::tempdir().unwrap();
        // The user already has a folder with this name, with a file in it.
        fs::create_dir(dir.path().join("Photos")).unwrap();
        fs::write(dir.path().join("Photos/mine.jpg"), b"mine").unwrap();

        let first = create_folder_root(dir.path(), "Photos").unwrap();
        assert_eq!(first.file_name().unwrap(), "Photos (1)");
        let second = create_folder_root(dir.path(), "Photos").unwrap();
        assert_eq!(second.file_name().unwrap(), "Photos (2)");
        assert!(fs::read_dir(&first).unwrap().next().is_none(), "made empty");

        // The user's own folder was not touched.
        assert_eq!(
            fs::read(dir.path().join("Photos/mine.jpg")).unwrap(),
            b"mine"
        );
        assert_eq!(fs::read_dir(dir.path().join("Photos")).unwrap().count(), 1);

        // A folder name keeps its dots: nothing is treated as an extension.
        fs::create_dir(dir.path().join("v1.2")).unwrap();
        let dotted = create_folder_root(dir.path(), "v1.2").unwrap();
        assert_eq!(dotted.file_name().unwrap(), "v1.2 (1)");
    }

    #[test]
    fn a_file_with_the_folders_name_does_not_stop_it_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Photos"), b"a file, not a folder").unwrap();
        let made = create_folder_root(dir.path(), "Photos").unwrap();
        assert_eq!(made.file_name().unwrap(), "Photos (1)");
        assert_eq!(
            fs::read(dir.path().join("Photos")).unwrap(),
            b"a file, not a folder"
        );
    }

    #[test]
    fn hostile_folder_names_make_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = create_folder_root(dir.path(), "ok").unwrap();
        for bad in ["..", ".", "", "a/b", "/etc", "C:", "con", "x\0y"] {
            assert!(create_folder_root(dir.path(), bad).is_err(), "{bad:?}");
            assert!(ensure_subdir(&root, bad).is_err(), "{bad:?}");
        }
        // Only the one good folder exists, and it is empty.
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["ok"]);
        assert!(fs::read_dir(&root).unwrap().next().is_none());
    }

    #[test]
    fn a_subfolder_is_made_once_and_found_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = create_folder_root(dir.path(), "Photos").unwrap();
        let year = ensure_subdir(&root, "2026").unwrap();
        assert_eq!(year.parent().unwrap(), root.canonicalize().unwrap());
        // The second file of the same folder asks again and gets the same one.
        assert_eq!(ensure_subdir(&root, "2026").unwrap(), year);
        let month = ensure_subdir(&year, "12").unwrap();
        assert!(month.is_dir());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn a_file_where_a_subfolder_should_be_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = create_folder_root(dir.path(), "Photos").unwrap();
        fs::write(root.join("2026"), b"file").unwrap();
        assert!(matches!(
            ensure_subdir(&root, "2026"),
            Err(DestError::BadBase)
        ));
        assert_eq!(fs::read(root.join("2026")).unwrap(), b"file");
    }

    /// A link planted where a sub-folder should be must not lead the files
    /// out of the received folder.
    #[cfg(unix)]
    #[test]
    fn a_link_where_a_subfolder_should_be_is_refused_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = create_folder_root(dir.path(), "Photos").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("2026")).unwrap();

        assert!(matches!(
            ensure_subdir(&root, "2026"),
            Err(DestError::BadBase)
        ));
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());

        // The same for the top folder: a link with its name is a taken name.
        std::os::unix::fs::symlink(outside.path(), dir.path().join("Docs")).unwrap();
        let made = create_folder_root(dir.path(), "Docs").unwrap();
        assert_eq!(made.file_name().unwrap(), "Docs (1)");
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[test]
    fn a_disk_that_reports_nothing_is_unknown_not_full() {
        // All zeros, as some network and FUSE mounts answer.
        assert_eq!(usable_bytes(0, 0, 0), None);
        assert_eq!(usable_bytes(0, 0, 4096), None);
        assert_eq!(usable_bytes(1000, 10, 0), None);
        // A real, full disk is known, and has no room.
        assert_eq!(usable_bytes(1000, 0, 4096), Some(0));
        assert_eq!(usable_bytes(1000, 10, 4096), Some(40_960));
        // Numbers too big to multiply do not wrap around to "almost none".
        assert_eq!(usable_bytes(u64::MAX, u64::MAX, 4096), Some(u64::MAX));
    }

    // ── A file system with no hard links ──

    /// The rename used where hard links do not exist never replaces.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn rename_new_moves_onto_a_free_name_and_never_onto_a_taken_one() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join(".t.part");
        let taken = dir.path().join("taken.txt");
        let free = dir.path().join("free.txt");
        fs::write(&from, b"new").unwrap();
        fs::write(&taken, b"old").unwrap();

        let refused = rename_new(&from, &taken).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&taken).unwrap(),
            b"old",
            "the existing file is untouched"
        );
        assert_eq!(
            fs::read(&from).unwrap(),
            b"new",
            "and the new one is still there"
        );

        // A folder or a link with the name is a taken name too.
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            rename_new(&from, &folder).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&taken, &link).unwrap();
            assert_eq!(
                rename_new(&from, &link).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(fs::read(&taken).unwrap(), b"old");
        }

        rename_new(&from, &free).unwrap();
        assert_eq!(fs::read(&free).unwrap(), b"new");
        assert!(!from.exists(), "a rename leaves nothing under the old name");
    }

    /// The whole of `install` on a real disk with no hard links. It needs
    /// such a disk, which no CI machine has, so it runs only when
    /// `OPENPLAY_TEST_NOLINK_DIR` names a folder on one (a FAT or exFAT USB
    /// stick or image). The folder must be empty to start with.
    #[test]
    fn on_a_disk_with_no_hard_links_files_are_still_installed_and_never_overwritten() {
        let Some(base) = std::env::var_os("OPENPLAY_TEST_NOLINK_DIR") else {
            return;
        };
        let base = PathBuf::from(base).join(format!("openplay-test-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        // The premise: this disk really refuses hard links.
        fs::write(base.join("probe"), b"x").unwrap();
        assert!(
            fs::hard_link(base.join("probe"), base.join("probe-link")).is_err(),
            "this disk has hard links; point OPENPLAY_TEST_NOLINK_DIR at FAT or exFAT"
        );
        fs::remove_file(base.join("probe")).unwrap();

        // The room on this disk can be asked for, and is some sane number.
        let free = free_space(&base).unwrap();
        assert!(free > 0 && free < 1 << 50, "free space reported: {free}");

        fs::write(base.join("a.txt"), b"the user's own").unwrap();
        for (index, expected) in ["a (1).txt", "a (2).txt"].into_iter().enumerate() {
            let (temp, mut file) = create_temp(&base, TransferId::for_test(7), index).unwrap();
            use std::io::Write;
            file.write_all(b"received").unwrap();
            drop(file);
            let placed = install(&temp, &base, "a.txt").unwrap();
            assert_eq!(placed.file_name().unwrap(), expected);
            assert_eq!(fs::read(&placed).unwrap(), b"received");
            assert!(!temp.exists(), "the temporary name is gone");
        }
        assert_eq!(fs::read(base.join("a.txt")).unwrap(), b"the user's own");

        // A folder is received as a new folder here too.
        let root = create_folder_root(&base, "Photos").unwrap();
        let sub = ensure_subdir(&root, "2026").unwrap();
        let (temp, _file) = create_temp(&sub, TransferId::for_test(7), 9).unwrap();
        let placed = install(&temp, &sub, "x.jpg").unwrap();
        assert!(placed.ends_with("Photos/2026/x.jpg"));

        fs::remove_dir_all(&base).unwrap();
    }
}
