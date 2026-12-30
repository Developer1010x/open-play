//! The files of one send: opened for reading when NekoDrop names them, and
//! handed to OpenPlay piece by piece once its user pressed Send.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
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
}

/// Opens `path` for reading, if it is a plain file. A link is refused, not
/// followed.
pub fn open(path: &Path) -> Result<(FileItem, Outgoing), Refused> {
    let name = path
        .file_name()
        .ok_or(Refused::NotAFile)?
        .to_str()
        .ok_or(Refused::Name)?;
    let is_file = |meta: io::Result<std::fs::Metadata>| match meta {
        Ok(meta) if meta.is_file() => Ok(meta),
        Ok(_) => Err(Refused::NotAFile),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Refused::NotAFile),
        Err(_) => Err(Refused::Unreadable),
    };
    is_file(std::fs::symlink_metadata(path))?;
    let file = File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Refused::NotAFile,
        _ => Refused::Unreadable,
    })?;
    // Asked again of the open file: the name may point elsewhere by now.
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
