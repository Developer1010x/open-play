//! The files of one send: opened for reading when NekoDrop names them, and
//! handed to OpenPlay piece by piece once its user pressed Send.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;
#[cfg(any(windows, test))]
use std::path::Prefix;
use std::sync::atomic::{AtomicBool, Ordering};

use openplay_local_send::client::ClientWriter;
use openplay_local_send::{FileItem, MAX_DATA_BYTES};

/// One file, open. It is read through this handle only, so what was checked
/// is what is sent.
pub struct Outgoing {
    file: File,
    size: u64,
}

/// Why a path NekoDrop named is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A folder, a link, a device, or nothing at all.
    NotAFile,
    /// It is there and cannot be read.
    Unreadable,
    /// Its name is not text.
    Name,
    /// Not on a drive of this PC: another computer, a device, a pipe, or a
    /// second stream of a file.
    Elsewhere,
}

/// The rule for a path on Windows, where a path can also name another
/// computer (`\\server\share`), a device or a pipe (`\\.\`), and a hidden
/// second stream of a file (`name:stream`). Only a full path on a drive with
/// a letter passes, `C:\...` or `\\?\C:\...`, with no colon in the file name.
#[cfg(any(windows, test))]
fn is_on_a_drive(prefix: Option<Prefix<'_>>, rooted: bool, name: &str) -> bool {
    matches!(prefix, Some(Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && rooted
        && !name.contains(':')
}

/// Whether `path` is in a place files are taken from: on Windows a drive of
/// this PC, elsewhere anywhere.
fn may_be_opened(path: &Path, name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::path::Component;
        let mut parts = path.components();
        let prefix = match parts.next() {
            Some(Component::Prefix(prefix)) => Some(prefix.kind()),
            _ => None,
        };
        let rooted = matches!(parts.next(), Some(Component::RootDir));
        is_on_a_drive(prefix, rooted, name)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        true
    }
}

/// Opens `path` for reading, if it is a plain file. A link at the last name
/// is not followed: the link itself is opened, or the system refuses, and
/// what was opened is then checked. A link in a folder name above it is
/// followed, as for any program.
pub fn open(path: &Path) -> Result<(FileItem, Outgoing), Refused> {
    let name = path
        .file_name()
        .ok_or(Refused::NotAFile)?
        .to_str()
        .ok_or(Refused::Name)?;
    if !may_be_opened(path, name) {
        return Err(Refused::Elsewhere);
    }
    let is_file = |meta: io::Result<std::fs::Metadata>| match meta {
        Ok(meta) if meta.is_file() => Ok(meta),
        Ok(_) => Err(Refused::NotAFile),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Refused::NotAFile),
        Err(_) => Err(Refused::Unreadable),
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Not through a link, and never waiting for the other end of a FIFO.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never its target.
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        // Which of the two it is, the name tells: nothing is opened by it.
        Err(_) => {
            return Err(is_file(std::fs::symlink_metadata(path))
                .map_or_else(|e| e, |_| Refused::Unreadable))
        }
    };
    // Asked of what was opened, not of the name, which may be another file
    // by now.
    let size = is_file(file.metadata())?.len();
    let item = FileItem {
        name: name.to_string(),
        size,
    };
    Ok((item, Outgoing { file, size }))
}

/// How [`pump`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Pumped {
    /// All bytes went out, or there is nobody left to send them to.
    Over,
    /// A file could not be read to the size it had when it was opened.
    FileFailed,
}

