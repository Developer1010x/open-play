//! A reader for cpio archives, one entry at a time, never holding a file in
//! memory. Written from the format's public description (the `cpio(5)`
//! manual page): the new character format ("newc", magic `070701` or
//! `070702`, hexadecimal fields), which is what the published analysis of
//! the protocol reports for an upload, and the old character format (magic
//! `070707`, octal fields), read as well because no run with an Apple device
//! has confirmed which one arrives.
//!
//! It only reads headers and hands out bytes. What may be written where is
//! decided in `upload.rs`.

use std::io::{self, Read};

use crate::limits::MAX_PATH_BYTES;

/// Why an archive could not be read.
#[derive(Debug, thiserror::Error)]
pub enum CpioError {
    #[error("the archive is not a cpio archive this reader knows")]
    BadMagic,
    #[error("a header field is not a number")]
    BadNumber,
    #[error("an entry's path is empty, too long or not UTF-8")]
    BadPath,
    #[error("the archive ends in the middle")]
    Truncated,
    #[error(transparent)]
    Io(io::Error),
}

impl From<io::Error> for CpioError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(e)
        }
    }
}

/// What an entry is, from the type bits of its mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// A link, a device, a pipe, a socket or an unknown type.
    Other,
}

/// One entry's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// As written in the archive. Not checked here.
    pub path: String,
    pub kind: Kind,
    /// Bytes of data that follow.
    pub size: u64,
}

/// Reads entries from `inner`. After [`Reader::next_entry`] gives an entry,
/// [`Reader::read_data`] gives its bytes; what the caller leaves unread is
/// skipped by the next call.
pub struct Reader<R> {
    inner: R,
    /// Data bytes of the current entry not yet handed out.
    left: u64,
    /// Padding after the current entry's data.
    pad: u64,
    done: bool,
}

const TRAILER: &str = "TRAILER!!!";

