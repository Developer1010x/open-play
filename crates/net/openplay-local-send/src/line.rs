//! Reading lines and raw bytes with a limit on each, from one buffer.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt};

/// Most bytes taken from the socket at once.
const READ_BYTES: usize = 64 * 1024;

/// A reader that never holds more than the longest line allowed and one read.
///
/// Both methods can be dropped half way (in a `select!`) and lose nothing:
/// what was read stays in the buffer.
pub(crate) struct Lines<R> {
    inner: R,
    buffer: Vec<u8>,
    /// How much of `buffer` is known to hold no line feed.
    scanned: usize,
    scratch: Box<[u8]>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: Vec::new(),
            scanned: 0,
            scratch: vec![0; READ_BYTES].into_boxed_slice(),
        }
    }

    /// The next line without its line feed. An error at the end of the stream,
    /// and for a line of more than `max` bytes.
    pub(crate) async fn line(&mut self, max: usize) -> io::Result<Vec<u8>> {
        loop {
            let feed = self.buffer[self.scanned..]
                .iter()
                .position(|b| *b == b'\n')
                .map(|at| self.scanned + at);
            if feed.unwrap_or(self.buffer.len()) > max {
                return Err(io::Error::other("the line is too long"));
            }
            if let Some(at) = feed {
                let mut line: Vec<u8> = self.buffer.drain(..=at).collect();
                line.pop();
                self.scanned = 0;
                return Ok(line);
            }
            self.scanned = self.buffer.len();
            let read = self.inner.read(&mut self.scratch).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.buffer.extend_from_slice(&self.scratch[..read]);
        }
    }

    /// Between one and `most` raw bytes. An error at the end of the stream.
    pub(crate) async fn bytes(&mut self, most: usize) -> io::Result<Vec<u8>> {
        if !self.buffer.is_empty() {
            self.scanned = 0;
            let take = most.min(self.buffer.len());
            return Ok(self.buffer.drain(..take).collect());
        }
        let most = most.min(self.scratch.len());
        let read = self.inner.read(&mut self.scratch[..most]).await?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(self.scratch[..read].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lines_and_bytes_share_one_stream() {
        let mut lines = Lines::new(&b"one\n\nrawtwo\nend"[..]);
        assert_eq!(lines.line(3).await.unwrap(), b"one");
        assert_eq!(lines.line(3).await.unwrap(), b"");
        assert_eq!(lines.bytes(3).await.unwrap(), b"raw");
        assert_eq!(lines.line(3).await.unwrap(), b"two");
        // Cut off: not a line.
        assert!(lines.line(10).await.is_err());
    }

    #[tokio::test]
    async fn a_line_over_the_limit_is_an_error_even_without_its_end() {
        assert!(Lines::new(&b"four\n"[..]).line(3).await.is_err());
        // Never ends, and is not read to its end either.
        let endless = tokio::io::repeat(b'a');
        let mut lines = Lines::new(endless);
        assert!(lines.line(256).await.is_err());
        assert!(lines.buffer.len() <= READ_BYTES + 256);
    }
}
