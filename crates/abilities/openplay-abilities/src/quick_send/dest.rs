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

/// The temporary name for file `index` of a transfer, inside `base`. Hidden
/// and ending in `.part`, so a half-written file is never mistaken for a
/// finished one. The transfer id is receiver-minted, not from the sender.
pub fn temp_path(base: &Path, id: TransferId, index: usize) -> Result<PathBuf, DestError> {
    Ok(real_base(base)?.join(format!(".openplay-{}-{index}.part", id.value())))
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
}