fn number(field: &[u8], radix: u32) -> Result<u64, CpioError> {
    let text = std::str::from_utf8(field).map_err(|_| CpioError::BadNumber)?;
    // `from_str_radix` would take a sign; a header has digits only.
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CpioError::BadNumber);
    }
    u64::from_str_radix(text, radix).map_err(|_| CpioError::BadNumber)
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            left: 0,
            pad: 0,
            done: false,
        }
    }

    /// The reader below, to read what follows the archive.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    fn skip(&mut self, mut n: u64) -> Result<(), CpioError> {
        let mut buf = [0u8; 8192];
        while n > 0 {
            let want = n.min(buf.len() as u64) as usize;
            self.inner.read_exact(&mut buf[..want])?;
            n -= want as u64;
        }
        Ok(())
    }

    /// The next entry, or `None` at the archive's end mark. An archive that
    /// stops without its end mark is [`CpioError::Truncated`].
    pub fn next_entry(&mut self) -> Result<Option<Entry>, CpioError> {
        if self.done {
            return Ok(None);
        }
        self.skip(self.left + self.pad)?;
        self.left = 0;
        self.pad = 0;

        let mut magic = [0u8; 6];
        self.inner.read_exact(&mut magic)?;
        let (mode, size, name_len, name_pad, data_pad) = match &magic {
            b"070701" | b"070702" => {
                let mut h = [0u8; 104];
                self.inner.read_exact(&mut h)?;
                // 13 fields of 8 hexadecimal digits: ino mode uid gid nlink
                // mtime filesize devmajor devminor rdevmajor rdevminor
                // namesize check. Header plus name, and the data, are each
                // padded to a multiple of 4.
                let field = |i: usize| number(&h[i * 8..i * 8 + 8], 16);
                let (mode, size, name_len) = (field(1)?, field(6)?, field(11)?);
                let name_pad = (4 - (110 + name_len) % 4) % 4;
                (mode, size, name_len, name_pad, (4 - size % 4) % 4)
            }
            b"070707" => {
                let mut h = [0u8; 70];
                self.inner.read_exact(&mut h)?;
                // dev ino mode uid gid nlink rdev (6 each), mtime (11),
                // name size (6), file size (11); all octal, no padding.
                let mode = number(&h[12..18], 8)?;
                let name_len = number(&h[53..59], 8)?;
                let size = number(&h[59..70], 8)?;
                (mode, size, name_len, 0, 0)
            }
            _ => return Err(CpioError::BadMagic),
        };

        // The name is counted with its closing NUL.
        if name_len < 2 || name_len > MAX_PATH_BYTES as u64 + 1 {
            return Err(CpioError::BadPath);
        }
        let mut name = vec![0u8; name_len as usize];
        self.inner.read_exact(&mut name)?;
        if name.pop() != Some(0) {
            return Err(CpioError::BadPath);
        }
        let path = String::from_utf8(name).map_err(|_| CpioError::BadPath)?;
        self.skip(name_pad)?;

        if path == TRAILER {
            self.done = true;
            return Ok(None);
        }
        self.left = size;
        self.pad = data_pad;
        let kind = match mode & 0o170000 {
            0o100000 => Kind::File,
            0o040000 => Kind::Folder,
            _ => Kind::Other,
        };
        Ok(Some(Entry { path, kind, size }))
    }

    /// Up to `buf.len()` bytes of the current entry's data; 0 when it has
    /// all been read. Input that ends first is [`CpioError::Truncated`].
    pub fn read_data(&mut self, buf: &mut [u8]) -> Result<usize, CpioError> {
        let want = self.left.min(buf.len() as u64) as usize;
        if want == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(CpioError::Truncated);
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// Writes archives, in either format, for tests and for a test client. The
/// type of an entry is the caller's to choose, so that hostile archives can
/// be made. Nothing in the receiver calls it.
pub mod write {
    /// Mode bits of a plain file, a folder, a symbolic link and a character
    /// device.
    pub const FILE: u32 = 0o100644;
    pub const FOLDER: u32 = 0o040755;
    pub const SYMLINK: u32 = 0o120777;
    pub const DEVICE: u32 = 0o020666;

    /// One entry in the new character format.
    pub fn newc(out: &mut Vec<u8>, path: &str, mode: u32, data: &[u8]) {
        let fields = [
            0,
            mode as usize,
            0,
            0,
            1,
            0,
            data.len(),
            0,
            0,
            0,
            0,
            path.len() + 1,
            0,
        ];
        out.extend_from_slice(b"070701");
        for f in fields {
            out.extend_from_slice(format!("{f:08x}").as_bytes());
        }
        out.extend_from_slice(path.as_bytes());
        out.push(0);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    /// One entry in the old character format.
    pub fn odc(out: &mut Vec<u8>, path: &str, mode: u32, data: &[u8]) {
        out.extend_from_slice(
            format!(
                "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
                0,
                0,
                mode,
                0,
                0,
                1,
                0,
                0,
                path.len() + 1,
                data.len()
            )
            .as_bytes(),
        );
        out.extend_from_slice(path.as_bytes());
        out.push(0);
        out.extend_from_slice(data);
    }

    /// The end mark, in the new (`new == true`) or old character format.
    pub fn end(out: &mut Vec<u8>, new: bool) {
        if new {
            newc(out, "TRAILER!!!", 0, b"");
        } else {
            odc(out, "TRAILER!!!", 0, b"");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write::*;
    use super::*;

    fn all(bytes: &[u8]) -> Result<Vec<(Entry, Vec<u8>)>, CpioError> {
        let mut r = Reader::new(bytes);
        let mut out = Vec::new();
        while let Some(e) = r.next_entry()? {
            let mut data = Vec::new();
            let mut buf = [0u8; 7];
            loop {
                let n = r.read_data(&mut buf)?;
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
            }
            out.push((e, data));
        }
        Ok(out)
    }

    #[test]
    fn both_formats_give_the_same_entries() {
        for new in [false, true] {
            let put = if new { newc } else { odc };
            let mut a = Vec::new();
            put(&mut a, ".", FOLDER, b"");
            put(&mut a, "./a.txt", FILE, b"hello");
            put(&mut a, "./empty", FILE, b"");
            put(&mut a, "./link", SYMLINK, b"/etc/passwd");
            put(&mut a, "./seven77", FILE, b"1234567");
            end(&mut a, new);
            a.extend_from_slice(&[0u8; 300]); // block padding after the end
            let got = all(&a).unwrap();
            let view: Vec<_> = got
                .iter()
                .map(|(e, d)| (e.path.as_str(), e.kind, e.size, d.as_slice()))
                .collect();
            assert_eq!(
                view,
                [
                    (".", Kind::Folder, 0, &b""[..]),
                    ("./a.txt", Kind::File, 5, b"hello"),
                    ("./empty", Kind::File, 0, b""),
                    ("./link", Kind::Other, 11, b"/etc/passwd"),
                    ("./seven77", Kind::File, 7, b"1234567"),
                ],
                "new format: {new}"
            );
        }
    }

    #[test]
    fn unread_data_is_skipped() {
        let mut a = Vec::new();
        newc(&mut a, "a", FILE, b"12345");
        newc(&mut a, "b", FILE, b"xy");
        end(&mut a, true);
        let mut r = Reader::new(&a[..]);
        assert_eq!(r.next_entry().unwrap().unwrap().path, "a");
        let e = r.next_entry().unwrap().unwrap();
        assert_eq!((e.path.as_str(), e.size), ("b", 2));
        assert!(r.next_entry().unwrap().is_none());
        assert!(r.next_entry().unwrap().is_none());
    }

    #[test]
    fn every_cut_of_an_archive_is_truncated_never_a_panic() {
        for new in [false, true] {
            let mut a = Vec::new();
            let put = if new { newc } else { odc };
            put(&mut a, "./a.txt", FILE, b"hello");
            end(&mut a, new);
            for cut in 0..a.len() {
                assert!(
                    matches!(all(&a[..cut]), Err(CpioError::Truncated)),
                    "cut at {cut}, new format: {new}"
                );
            }
        }
    }

    #[test]
    fn bad_headers_are_refused() {
        assert!(matches!(
            all(b"0707xx and more bytes"),
            Err(CpioError::BadMagic)
        ));
        // Binary cpio (magic 0o070707 as a 16-bit number) is not read.
        assert!(matches!(
            all(&[0xc7, 0x71, 0, 0, 0, 0, 0, 0]),
            Err(CpioError::BadMagic)
        ));

        let mut a = Vec::new();
        odc(&mut a, "a", FILE, b"");
        a[20] = b'-'; // in the mode field
        assert!(matches!(all(&a), Err(CpioError::BadNumber)));
        let mut a = Vec::new();
        odc(&mut a, "a", FILE, b"");
        a[20] = b'9'; // not an octal digit
        assert!(matches!(all(&a), Err(CpioError::BadNumber)));

        // A path longer than the limit, with no bytes to back it: refused
        // from the header alone, nothing is allocated for it.
        let mut a = Vec::new();
        newc(&mut a, "a", FILE, b"");
        a[6 + 11 * 8..6 + 12 * 8].copy_from_slice(b"7fffffff");
        assert!(matches!(all(&a), Err(CpioError::BadPath)));
        let long = "p".repeat(MAX_PATH_BYTES + 1);
        let mut a = Vec::new();
        odc(&mut a, &long, FILE, b"");
        assert!(matches!(all(&a), Err(CpioError::BadPath)));
        let mut a = Vec::new();
        odc(&mut a, &long[1..], FILE, b"");
        end(&mut a, false);
        assert_eq!(all(&a).unwrap().len(), 1);

        // An empty path, a path that is not UTF-8, a path with no NUL.
        let mut a = Vec::new();
        odc(&mut a, "", FILE, b"");
        assert!(matches!(all(&a), Err(CpioError::BadPath)));
        let mut a = Vec::new();
        odc(&mut a, "ab", FILE, b"");
        let at = a.len() - 3;
        a[at] = 0xff;
        assert!(matches!(all(&a), Err(CpioError::BadPath)));
        let mut a = Vec::new();
        odc(&mut a, "ab", FILE, b"");
        let at = a.len() - 1;
        a[at] = b'c';
        assert!(matches!(all(&a), Err(CpioError::BadPath)));
    }

    #[test]
    fn a_size_larger_than_the_data_is_truncated() {
        let mut a = Vec::new();
        odc(&mut a, "a", FILE, b"abc");
        // Claim far more data than follows.
        let at = 6 + 59;
        a[at..at + 11].copy_from_slice(b"77777777777");
        assert!(matches!(all(&a), Err(CpioError::Truncated)));
    }
}
