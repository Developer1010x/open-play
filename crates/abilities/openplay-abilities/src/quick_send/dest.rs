//! Where a received file goes: inside a base directory, never over anything.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;

use super::name::{sanitize_file_name, NameError};
use super::transfer::{Limits, TransferId};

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

/// How old a half file must be before [`remove_stale_temps`] removes it. A
/// transfer in progress writes to its half file far more often than this (it
/// fails after `Limits::stall_ms` of silence), so a half file this old
/// belongs to no transfer, even one of another OpenPlay on this computer.
pub const STALE_TEMP_AGE: Duration = Duration::from_secs(10 * 60);

/// Most folder entries [`remove_stale_temps`] looks at. It only reads names.
const MAX_SWEEP_ENTRIES: usize = 20_000;

/// Removes the half files that runs of OpenPlay killed mid-transfer left in
/// `base` and the folders below it, and returns how many went.
///
/// Only a file OpenPlay made goes: a plain file (never a link, never a
/// folder), named exactly as [`temp_path`] names one, with a mark from
/// another run (this run's own half files are left to this run),
/// owner-only on Unix as [`create_temp`] makes it, and untouched for at
/// least `older_than` (normally [`STALE_TEMP_AGE`]). Links are never
/// followed, the walk goes no deeper than a received folder can, and it
/// stops after a bounded number of entries. Errors leave a file where it is.
pub fn remove_stale_temps(base: &Path, older_than: Duration) -> usize {
    let mut seen = 0;
    sweep(base, older_than, Limits::default().max_depth, &mut seen)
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
            if depth > 1 {
                removed += sweep(&path, older_than, depth - 1, seen);
            }
        } else if meta.is_file()
            && is_stale_temp_name(&entry.file_name())
            && made_by_create_temp(&meta)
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

/// `.openplay-<8 lowercase hex>-<digits>-<digits>.part`, with a mark that is
/// not this run's.
fn is_stale_temp_name(name: &std::ffi::OsStr) -> bool {
    let Some(rest) = name
        .to_str()
        .and_then(|n| n.strip_prefix(".openplay-"))
        .and_then(|n| n.strip_suffix(".part"))
    else {
        return false;
    };
    let mut parts = rest.split('-');
    let (Some(mark), Some(id), Some(index), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    mark.len() == 8
        && mark.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && digits(id)
        && digits(index)
        && mark != format!("{:08x}", run_mark())
}

fn made_by_create_temp(meta: &fs::Metadata) -> bool {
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
/// It never overwrites: the file is hard-linked to the new name (which fails
/// if the name exists, even if another process just made it) and the temp name
/// is removed. If the folder's file system has no hard links this fails and
/// the temp file stays; it never falls back to a replacing rename.
pub fn install(temp: &Path, base: &Path, name: &str) -> Result<PathBuf, DestError> {
    let real = real_base(base)?;
    let meta = fs::symlink_metadata(temp).map_err(|_| DestError::BadTemp)?;
    if !meta.is_file() || temp.parent().map(|p| p.canonicalize().ok()) != Some(Some(real.clone())) {
        return Err(DestError::BadTemp);
    }
    for _ in 0..100 {
        let dest = choose_destination(&real, name)?;
        match fs::hard_link(temp, &dest) {
            Ok(()) => {
                fs::remove_file(temp)?;
                return Ok(dest);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(DestError::NoFreeName)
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
    fn stale_half_files_of_earlier_runs_are_removed_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        // A mark from another run of the program.
        let other = if run_mark() == 0x0bad_f00d {
            "0badf00e"
        } else {
            "0badf00d"
        };
        let old = base.join(format!(".openplay-{other}-1-0.part"));
        make(&old);
        // Inside a received folder, as a folder transfer leaves it.
        fs::create_dir_all(base.join("Photos").join("2026")).unwrap();
        let nested = base
            .join("Photos")
            .join("2026")
            .join(format!(".openplay-{other}-3-2.part"));
        make(&nested);

        // Kept: this run's own half file, and every name OpenPlay never made.
        let mine = temp_path(base, TransferId::for_test(1), 0).unwrap();
        make(&mine);
        let mut kept = vec![mine];
        for name in [
            "notes.part".to_string(),
            ".openplay-1-0.part".to_string(),
            format!(".openplay-{other}-1-0.part.txt"),
            format!(".openplay-{}-6-0.part", other.to_uppercase()),
            format!(".openplay-{other}-x-0.part"),
            format!(".openplay-{other}-1-.part"),
            format!(".openplay-{other}0-1-0.part"),
        ] {
            let path = base.join(name);
            make(&path);
            kept.push(path);
        }
        let folder = base.join(format!(".openplay-{other}-5-0.part"));
        fs::create_dir(&folder).unwrap();
        kept.push(folder);
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Not owner-only: not made by `create_temp`.
            let open = base.join(format!(".openplay-{other}-2-0.part"));
            make(&open);
            fs::set_permissions(&open, fs::Permissions::from_mode(0o644)).unwrap();
            kept.push(open);
            // A link with the name: neither it nor what it points to goes.
            let target = outside.path().join("keep.txt");
            make(&target);
            let link = base.join(format!(".openplay-{other}-4-0.part"));
            std::os::unix::fs::symlink(&target, &link).unwrap();
            kept.push(link);
            kept.push(target);
        }

        // A recent one may belong to another OpenPlay still receiving.
        assert_eq!(remove_stale_temps(base, Duration::from_secs(3600)), 0);
        assert!(old.exists() && nested.exists());

        assert_eq!(remove_stale_temps(base, Duration::ZERO), 2);
        assert!(!old.exists());
        assert!(!nested.exists());
        for path in &kept {
            assert!(fs::symlink_metadata(path).is_ok(), "{path:?} was removed");
        }
        // A folder that is not there removes nothing and does not panic.
        assert_eq!(remove_stale_temps(&base.join("missing"), Duration::ZERO), 0);
    }
}
