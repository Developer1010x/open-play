//! Compressed blocks on the `files` channel: frame type `0x03`
//! (`docs/quick-send-compression.md`), used only when both ends agreed on
//! [`COMPRESSION_NAME`] in `offer_part` and `accept`.
//!
//! A block is at most [`BLOCK_BYTES`] of one file, packed by openpresser's
//! version 2 block coder. Its first frame is
//! `0x03 | kind | plain_len u32 | packed_len u32 | packed bytes`, and each
//! further frame is `0x03 | packed bytes`, both numbers little-endian. Every
//! frame but the last is full. A block that does not shrink is never sent this
//! way: its bytes go as ordinary `0x02` frames.
//!
//! [`Frame::decode`](super::Frame::decode) does not read `0x03`: to an end
//! that did not agree to compression it is an unknown frame type. No `Debug`
//! output here shows a byte of a file.

use openpresser::{BlockKind, Encoder};

use super::frame::{Frame, FrameError, MAX_DATA_BYTES, MAX_FRAME_BYTES};

/// The name the compressed format goes by in `offer_part` and `accept`.
pub const COMPRESSION_NAME: &str = "ppmo2";

/// The first byte of a frame that holds part of a compressed block.
pub const BLOCK_FRAME_TYPE: u8 = 0x03;

/// Most file bytes in one compressed block.
pub const BLOCK_BYTES: usize = 64 * 1024;

/// The only block kind on the wire: openpresser's `BlockKind::Packed`.
const KIND_PACKED: u8 = BlockKind::Packed.byte();

/// Type, kind, `plain_len` and `packed_len`.
const HEADER_BYTES: usize = 10;

/// Most packed bytes in the first frame of a block.
const FIRST_PAYLOAD: usize = MAX_FRAME_BYTES - HEADER_BYTES;

/// Most packed bytes in each further frame.
const MORE_PAYLOAD: usize = MAX_FRAME_BYTES - 1;

/// The longest hash chain openpresser searches, its own default.
const SEARCH_DEPTH: usize = 32;

/// A block is sent packed only if it is at most 95% of its plain length.
const WORTH: (usize, usize) = (19, 20);

/// The memory one sender compresses with, moved to the job and back.
pub(super) struct Work {
    encoder: Encoder,
    /// The file bytes of the block in hand.
    pub(super) plain: Vec<u8>,
    packed: Vec<u8>,
}

impl Work {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self {
            encoder: Encoder::new(SEARCH_DEPTH),
            plain: Vec::new(),
            packed: Vec::new(),
        })
    }
}

/// A block waiting to be compressed. Run [`BlockJob::compress`] away from the
/// task that carries the channel, and give the result to
/// [`Sender::block_ready`](super::Sender::block_ready).
pub struct BlockJob(pub(super) Box<Work>);

// By hand: the job holds file bytes.
impl std::fmt::Debug for BlockJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlockJob({} bytes)", self.0.plain.len())
    }
}

impl BlockJob {
    /// Compresses the block. CPU work only.
    pub fn compress(self) -> PackedBlock {
        let mut work = self.0;
        let kind = work.encoder.compress_block(&work.plain, &mut work.packed);
        PackedBlock { work, kind }
    }
}

/// The result of a [`BlockJob`].
pub struct PackedBlock {
    pub(super) work: Box<Work>,
    kind: BlockKind,
}

impl std::fmt::Debug for PackedBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PackedBlock({} bytes)", self.work.plain.len())
    }
}

impl PackedBlock {
    /// The frames to send for this block, and whether it shrank enough to go
    /// as `0x03`. If not, they are plain data frames of the same bytes.
    pub(super) fn frames(&self) -> (Vec<Vec<u8>>, bool) {
        let (plain, packed) = (&self.work.plain, &self.work.packed);
        let shrank =
            self.kind == BlockKind::Packed && packed.len() * WORTH.1 <= plain.len() * WORTH.0;
        let frames = if shrank {
            block_frames(plain.len(), packed)
        } else {
            plain
                .chunks(MAX_DATA_BYTES)
                // 1 to MAX_DATA_BYTES bytes always encode.
                .filter_map(|chunk| Frame::Data(chunk).encode().ok())
                .collect()
        };
        (frames, shrank)
    }
}

