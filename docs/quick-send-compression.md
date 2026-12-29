# Quick Send compression: design note (B15)

Owner: @Developer1010x. Author: @Developer1010x.

This is the B15 card from `local-docs/OpenPlay-OpenPresser-Job-Cards.md`:
the wire change and the threat model before B16 writes code. Grounded in
`crates/abilities/openplay-abilities/src/quick_send/`,
`crates/apps/openplay-receiver/src/net/files.rs`,
`crates/media/openplay-pipeline/src/data_channel.rs`, and
`crates/openpresser/src/{lib,decompress,block,huffman}.rs` at open-presser
`4465283` (PR #4 tidy, PR #5 CI, PR #6 fuzz, PR #7 publish-prep in flight).

Nothing in this note has been built, run or measured. The numbers for the
stop-rule (section 5) and the default (section 9) are proposals for B18
to confirm or correct.

**Not changed by this note.** Nothing in `quick_send/`, `openplay-sender/`
or `openplay-receiver/` ships in this PR. B16 writes the code.

## 1. Negotiation

`Frame::decode` (`quick_send/frame.rs:104-123`) returns `FrameError::Version`
for any `v` other than 1, and an unknown type byte closes the channel.
`FRAME_VERSION` therefore stays 1, and `PROTOCOL_VERSION` is not raised
because negotiation stays inside the `files` channel.

The sender adds an optional field to `offer_part` with `seq = 0`:

```json
{ "t": "offer_part", "seq": 0, ..., "z": ["ppmo1"] }
```

The receiver echoes a choice in `accept` only if the sender offered one:

```json
{ "t": "accept", ..., "z": "ppmo1" }
```

`"z"` is omitted when either side does not want compression. The name
`"ppmo1"` pins the current PPMO block format (`crates/openpresser/src/format.rs`,
`VERSION = 1`); a future format change goes out as `"ppmo2"`, sent alongside
`"ppmo1"` until every side understands the new one. An unoffered choice
closes the channel. A `0x03` frame when `"z"` was not agreed also closes it.

Kotlin ignores unknown JSON keys (`android/.../files/Frames.kt readControl`),
so an older Android receiver sees the `"z"` and the new fields as nothing,
and finishes the transfer plain. That resolves the "whether the Kotlin
`Frames.kt` ignores unknown JSON keys" UNKNOWN from the job cards.

## 2. Wire format: frame `0x03`

Every integer is little-endian, as everywhere else on the wire.

The first data-channel message of a block:

| Bytes | Field | What |
|------:|---|---|
| 1 | type | `0x03` |
| 1 | kind | `1` = PPMO block. Any other value closes the channel |
| 4 | `plain_len` (u32) | 1..=65536, the length `decompress_block` is called with |
| 4 | `packed_len` (u32) | strictly less than `plain_len`, the number of compressed bytes that follow |
| up to 16374 | payload | the first fragment of the compressed bytes |

Continuations are each `0x03 | payload` (up to 16383 payload bytes) with
no repeated header. The `files` data channel is ordered, so order alone
pairs continuations with their opening frame.

**Invariants a fragment must satisfy, else `FrameError::BadBlock`:**

- `packed_len < plain_len ≤ min(65536, bytes still owed for the current file)`.
- Every non-final fragment is full (16384 bytes), so at most
  `ceil((16 + packed_len) / 16384) ≤ 5` fragments make one block.
- A `0x02` data frame or `file_end` control frame while a block is pending
  closes the channel. `cancel` is still accepted.
- The full `packed_len` bytes arrive before `file_end`.

The 32-bit widths carry the full range of `plain_len` and `packed_len` with
room to spare; a 16-bit field could not hold 65 536.

## 3. Decoder call

Use `openpresser::block::decompress_block(packed, plain_len) -> Result<Vec<u8>, EngineError>`,
one call per block. The archive-level API (`decompress_with_limits`) parses
the PPMO file header and directory, which Quick Send does not use: this
channel manages its own containerisation.

`decompress_block` returns a `Vec<u8>` of exactly `plain_len` bytes or
`Err(EngineError::...)`. On error the receiver ends the transfer with a
fixed `FailCode`, removes the `.part` file (`quick_send/transfer.rs` 
existing path), and closes nothing else.

**There is no `max_out` argument.** The `plain_len` cap is the open-play
check at the fragment header (section 2), not an open-presser argument.
Each `0x03` block decodes into a buffer bounded by 65 536 bytes; one block
is in flight per receiver, so the memory a crafted block can hold is
bounded by that size.

## 4. Accounting

`ack`, `WINDOW_BYTES`, `Limits`, the stall timer, progress, and the
SHA-256 (`quick_send/transfer.rs:409-425`) count **plain** bytes, never
packed bytes. This is the existing invariant; it does not change.

- `Sender::chunk` continues to fail on more bytes than the current file
  announces, before counting or hashing (`QuickSend::chunk`, preserved).
- The sender starts a block only when the whole `plain_len` fits the
  current window; it adds `plain_len` to `sent` when the block is queued.
- The stall timer advances only on a plain byte reaching `chunk`, not
  on each `0x03` fragment. See section 6 (the DoS mitigation for the
  slow-block attack and the `files.rs:637` fix).

A new `QuickSend::bytes_owed_for_current_file()` accessor is needed on
`transfer.rs` so the receiver can validate `plain_len` before calling
the decoder. Keeps the accounting one-sided (the receiver reads, the
sender writes) and avoids leaking `OpenFile` internals.

## 5. Pipeline placement

**Send side.** Compression must not run on the task that pumps the data
channel. In `openplay-sender/src/casting/openplay/files.rs:137-148`:

- `Sender` builds a 64 KiB plain block from its current file.
- The app hands the block to `tokio::task::spawn_blocking` with a copy of
  `CompressOptions`.
- When the blocking job returns, the result goes back through a new
  `FileEvent::CompressedBlock { plain_len, packed }` variant.
- One job in flight at a time, so frame order is preserved by `Sender`
  itself. On a `cancel` for the current file, drop the pending job's
  result rather than cancelling the thread (the compressor is short).

Why `spawn_blocking` instead of a dedicated thread: tokio already handles
wake-up and shutdown, and PPMO is CPU-bound for well under a second per
block on the usual hardware. A dedicated thread adds the shutdown dance
with no benefit at this scale. B13 may revisit.

**Receive side.** Decode inline in the receive task's existing
`block_in_place` (`openplay-receiver/src/net/files.rs:629-646`). A
dedicated decode thread would add ordering complications with `file_end`
and `ack`. One block per receiver is small enough that the block-in-place
window stays short.

Treat `0x03` like `DATA_FRAME` at `openplay-receiver/src/net/files.rs:637`
so grants are **not** re-cloned per fragment under the session lock. That
clone is one of the DoS fixes (section 6).

## 6. Stop-compressing rule

The sender skips the compressor for a file when early blocks show it
does not shrink.

- Compute `ratio = packed_len / plain_len` for each block of a file.
- Send the block packed only if `ratio ≤ 0.95`. Otherwise send it as
  plain `0x02` frames of its original bytes — the block has already been
  made, so this is a header choice, not wasted work.
- If the **first 4 blocks** of a file all have `ratio > 0.95`, mark the
  file "do not compress" and send the rest of it as plain `0x02`.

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
- **False `plain_len`.** The fragment header check in section 2
  (`packed_len < plain_len ≤ min(65536, owed)`) rejects it before the
  decoder is called. A `plain_len` inside the range that still does not
  match the compressed content fails `decompress_block` with
  `EngineError::LengthMismatch`.
- **False `packed_len`.** The overshoot or short-fragment rules in
  section 2 reject it.

### Repudiation

Out of scope; file sharing is not a legal channel.

### Information disclosure

- `FrameError`, `ReceiveError`, `FailReason` carry no input bytes
  (`frame.rs`). The new `FrameError::BadBlock` variant and any new
  `FailCode` are fieldless.
- `EngineError` variants that can come back from `decompress_block`
  carry no input (`crates/openpresser/src/lib.rs:50-115`). `Io` carries
  a source, but in-memory decoding never produces it.
- `Debug` on `quick_send/frame.rs Frame::Compressed` and on the
  receiver's reassembly buffer prints lengths only, matching the
  existing `Frame::Data` pattern (`frame.rs:69-76`).

### Denial of service (the main category)

- **Decompression bomb.** `decompress_block` checks tokens before
  allocating output (`openpresser/src/lz.rs:162-192`). Plus the fragment
  header's 65 536 cap on `plain_len` — the maximum output bytes per block.
  With one pending block per receiver (next item), the memory a block
  can hold is bounded by that number plus the decoder's own token list
  (several times the block size while decoding; freed when the block
  returns).
- **One pending `0x03` block per receiver.** The receiver accepts a
  `0x03` only when a file is currently open. `QuickSend` holds one slot
  (`quick_send/transfer.rs:286`). So one reassembly buffer and one in-
  flight decode, never both at the same time for the same receiver.
  Freed in `abandon` (`transfer.rs`) and when the block completes.
- **Slow block (CPU exhaustion).** The 64 KiB plain cap and the 32,768-
  entry Huffman table both bound worst-case decode work; B11 fuzzed each
  target 1 hour with no timeout hit at the 10-second libFuzzer cap
  (`crates/openpresser/docs/FUZZING.md`). A soft `tokio::time::timeout`
  cannot interrupt a synchronous decode, so no new timeout is added.
  B12 may reuse decoder scratch space to further bound it.
- **Block that never completes.** The 60-second stall timer
  (`crates/media/openplay-pipeline/src/data_channel.rs:86-104`, read by
  `rules.tick`) advances only when a plain byte reaches `chunk`, not on
  a `0x03` fragment. A stream of `0x03` fragments that never form a
  complete block hits the timer and ends the transfer.
- **Half-block memory.** One reassembly buffer per receiver,
  capped at the first-fragment header's `packed_len` plus the open-presser
  frame constant (`<64 KiB` in all), held inside `OpenFile` so `abandon`
  (`transfer.rs`) frees it on cancel.
- **1 MiB unread queue** (`data_channel.rs:88-101`) counts wire bytes
  per message and releases them on read, not the reassembly buffer or
  the decoded output. A fast hostile sender exceeds it and the channel
  closes. An honest sender stays under it because the 512 KiB plain
  window plus the "packed is always smaller than plain" rule keeps wire
  bytes below plain bytes.
- **Many concurrent transfers.** `QuickSend` holds one slot; the
  receiver accepts a `0x03` only with a file open. Not a new attack
  surface.
- **Grants cloned per fragment.** Each non-`0x02` frame in
  `openplay-receiver/src/net/files.rs:637` refreshes grants under the
  session mutex. For `0x03` fragments that would clone grants up to 5×
  per block. Fix: treat `0x03` like `DATA_FRAME` in that match.
- **Decoder panic poisons the transfers mutex.** If `decompress_block`
  ever panics while the transfers mutex is held
  (`openplay-receiver/src/net/files.rs:640, 752`), the mutex is poisoned
  for later transfers. Mitigation: open-presser B11 is merged
  (4465283) — fuzzing found no panic reachable from `decompress*` across
  5 targets × 1 hour × 37M executions. Static read of the library sees
  no `unwrap/expect/panic` reachable from `decompress_block`. Open-play
  does not need a `catch_unwind` on the decode call.

### Elevation of privilege

- Path traversal. `dest.rs` sanitises names at `offer` time
  (`quick_send/transfer.rs:305-313`), before any decode. A compressed
  block supplies only the bytes for an already-open temp file
  (`receive.rs:351`), so it cannot choose a path.
- `0x03` before `accept.z` was agreed. Closes the channel.

## 8. Backward compatibility

| Sender → receiver | Result |
|---|---|
| new → new | `z: "ppmo1"` agreed, compressed where it shrinks, finishes |
| new → old | `z` ignored by the old end, compression never agreed, plain, finishes |
| old → new | no `z` in `offer_part`, new end sees nothing, plain, finishes |
| old → old | unchanged |

Testable with in-process `quick_send/channel.rs` by holding one side's
feature flag off, plus one real two-machine pass in B18.

## 9. Owner decisions (recommendations)

- **Default state of the setting.** OFF until B18 measures it. On a fast
  LAN the compressor may spend more time than the wire saves; off is the
  defensive default. B18 flips it to ON only if the numbers back it up.
- **Per-file skip rule.** Probe only (section 5). No extension list.
- **Reach casts.** Opt into the same setting. The relay carries bytes
  it cannot read, so it does not care about the frame type. B18 measures
  it separately; long round-trip times may shift the stop threshold.

## 10. Dependency and tool changes

- Root `Cargo.toml` `[workspace.dependencies]`:
  `openpresser = { git = "https://github.com/Developer1010x/open-presser", rev = "<resolved in B16>", default-features = false }`.
  `default-features = false` drops the `parallel` feature's rayon pull;
  the receive path does not need it. B14 (crates.io publish) will swap
  the git dep for a version pin.
- `crates/abilities/openplay-abilities/Cargo.toml` gains
  `openpresser = { workspace = true }`. No other crate takes the
  dependency.
- `deny.toml` needs an entry for the git source until B14 lands. Add it
  in B16 alongside the dep, remove it when the crate publishes.
- No `PROTOCOL_VERSION` change (section 1).

## 11. Test plan (for B16)

Property and in-process:

- A block that claims 64 KiB and decodes to more.
- Random bytes as a block.
- A block cut short.
- A block spread over too many data-channel messages (> 5 fragments).
- A `0x03` frame when `accept.z` was not set (closes the channel).
- A `0x03` fragment while a `0x02` is in flight on the same file
  (closes the channel).
- `plain_len = 0`, `plain_len > owed`, `packed_len >= plain_len`.
- `qs/frame.rs:407` currently asserts `0x03 → FrameError::UnknownType`;
  update to the new variant.

Interop:

- New sender → old receiver (and reverse), both finish plain.
- Old sender → old receiver, unchanged.

Over the real data channel
(`crates/media/openplay-pipeline/tests/quick_send_loopback.rs`):

- A compressible folder; SHA-256 equal at the end.
- A folder of random bytes; SHA-256 equal; no block ever sent with
  `0x03` because the stop rule triggered on all of them.

Not in B16:

- Two-machine measurement (B18).
- Android (B17).
- Exact pixels / exact sound (B19–B22, a different design).

## 12. Open questions for B16

- The `FailCode` for a bad `0x03`. Older senders would read any new
  variant as `Other`. Proposal: one new variant, named
  `FailCode::BadCompressedBlock`, mapped to `Other` on an old sender by
  the existing fallback (`quick_send/frame.rs`).
- Whether to compress across the file's own block boundary (currently
  per-64-KiB-block, one block per compressor call). Proposal: no, the
  frame design is one block one frame; an additional layer is a
  separate card.
- Benchmarks for the stop rule (B18).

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
- Open-presser at `4465283`: `crates/openpresser/src/{lib,decompress,block,huffman,lz}.rs`,
  `docs/FUZZING.md`.
