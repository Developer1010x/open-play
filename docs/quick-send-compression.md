# Quick Send compression: design note (B15)

Owner: @Developer1010x. Author: @Developer1010x.

This was the B15 card from `local-docs/OpenPlay-OpenPresser-Job-Cards.md`,
the wire change and the threat model. B16 has built it, and this note now
says what the code does. It was grounded in open-presser at `4465283` and
updated for format version 2 (open-presser PR #10, `c2d6327`). The build
pins `1b77d25` (section 10).

Tested in one process only, including over a real data channel. No file has
gone compressed between two machines, and nothing about speed or ratio has
been measured: the stop rule (section 6) and the default (section 9) are
still proposals for B18.

Two runs between two machines are on record, both on 31 December 2026, a
Mac sending a 67 MB file of one repeated line and 20 MiB of random bytes to
a Linux laptop with the setting on. In the first the laptop's receiver was a
build from before compression existed, so the files went plain, as designed
for an older peer: equal SHA-256, 97.6 MB on the Mac's network interface
against 96.6 MB with the setting off. In the second the receiver was built
from the same tree as the sender: both ends logged `compression_agreed=true`,
both files arrived with equal SHA-256 and no `.part` file, and the time from
Accept to saved was 46 s against 84 s plain. Bytes on the wire were not
measured in that run (a cast was using the same interface), so the ratio
between two machines is still not on record. Both ends log the agreement
(`compression_offered` and `compression_agreed` on the sender,
`compression_agreed` on the receiver), and
`quick_send_probe --compress` repeats the run.

The Android app does not have this (B17).

## 1. Negotiation

`Frame::decode` (`quick_send/frame.rs`) returns `FrameError::Version`
for any `v` other than 1, and an unknown type byte closes the channel.
`FRAME_VERSION` therefore stays 1, and `PROTOCOL_VERSION` is not raised
because negotiation stays inside the `files` channel.

The sender adds an optional field to `offer_part` with `seq = 0`:

```json
{ "t": "offer_part", "seq": 0, ..., "z": ["ppmo2"] }
```

The receiver answers in `accept`, only if the sender offered a name it reads:

```json
{ "t": "accept", "z": "ppmo2" }
```

`"z"` is left out when either side does not want compression, so those frames
are byte for byte as before. `"ppmo2"` names the packed block of PPMO format
version 2; `"ppmo1"` was never shipped and is not read. A `z` in any later
`offer_part` is ignored. An unoffered choice in `accept` closes the channel. A
`0x03` frame when `"z"` was not agreed also closes it.

Kotlin ignores unknown JSON keys (`android/.../files/Frames.kt readControl`),
so an older Android receiver sees the `"z"` as nothing and finishes plain.

## 2. Wire format: frame `0x03`

Every integer is little-endian, as everywhere else on the wire.

The first data-channel message of a block:

| Bytes | Field | What |
|------:|---|---|
| 1 | type | `0x03` |
| 1 | kind | `1` = packed block (`openpresser::BlockKind::Packed.byte()`). Any other value closes the channel |
| 4 | `plain_len` (u32) | 1..=65536, the `expected_len` the decoder is given |
| 4 | `packed_len` (u32) | strictly less than `plain_len`, the number of compressed bytes that follow |
| up to 16374 | payload | the first fragment of the compressed bytes |

Continuations are each `0x03 | payload` (up to 16383 payload bytes) with
no repeated header. The `files` data channel is ordered, so order alone
pairs continuations with their opening frame.

**How openpresser's bytes map onto this.** `Encoder::compress_block(plain,
&mut out)` returns a `BlockKind` and leaves only the block body in `out`: no
kind byte and no length. For `Packed` the body is two code tables and the bit
stream of format version 2. That body, whole and unchanged, is the payload of
the `0x03` frames; its length is `packed_len`, `plain.len()` is `plain_len`,
and `BlockKind::Packed.byte()` is `kind`. The receiver gives the joined
payload to `Decoder::decompress_block(BlockKind::Packed, payload, plain_len,
&mut out)`. A `Stored` block (the plain bytes) is never put in a `0x03` frame:
it goes as ordinary `0x02` frames, so `kind = 0` is refused.

**Invariants a frame must satisfy, else `FrameError::BadBlock` and the channel
closes:**

- `kind = 1` and `0 < packed_len < plain_len ≤ min(65536, bytes still owed for
  the current file)`.
- The first frame carries exactly `min(packed_len, 16374)` payload bytes and
  each further one exactly `min(bytes still missing, 16383)`, so a block never
  takes more than five frames.
- A `0x02` data frame or `file_end` while a block is pending closes the
  channel. `cancel` is still accepted.

`Frame::decode` itself still reads `0x03` as an unknown type, which is what it
is to an end that did not agree. `quick_send/block.rs` reads it, only after
compression was agreed.

The 32-bit widths carry the full range of `plain_len` and `packed_len` with
room to spare; a 16-bit field could not hold 65 536.

## 3. Encoder and decoder calls

One `openpresser::Encoder::new(32)` per transfer at the sender and one
`openpresser::Decoder` per accepted transfer at the receiver, each reused from
block to block. Only items re-exported at the crate root are used
(`Encoder`, `Decoder`, `BlockKind`). The archive functions are not used: this
channel does its own containerisation.

`decompress_block` leaves exactly `expected_len` bytes or returns an error. On
error the receiver sends `fail` with `bad_compressed_block`, removes the
`.part` file and drops the decoder. The `plain_len` cap is open-play's check
on the block header (section 2).

## 4. Accounting

`ack`, `WINDOW_BYTES`, `Limits`, the stall timer, progress, and the
SHA-256 (`quick_send/transfer.rs:409-425`) count **plain** bytes, never
packed bytes. This is the existing invariant; it does not change.

- `QuickSend::chunk` still fails on more bytes than the current file
  announces, before counting or hashing. A restored block goes through it.
- The sender starts a block only when the whole `plain_len` fits the current
  window, and adds `plain_len` to `sent` when the block's frames are queued.
- The stall timer advances only when plain bytes reach `chunk`, so frames of
  an unfinished block do not move it.

`QuickSend::bytes_owed_for_current_file(id)` in `transfer.rs` gives the
receiver the bound for `plain_len`.

## 5. Pipeline placement

**Send side.** Compression does not run on the task that pumps the channel.
`Sender::next_frame` reads up to 64 KiB, then returns nothing until the block
is back: the app takes it with `Sender::take_block`, runs `BlockJob::compress`
in `tokio::task::spawn_blocking`, and gives the result to
`Sender::block_ready` (`casting/openplay/files.rs`). The job carries the
encoder, so there is one job at a time and block order is kept. The job
handle belongs to the running transfer and is dropped with it, so a result
never reaches another transfer; `block_ready` after Cancel does nothing.
Reading the file stays where it was.

Cancel does not wait for the job or for the receiver. `FileSender::step`
takes it at the next round of the session loop (250 ms at most), sends
`cancel` once if the channel takes it, closes the channel and goes back to
idle, all without an `await`. A block being compressed at that moment cannot
be stopped half way: it runs to its end on the blocking thread and its result
is dropped with the handle. One 64 KiB block took at most 19 ms in a debug
build and 9 ms in a release build on one Mac (six kinds of input, 31 December
2026); this is a measurement, not a limit openpresser promises.

**Receive side.** A block is restored inline, in the receive task's existing
`block_in_place` (`net/files.rs`). `0x03` is treated like `0x02` there, so
grants are not copied again for each frame. No task or thread is started for
a block, so a `cancel` frame or the close of the channel is read after the
block in hand and ends the transfer as it does a plain one: the half file is
removed and the slot is free (`Receiver::abandon`).

## 6. Stop-compressing rule

The sender skips the compressor for a file when its first blocks do not
shrink.

- A block goes packed only if `packed_len ≤ 95% of plain_len`. Otherwise its
  original bytes go as `0x02` frames.
- If none of the first 4 blocks of a file shrank that much, the rest of the
  file goes as `0x02` without trying. One block that did keeps the file
  compressing to its end.

Both constants (0.95 and 4) are proposals for B18 to tune. Four blocks is
256 KiB, long enough to see past a short unrepresentative header on most
files. The 0.95 threshold covers the ~1.2% Huffman-table overhead plus
a small allowance.

Per-file skip is probe-only. No extension list: names can mislead
(`report.pdf` that is really HTML, `.bin` that is really text).

## 7. STRIDE

Every threat is from a sender that has already passed Allow and the code
(`openplay-receiver/src/net/gate.rs`) but is otherwise untrusted.

### Spoofing

The 6-digit code and the pinned certificate (`crates/core/openplay-crypto`)
cover it. No new surface.

### Tampering

- **Right SHA-256, wrong bytes.** Not possible: the hash is computed on
  the bytes written to `.part`, and those are the decoder's output.
  The sender chooses both the hash and the content, so a malicious sender
  is bound by neither, but `QuickSend::chunk` still fails on an overrun.
- **False `plain_len`.** The header check in section 2 rejects a value out
  of range before the decoder is called. A value inside the range that does
  not match the block fails the decoder.
- **False `packed_len`.** The overshoot or short-fragment rules in
  section 2 reject it.

### Repudiation

Out of scope; file sharing is not a legal channel.

### Information disclosure

- `FrameError`, `ReceiveError`, `FailReason` carry no input bytes. The new
  `FrameError::BadBlock` and `FailCode::BadCompressedBlock` are fieldless.
- openpresser's errors carry no input, and the receiver drops them: only the
  fixed `FailCode` goes on.
- `Debug` of `BlockJob` and `PackedBlock` prints a length only.

### Denial of service (the main category)

- **Decompression bomb.** `plain_len` is capped at 65 536 and at the bytes
  still owed before the decoder sees anything, and the decoder stops at
  `expected_len`.
- **One pending block per receiver.** `0x03` is read only with a file open.
  The reassembly buffer (at most `packed_len`) belongs to the open file and is
  freed with it; the decoder and its output buffer are dropped when the
  transfer is over.
- **Slow block (CPU).** The 64 KiB cap bounds the work of one decode. A
  synchronous decode cannot be timed out, so no new timeout is added.
- **Block that never completes.** The 60-second stall timer advances only on
  plain bytes.
- **1 MiB unread queue** (`data_channel.rs`) counts wire bytes. A packed
  block is at most 95% of its plain bytes and headers are 10 bytes, so an
  honest sender stays under the same bound as before.
- **Grants copied per frame.** `net/files.rs` treats `0x03` like `0x02`.
- **Decoder panic poisons the transfers mutex.** The decode runs under that
  lock. open-presser fuzzes its decoders for panics and no input is known to
  cause one; all the same the call is inside `catch_unwind`
  (`Unpacker::restore` in `quick_send/receive.rs`), and a panic ends the
  transfer with `FailCode::BadCompressedBlock` like any block that cannot be
  restored.

### Elevation of privilege

- Path traversal. `dest.rs` sanitises names at `offer` time
  (`quick_send/transfer.rs:305-313`), before any decode. A compressed
  block supplies only the bytes for an already-open temp file
  (`receive.rs:351`), so it cannot choose a path.
- `0x03` before `accept.z` was agreed. Closes the channel.

## 8. Backward compatibility

| Sender → receiver | Result |
|---|---|
| new → new, setting on | `z: "ppmo2"` agreed, compressed where it shrinks, finishes |
| new → old | `z` ignored by the old end, compression never agreed, plain, finishes |
| old → new | no `z` in `offer_part`, new end sees nothing, plain, finishes |
| old → old | unchanged |

Tested in process (`tests/quick_send_compression.rs`); an old receiver is
stood in for by taking `z` out of the offer, which is what it reads. No run
against an older build is recorded. A two-machine pass is B18.

## 9. Owner decisions (recommendations)

- **Default state of the setting.** The sender's "Compress files while
  sending" (`compress_files` in `config.toml`) is OFF until B18 measures it. On a fast
  LAN the compressor may spend more time than the wire saves; off is the
  defensive default. B18 flips it to ON only if the numbers back it up.
- **Per-file skip rule.** Probe only (section 5). No extension list.
- **Reach casts.** Opt into the same setting. The relay carries bytes
  it cannot read, so it does not care about the frame type. B18 measures
  it separately; long round-trip times may shift the stop threshold.

## 10. Dependency and tool changes

- Root `Cargo.toml`: `openpresser`, from git at
  `1b77d25d9a0912ba89dbc47631a7b337f1fe6158`, with `default-features = false`
  (no rayon). B14 (crates.io) replaces the git source with a version.
- Only `openplay-abilities` depends on it.
- `deny.toml` allows that git source until then.
- `FRAME_VERSION` and `PROTOCOL_VERSION` are unchanged.

## 11. Tests

- `openplay-abilities/tests/quick_send_compression.rs`: hostile blocks, the
  header limits, `0x03` unasked, the stop rule, old and new ends, Cancel, a
  block that finishes compressing after Cancel, and the channel closing
  during a block.
- `quick_send/receive.rs`: a decoder that panics (made to by the test).
- `quick_send/block.rs`: the pinned compressor, built as this crate builds
  it, turns a full block of one repeated line into one small frame.
- `openplay-pipeline/tests/quick_send_loopback.rs`: a folder that compresses
  and a folder of random bytes over a real data channel, SHA-256 equal.
- `openplay-sender` (`casting/openplay/files.rs`): the app's sending side with
  the setting on, and Cancel while a block is being compressed. Also Cancel
  in the middle of a file, compressed and plain, with a receiver that answers
  and with one that has gone silent: over within a second, one `cancel`,
  nothing after it, no half file at the receiver. And a 6.7 MB file of one
  repeated line takes under a fifth of its size on a real data channel.
- `openplay-receiver` (`net/tests.rs`): the app's receiving side agrees to
  compression when it is offered, and saves that file whole from under a
  fifth of its size.
- `fixtures/links/files_blocks.json`: vectors for B17.

Not covered: two machines (B18), Android (B17), exact pixels and sound
(B19 to B22).

## 12. Settled in B16, and still open

- A block that cannot be restored ends the transfer with
  `FailCode::BadCompressedBlock`. A frame that breaks section 2 closes the
  channel, like any other frame that cannot be read.
- One block per compressor call, no compression across blocks.
- Open: benchmarks for the stop rule (B18). `openpresser`'s API may be
  narrowed before release.

## 13. Why PPMO is not used for audio or video

Per the job cards and confirmed by the research pass before this note:

- H.264 and Opus packets are near-entropy; PPMO's 4-byte-minimum LZ77
  matches in a 32 KiB window land ~1 in 130 000 positions on such data,
  and the Huffman table overhead (~1.2% per block) makes the output
  **larger** on average. An Opus packet (~160 B) is smaller than one
  block's Huffman table.
- The WebRTC path has no app-level NAL stream
  (`openplay-pipeline/src/sender_pipeline.rs`: encoder → `rtph264pay`
  → `webrtcbin`), so interposing PPMO would require a custom RTP
  payload and a matching receiver, to no end.
- The honest paths — exact pixels (B19–B21) and exact sound (B22) — are
  separate designs. The tile codec of B19 uses PPMO as **one** branch
  (the Predicted tile); exact sound does not use PPMO at all. Those
  cards are outside the scope of B15.

## References

- `local-docs/OpenPlay-OpenPresser-Job-Cards.md` cards B15 and B16.
- `crates/abilities/openplay-abilities/src/quick_send/{frame,send,receive,transfer}.rs`.
- `crates/apps/openplay-receiver/src/net/files.rs`.
- `crates/media/openplay-pipeline/src/data_channel.rs`.
- Open-presser at `1b77d25`: `crates/openpresser/src/{lib,codec}.rs`,
  `docs/FUZZING.md`.