/// `packed`, which restores to `plain_len` bytes, as `0x03` frames.
fn block_frames(plain_len: usize, packed: &[u8]) -> Vec<Vec<u8>> {
    let (first, rest) = packed.split_at(packed.len().min(FIRST_PAYLOAD));
    let mut head = vec![BLOCK_FRAME_TYPE, KIND_PACKED];
    // Both are at most BLOCK_BYTES.
    head.extend_from_slice(&(plain_len as u32).to_le_bytes());
    head.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    head.extend_from_slice(first);
    let more = rest.chunks(MORE_PAYLOAD).map(|chunk| {
        let mut frame = vec![BLOCK_FRAME_TYPE];
        frame.extend_from_slice(chunk);
        frame
    });
    std::iter::once(head).chain(more).collect()
}

/// One block being put together at the receiver. It never holds more than
/// [`BLOCK_BYTES`].
#[derive(Default)]
pub(super) struct Assembly {
    packed: Vec<u8>,
    /// `plain_len` and `packed_len` of the block that has started.
    pending: Option<(usize, usize)>,
}

impl Assembly {
    /// True while a block has started and not all of it is here.
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Takes one `0x03` frame. `owed` is how many bytes the current file
    /// still lacks. Returns the block's plain length and packed bytes once it
    /// is whole.
    pub(super) fn push(
        &mut self,
        message: &[u8],
        owed: u64,
    ) -> Result<Option<(usize, &[u8])>, FrameError> {
        if message.len() > MAX_FRAME_BYTES || message.first() != Some(&BLOCK_FRAME_TYPE) {
            return Err(FrameError::BadBlock);
        }
        let (plain_len, packed_len, payload) = match self.pending {
            Some((plain_len, packed_len)) => (plain_len, packed_len, &message[1..]),
            None => {
                let Some(&[_, kind, a, b, c, d, e, f, g, h]) = message.get(..HEADER_BYTES) else {
                    return Err(FrameError::BadBlock);
                };
                let plain_len = u32::from_le_bytes([a, b, c, d]) as usize;
                let packed_len = u32::from_le_bytes([e, f, g, h]) as usize;
                // packed_len < plain_len <= min(BLOCK_BYTES, owed).
                if kind != KIND_PACKED
                    || plain_len > BLOCK_BYTES
                    || plain_len as u64 > owed
                    || packed_len == 0
                    || packed_len >= plain_len
                {
                    return Err(FrameError::BadBlock);
                }
                self.packed.clear();
                self.packed.reserve_exact(packed_len);
                (plain_len, packed_len, &message[HEADER_BYTES..])
            }
        };
        // Exactly full, or exactly the rest: this bounds how many frames one
        // block can take.
        let room = if self.pending.is_some() {
            MORE_PAYLOAD
        } else {
            FIRST_PAYLOAD
        };
        if payload.len() != (packed_len - self.packed.len()).min(room) {
            return Err(FrameError::BadBlock);
        }
        self.packed.extend_from_slice(payload);
        if self.packed.len() < packed_len {
            self.pending = Some((plain_len, packed_len));
            return Ok(None);
        }
        self.pending = None;
        Ok(Some((plain_len, &self.packed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pinned compressor, built as this crate builds it, on what it is
    /// for: a full block of one repeated line goes out as one small frame.
    #[test]
    fn a_block_of_repeated_text_shrinks_to_one_small_frame() {
        let line = b"The quick brown fox jumps over the lazy dog, and again: 0123456789\n";
        let mut work = Work::new();
        work.plain = line.iter().copied().cycle().take(BLOCK_BYTES).collect();

        let (frames, shrank) = BlockJob(work).compress().frames();

        assert!(shrank);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0][0], BLOCK_FRAME_TYPE);
        assert!(frames[0].len() < BLOCK_BYTES / 100, "{}", frames[0].len());
    }
}