/// Sends the bytes of `files`, in order, as the send `id`. Never holds more
/// than one piece in memory. Stops between two pieces once `stop` is set.
pub fn pump(writer: &ClientWriter, id: u64, files: Vec<Outgoing>, stop: &AtomicBool) -> Pumped {
    let mut piece = vec![0; MAX_DATA_BYTES];
    for (place, mut outgoing) in files.into_iter().enumerate() {
        let mut left = outgoing.size;
        while left > 0 {
            if stop.load(Ordering::Relaxed) {
                return Pumped::Over;
            }
            let want = usize::try_from(left).map_or(piece.len(), |left| left.min(piece.len()));
            let read = match outgoing.file.read(&mut piece[..want]) {
                // Shorter than it was.
                Ok(0) => return Pumped::FileFailed,
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Pumped::FileFailed,
            };
            if writer.data(id, place, &piece[..read]).is_err() {
                // The connection is gone, which its reader reports.
                return Pumped::Over;
            }
            left -= read as u64;
        }
    }
    Pumped::Over
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_windows_only_a_full_path_on_a_lettered_drive_passes() {
        use std::ffi::OsStr;
        let (server, share) = (OsStr::new("server"), OsStr::new("share"));
        assert!(is_on_a_drive(Some(Prefix::Disk(b'C')), true, "a.txt"));
        assert!(is_on_a_drive(
            Some(Prefix::VerbatimDisk(b'D')),
            true,
            "a.txt"
        ));
        let elsewhere = [
            // \\server\share\a.txt and \\?\UNC\server\share\a.txt
            Some(Prefix::UNC(server, share)),
            Some(Prefix::VerbatimUNC(server, share)),
            // \\.\pipe\a.txt, \\.\NUL, \\?\GLOBALROOT\...
            Some(Prefix::DeviceNS(OsStr::new("pipe"))),
            Some(Prefix::Verbatim(OsStr::new("GLOBALROOT"))),
            // \a.txt and a.txt
            None,
        ];
        for prefix in elsewhere {
            assert!(!is_on_a_drive(prefix, true, "a.txt"), "{prefix:?}");
        }
        // C:a.txt is wherever the program happens to stand on C.
        assert!(!is_on_a_drive(Some(Prefix::Disk(b'C')), false, "a.txt"));
        // A second stream of a file.
        assert!(!is_on_a_drive(
            Some(Prefix::Disk(b'C')),
            true,
            "a.txt:hidden"
        ));
        assert!(!is_on_a_drive(
            Some(Prefix::Disk(b'C')),
            true,
            "a.txt::$DATA"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_to_another_computer_a_device_or_a_stream_is_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"hello").unwrap();
        assert!(open(&file).is_ok());
        let stream = format!("{}:hidden", file.display());
        // Not every file system has streams; the rule is about the name.
        let _ = std::fs::write(&stream, b"x");
        for path in [
            stream.as_str(),
            r"\\.\pipe\openplay-test",
            r"\\.\NUL\x",
            r"\\localhost\C$\Windows\win.ini",
            r"\\?\UNC\localhost\C$\Windows\win.ini",
            r"\Windows\win.ini",
            r"C:win.ini",
            "a.txt",
        ] {
            let refused = open(Path::new(path)).map(|_| ()).unwrap_err();
            assert_eq!(refused, Refused::Elsewhere, "{path}");
        }
        // A device with nothing after it has no file name at all: it is
        // refused before the place is looked at, and never opened.
        let refused = open(Path::new(r"\\.\NUL")).map(|_| ()).unwrap_err();
        assert_eq!(refused, Refused::NotAFile);
    }

    #[test]
    fn only_a_plain_file_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"hello").unwrap();
        let (item, outgoing) = open(&file).unwrap();
        assert_eq!((item.name.as_str(), item.size), ("a.txt", 5));
        assert_eq!(outgoing.size, 5);

        let refused = |path: &Path| open(path).map(|_| ()).unwrap_err();
        assert_eq!(refused(dir.path()), Refused::NotAFile);
        assert_eq!(refused(&dir.path().join("missing")), Refused::NotAFile);
        assert_eq!(refused(Path::new("")), Refused::NotAFile);
        assert_eq!(refused(Path::new("/")), Refused::NotAFile);
        assert_eq!(refused(&dir.path().join("..")), Refused::NotAFile);
        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert_eq!(refused(&link), Refused::NotAFile);
            assert_eq!(refused(Path::new("/dev/null")), Refused::NotAFile);
            use std::os::unix::ffi::OsStrExt;
            let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"\xff.txt"));
            // Some file systems refuse such a name; then there is nothing to try.
            if std::fs::write(&odd, b"x").is_ok() {
                assert_eq!(refused(&odd), Refused::Name);
            }
        }
    }
}
