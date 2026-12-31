# Live captions: design note

Status (23 December 2026): **not in any release build yet, see "Release decision" under section 12; the band now clears after 8 s without new words; the Android side is built (`android/core-captions` and the app's adapter and switch) and has never run with a speech recogniser, see "Android (#194)".** Earlier status: **the provider (see "The provider as built" below, 17 December 2026) is built behind the receiver and app feature `captions-whisper`, off by default; the rest of this paragraph describes slices 0 to 4 and still holds, except that with that feature the app now gives the window a real engine provider.** Slice 1 (engine trait, fake, model check, text core), slice 2 (the audio tap in `openplay-pipeline`), slice 3 (receiver wiring and overlay) and slice 4 (the "Download model" step, see "Slice 4 as built" in section 5) are built. Nothing else is.** Slice 3 is behind the receiver's `captions` Cargo feature, off by default, and **dormant even with it on: the app has no engine provider, so no Captions button or band is ever shown.** It is a runner thread per active stream (bounded drop-oldest queue, energy gate, watchdog, sanitised text, panic caught), a hub that keeps one active stream keyed by tile and clears it with the tile, and a toggle and band in the window (not offered in room mode, which is an open owner decision). Verified only with `FakeEngine`: unit tests, window tests that draw a frame, and an in-process GStreamer loopback through the real tap. Not verified: any real engine or model, any cast with captions between two machines, how the band and buttons look on a real screen or touch board, the untuned window, queue, gate and watchdog numbers. Slice 2 is tested only in-process (loopback on one machine): the callback gets about the expected 16 kHz mono samples, the valve is closed with no tap, and playback goes on with a slow tap. It is not wired to the receiver, has no UI, no engine behind it, and has not been tried between two machines or with real speech. Written 15 December 2026, for
issue #117 ("Live captions for the cast's sound (on-device). Whisper (tiny/base)
via whisper.cpp, on the device only, opt-in, model downloaded by the user.
Track A packages the model download. Backlog, not in the 14-27 Dec sprint.").
Flat file in `docs/`, like `docs/vnc-design.md`.

Grounding: `AGENTS.md` and `CLAUDE.md` read. Crate and model facts come from the
crates.io and Hugging Face APIs on 2026-12-15. That draft did not build whisper,
download a model, or run anything on audio; the slice 0 spike did, on
2026-12-16, and its measured results are in "Slice 0 findings" just below. Where
an older paragraph still says UNKNOWN and the findings answer it, the findings
win. Anything not checked is marked UNKNOWN.

## Slice 0 findings (measured 2026-12-16, one Linux machine)

Run by a build agent in a scratch worktree (#174 merged the engine behind the
`whisper` feature, not the timing harness). I have not repeated the runs.

- **Builds.** `whisper-rs` 0.16.0 and `whisper-rs-sys` 0.15.0 build on this
  machine with `LIBCLANG_PATH=/usr/lib/llvm-21/lib`, using the installed cmake,
  g++ and libclang-21, no `sudo`. There is no way to skip bindgen. Debug check
  1m49s, about 700 MB peak at `-j2`. `cargo +1.88.0 check` passes. The default
  build compiles no C++.
- **`cargo deny check`** with the feature in the tree: advisories, bans,
  licences and sources ok (summary line only; no `deny.toml` change). whisper.cpp
  is MIT (licence file in the vendored source) and whisper-rs is Unlicense.
- **Model pins** for `ggml-tiny.bin` and `ggml-base.bin`: size and SHA-256
  match the table in section 5. The `.en` and q5_1 files were not downloaded.
- **Speed** (release, 4 threads, one 11 s clip, idle machine; RTF is decode
  seconds per audio second). Whisper pads every call to 30 s, so a call costs
  about the same whatever the window: **tiny** about 1.6 s per call (RTF 0.8 on
  2 s, 0.32 on 5 s, 0.15 on 11 s); **base** about 4 s per call (RTF 2.0 on 2 s,
  0.9 to 1.0 on 5 s, 0.37 on 11 s). With 2 threads tiny was 0.97 on 2 s and 0.39
  on 5 s.
- **Phantom text is real.** On silence and generated noise both models invented
  text: tiny said "Thank you.", "the end." and once Chinese characters; base
  produced fluent made-up sentences on white noise. The energy gate before the
  engine is required, not optional. `no_speech_thold` was not tried.
- **Logging.** Without `whisper_rs::install_logging_hooks()` whisper.cpp wrote 33
  lines to stderr, including the model path (no decoded text seen in that run).
  With the hooks installed and neither `log_backend` nor `tracing_backend`
  enabled, stderr was empty. So the hooks must be installed.
- **Not tried:** macOS and Windows, real meeting audio or accents, speed while
  the receiver decodes video, running memory, q5_1 and `.en` models,
  `audio_ctx` (one clip, unstable, looped), a real cast.
- **Consequences for this note:** the default model is **tiny**; the window is
  **5 s with a 3 to 4 s hop**, not 2 s; the RTF watchdog threshold sits around
  0.7; base is not offered. The 0.5 acceptance bar in section 14 was not met by
  tiny at 2 s (0.8) and is met at 5 s (0.32) on this machine only.

## 1. Goal and non-goals

Goal: a person watching the receiver (a smart board, a PC) can switch on text
captions of the sound of a cast, with the speech recognised **on the receiver,
on its CPU, with nothing leaving the machine**.

Non-goals:
- No cloud recognition, no STUN-like "just this once" call out. No telemetry.
- No recording or transcript file, no copy to the clipboard, no sending the text
  to the sender or to anyone (see section 6).
- No translation, no speaker names, no languages beyond what the chosen model
  does. Not a wire feature.
- Not AirPlay or Miracast sound (video only for Miracast; AirPlay is not
  received by OpenPlay's own receiver yet, CLAUDE.md "Project status").
- Not a promise of accuracy. Whisper tiny and base make mistakes; the UI says
  "automatic captions, may be wrong".

## 2. Questioning the premise

1. **Is the receiver the right place?** Yes, and it is the only place that fits
   the facts. Audio is OpenPlay only, Opus, and captured on Linux only
   (CLAUDE.md "Audio is OpenPlay only"; `pulsesrc` on `@DEFAULT_MONITOR@` at
   `crates/media/openplay-pipeline/src/sender_pipeline.rs:427-428`). The
   receiver is the one place where every sender's decoded sound exists, whether
   the sender is Linux or (later) a browser. The sender already has the sound
   but captioning there would (a) put CPU load on the machine that is encoding
   the screen, (b) need the text sent to the receiver, which is a **wire
   change** (new `SignalingMessage` or a data channel, `PROTOCOL_VERSION` 2
   bump per CLAUDE.md), and (c) only work for senders that run the engine. The
   receiver option needs no wire change at all (section 7).
2. **Does the problem dissolve?** Partly. Most receivers (smart boards, PCs
   running the receiver) already show a video tile; a hearing-impaired viewer
   may be helped just as well by the OS's own live-caption feature where one
   exists. That is not available on the Linux desktops OpenPlay targets
   first, and not under our control, so it does not dissolve the request, but
   it is the reason this is a **backlog, opt-in** item and not a core feature.
3. **Does the model download need code?** The simplest path is that it does
   not at first. A first slice can ask the user to put a model file in a folder
   and verify its hash. A downloader needs an HTTP client; **the workspace has
   none** (`reqwest`, `ureq` and `hyper` are absent from `Cargo.toml`; `sha2`
   is declared at `Cargo.toml:68`). That would be a new dependency family with
   TLS and redirect handling, in a program whose rule is "no network unless
   asked". So: manual file in slice 1 and 2, downloader a separate slice
   (section 5) and an owner decision (section 12).
4. **Does it need a new Ability?** `Ability` in
   `crates/abilities/openplay-abilities/src/ability.rs:13-24` is "what a paired
   device may ask to do" and its serialised names are wire format. Captions are
   a **local choice of the receiver's user**, not a permission asked of a
   sender: the sender asks for nothing and learns nothing. So no `Ability`
   variant, no consent prompt, no wire. (`openplay-abilities` is also "built,
   not yet called by either app", CLAUDE.md.)

## 3. Where the sound is and where the tap goes

The receiver audio chain is built in `link_audio_chain`
(`crates/media/openplay-pipeline/src/receiver_pipeline.rs:255-308`):
`queue → rtpopusdepay → opusdec → audioconvert → audioresample → volume →
autoaudiosink` (the factory list is at lines 266-274; `volume` is `chain[5]`,
handed to `AudioControl` at line 288). One audio chain per pipeline
(`AudioControl::claim`, line 107). `AudioControl` (line 46) is already the
per-tile handle that `Tile.audio` carries (`crates/apps/openplay-receiver/src/net/mod.rs:96`).

Proposal: after `opusdec`, a `tee`. One branch is the existing playback chain.
The other is `valve (drop=true by default) → queue (leaky=downstream, small
max-size-buffers) → audioconvert → audioresample → capsfilter (S16LE or F32LE,
mono, 16000 Hz) → appsink (drop=true, max-buffers small)`. Whisper wants 16 kHz
mono PCM (whisper.cpp documents 16-bit 16 kHz mono input; I am quoting my
knowledge of its README, not verified against the pinned source: UNKNOWN until
slice 1).

Why the tap is **before** `volume`: a muted tile should still be captioned
(that is a main use of captions) and a quiet slider should not starve the
recogniser.

Why a `valve` that starts closed: with captions off, no sample leaves GStreamer
into our code. Switching captions on opens it. Nothing is built for senders with
no audio. The tap lives in `openplay-pipeline` behind a method on `AudioControl`
(e.g. `set_caption_tap(Option<Sink>)`: name UNKNOWN, to be designed in slice 2)
so `openplay-receiver` does not touch GStreamer elements.

Where the engine lives: **a new crate `crates/media/openplay-captions`** (a
folder per layer, CLAUDE.md "Where the crates live") with no GStreamer and no egui
dependency: input is `&[f32]` or `&[i16]` at 16 kHz, output is text segments.
That keeps it testable and, with the real engine behind a Cargo feature, inside
the cross-platform and MSRV jobs.

## 4. Engine options

Facts from crates.io on 2026-12-15:

| Item | Value |
|---|---|
| `whisper-rs` | 0.16.0, 2026-03-12, licence **Unlicense**, ~1.45M recent downloads, repo on codeberg.org/tazz4843/whisper-rs. Declared rust-version: none (UNKNOWN) |
| `whisper-rs-sys` | 0.15.0, 2026-03-12, Unlicense, **rust-version 1.88.0**. Build dependencies: `bindgen ^0.72`, `cmake ^0.1`, `cfg-if`, `fs_extra`, `semver` |
| whisper.cpp itself | licence MIT (from my knowledge of the upstream repo; **not verified here**, and it is vendored inside `whisper-rs-sys`) |

Local check (superseded by "Slice 0 findings": cmake is installed now and it
builds here and on 1.88; CI, macOS and Windows still UNKNOWN): at the time of
this draft `cmake` was not installed and `libclang-21` was, so `whisper-rs-sys`
could not be built. (`scripts/build-uxplay` already needs
cmake, so cmake is not new to the project, but the Rust CI jobs may not have it.)

**Option 1: `whisper-rs` (bindings, whisper.cpp compiled from source by a build
script).**
- For: in-process, one binary, the model stays in memory, no IPC, no child to
  supervise; the API gives segments; active (release 9 months ago, big user
  base); MSRV of the sys crate equals ours (1.88.0).
- Against: needs `cmake`, a C++ compiler and `libclang` (bindgen) at build time
  on every platform that builds it; C++ code parsing a **model file** from disk
  in our process; the build compiles ggml (minutes, and CPU-specific flags);
  CLAUDE.md warns C dependencies break the macOS/Windows job. Mitigation: a
  Cargo feature `whisper` in `openplay-captions`, **off by default**, not in
  `default` of the receiver; CI builds it in one Linux job only.
- Licence: `Unlicense` is in the allow list (`deny.toml:54`), so `cargo deny
  check` should accept both crates; I did not run it. `all-features = true`
  (`deny.toml:8`) means deny sees the optional dependency even with the feature
  off, so a licence problem in its transitive tree shows up in CI at once:
  slice 0 must run `cargo deny check` and record the result.
- Unmaintained-crate rule: `unmaintained = "workspace"` (`deny.toml:20`), so a
  direct dependency flagged unmaintained fails. Not an issue today as far as
  I know (not checked against the advisory DB).

**Option 2: whisper.cpp as a subprocess** (`whisper-cli` or `whisper-server`
that the user installs, OpenPlay pipes PCM to its stdin/HTTP).
- For: zero build impact; C++ parsing of the model happens in a **separate
  process** that can be sandboxed, `ulimit`ed and killed; no cmake; MSRV and
  cross-platform untouched.
- Against: the user must install a second program; its CLI/flags differ by
  version (UNKNOWN: which flags stream from stdin); we ship nothing we can
  test end to end; Flatpak (`flatpak/`) would need the program inside the
  sandbox; process supervision, a pipe, and a localhost port if it is a server
  (which would be an open local port, a new attack surface); harder to pin
  "this exact binary".
- Verdict: the best isolation, the worst product. Keep as a fallback if the
  in-process build is rejected on CI cost.

**Option 3: other engines.** `vosk` (Kaldi; C library, small models, true
streaming, Apache-2.0 per my recollection, **not verified**), `sherpa-onnx`
(ONNX runtime; large dependency), `pocketsphinx` (old). Issue #117 names
Whisper; I did not evaluate these further and do not recommend switching. Note
that Whisper is a 30-second-window batch model, not a true streaming one, which
shapes the latency in section 8; Vosk would be a better streaming fit and is the
natural answer if Whisper's latency proves unacceptable. UNKNOWN, needs a
spike.

**Option 4 (dissolve): no engine, caption only what is given.** Nothing in the
protocol carries captions today, so there is nothing to show. Rejected.

### Choice

**Option 1 behind a Cargo feature**, plus an `Engine` trait so Option 2 or Vosk
can replace it without touching the receiver:

```
trait CaptionEngine: Send {
    /// 16 kHz mono PCM in, finished text segments out. Never blocks long.
    fn feed(&mut self, pcm: &[f32]) -> Vec<Segment>;
    fn reset(&mut self);
}
```
(sketch, not a final API). Why not Option 2: it moves the problem to the
user's machine and makes the feature untestable in CI. Why not Option 3: not
asked for, unevaluated, and not simpler. The build cost of Option 1 is the
price; the feature flag confines it. The cross-platform job
(`.github/workflows/ci.yml`, covers `--workspace` minus pipeline, sender,
receiver per CLAUDE.md) builds `openplay-captions` **without** the feature, so
the trait and fake engine are covered on macOS and Windows and the C++ is not.

## 5. The model

- **Which model.** `tiny` or `base`, per the issue. Prefer the multilingual
  `ggml-tiny.bin` / `ggml-base.bin`, or the `.en` variants if the owner wants
  English only (smaller risk of wrong-language output; owner decision 4).
- **Source.** The `ggerganov/whisper.cpp` model repository on Hugging Face
  (`https://huggingface.co/ggerganov/whisper.cpp`, file `resolve/main/<name>`).
  Checked via its API on 2026-12-15 (LFS object ids are SHA-256), **not
  downloaded or re-hashed by me**:

  | File | Bytes | SHA-256 (HF LFS oid) |
  |---|---|---|
  | `ggml-tiny.bin` | 77,691,713 | `be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21` |
  | `ggml-tiny.en.bin` | 77,704,715 | `921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f` |
  | `ggml-base.bin` | 147,951,465 | `60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe` |
  | `ggml-base.en.bin` | 147,964,211 | `a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002` |
  | `ggml-tiny-q5_1.bin` | 32,152,673 | `818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7` |
  | `ggml-base-q5_1.bin` | 59,707,625 | `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898` |

  The table pins **one constant in the source**, a `const MODELS: &[ModelSpec {
  name, bytes, sha256 }]`. Slice 1 must recompute each hash from a real download
  and compare it with this table before the constants are merged (a pinned value
  copied from a web page is the same mistake CLAUDE.md warns about for crypto
  constants). Quantised files give smaller size; their accuracy cost is
  UNKNOWN to me.
- **Verification.** Stream the file through `sha2` (already a workspace
  dependency) and compare to the pinned digest in constant time **before** the
  engine ever opens it. The file is opened by name from the pinned table only,
  never by a path read from config. A size check first (exact byte count) is a
  cheap early reject. On mismatch: delete nothing the user placed, show "model
  does not match", do not load.
- **Where stored.** `openplay_common::data_dir()` (`crates/core/openplay-common/src/paths.rs:18`)
  joined with `models/`. Created 0700 when the user first enables captions (the
  receiver's key files are 0600 in the same directory, CLAUDE.md). Not config:
  `config_dir()` is for TOML. Flatpak maps the same call to its own data dir.
- **User-initiated only.** Three stages, each a decision for the owner:
  1. (slice 1-3) **manual**: the UI says which file name and which folder; the
     user copies it. No network code.
  2. (**built, slice 4**, see "Slice 4 as built" below) **a "Download model" button** that fetches one pinned URL,
     shows the size first, needs a click, and is never run at start-up or
     implicitly by enabling captions. Needs an HTTP client dependency (none in
     the workspace today) and `https` with the system roots; **UNKNOWN which
     crate** (`ureq` with rustls would respect the `native-tls` ban in
     `deny.toml:72`; not evaluated). Download to `models/<name>.part`, size
     cap = pinned size (abort if more), hash, then rename; a partial file is
     never loaded.

  **Slice 4 as built.** `openplay-captions` has a `download` module behind its
  own Cargo feature `download` (off by default, **not** part of `whisper`). It
  fetches `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/<name>` for
  a name in the pinned table and nothing else: https only (also after a
  redirect, at most 4), the operating system's root certificates, no cookies, no
  `Accept-Encoding`, `User-Agent: openplay-captions`. It writes `<name>.part`
  in the models folder the caller passes (the same folder given to
  `verify_model`), stops at the pinned size (a different `Content-Length` is
  refused before the first byte is written), hashes while streaming, compares
  with the pinned digest in constant time **before** the atomic rename (a test
  reads the result back through `verify_model`). A `.part` is removed on every
  failure and cancel; a different file already named `<name>` is never replaced.
  The network read is on its own thread, so cancel and a stalled server (30 s
  without a byte) are noticed within about 100 ms. HTTP client: `ureq` 3 with
  `rustls-no-provider` and roots read with `rustls-native-certs` (already in the
  lock through `tokio-tungstenite`); `platform-verifier` was tried first and
  rejected because it pulls `webpki-root-certs` (CDLA-Permissive-2.0), which
  `deny.toml` does not allow. `tests/hygiene.rs` runs `cargo tree` and fails if
  the default or `whisper` tree contains an HTTP or TLS crate. In the receiver,
  feature `captions-download` adds the real installer; the window panel is
  two clicks ("Download model" shows size and source, "Download" starts), with
  progress, Cancel and Retry, and appears only with a caption provider **and** an
  installer, neither of which the app gives yet. One download was run from this
  machine on 2026-12-17 (see the next paragraph); no test in CI uses the network.


  **Measured once.** On 2026-12-17, on one Linux machine, the ignored test
  `download::tests::real_download_of_the_default_model` fetched the real
  `ggml-tiny.bin` from Hugging Face through the downloader (system roots, https
  only): it took about 25 seconds, and the file had exactly the pinned size and
  SHA-256, so the **`ggml-tiny.bin` row of the table is now confirmed by a real
  download**. The other five rows are still copied from the Hugging Face API and
  have not been downloaded. No second machine, no other network, no proxy, and no
  other platform was tried.

  3. **Track A** (issue text: "packages the model download"): packaging, e.g.
     a separate installable or a Flatpak extension. Out of scope here; this
     note only fixes the contract: file name, pinned hash, folder.
- **No network unless asked** is enforced by construction: the engine crate
  has no network dependency at all; only the later downloader module, behind
  its own feature, does. A test lists the crate's dependency tree (as
  `cargo metadata` JSON) and fails if an HTTP crate appears outside that
  feature.
- **Failure modes** (each a plain message, none a panic, none a hang): file
  missing; wrong size; wrong hash; unreadable (permissions); out of disk
  during download; interrupted download; engine fails to load (bad file that
  passed the hash is not possible unless the pin is wrong; out of memory);
  model loads but is too slow (section 8, auto-off with a message); two
  receivers running share the folder (read-only use, so safe; the downloader
  uses `.part` plus atomic rename).

## 6. Privacy rules (hard)

- **Off by default**, every launch: nothing is persisted that turns it on
  except the user's own explicit setting (decision 3). The engine is not
  loaded and the `valve` is closed until then.
- **Opt-in per sender tile, per session.** The toggle sits on a tile (like Mute,
  `window/video.rs:272`), and applies to that cast only. Chosen so a viewer
  captioning one presenter does not caption another. Not stored per paired
  device (`paired-senders.json` is not touched).
- **Never in logs or on disk.** No audio samples, no caption text in `tracing`
  output, `Debug`, errors or panics. Types holding text implement `Debug` with
  fixed text and length only (the "marker-byte `Debug` test" pattern in the
  VNC note). A hygiene test scans the new crate's source for `tracing` macros
  and `{:?}`/`{}` formatting of caption-typed values (the pattern is
  `crates/abilities/openplay-abilities/tests/shared_input_hygiene.rs`; exists, contents not read by me). No transcript file, no cache of
  PCM, no temp files. Whisper's own logging: `whisper-rs` has optional
  `log_backend`/`tracing_backend` features (from the dependency list above,
  `log` and `tracing` are optional); leave both **off**, **and** call
  `whisper_rs::install_logging_hooks()` once. Measured: without the hooks
  whisper.cpp prints 33 lines to stderr including the model path; with them and
  both features off, nothing is printed. Leaving the hooks uninstalled is the
  wrong reading of "off". No decoded text was seen on stderr in that run.
- **Nothing leaves the LAN, nothing leaves the process.** Text is not put in a
  `SignalingMessage`, not sent back to the sender, not put on the clipboard,
  not exposed on a local port. The engine has no sockets. No STUN-style
  third-party contact, in line with CLAUDE.md "No STUN or TURN".
- **The presenter should know.** A sender who shares sound does not learn the
  receiver is captioning (no wire). That is a real privacy question for the
  sender, not the receiver. Mitigation without a wire change: the receiver
  shows "Captions on (this device)" on the tile, so everyone in the room sees
  it. For remote senders see decision 6.
- **Memory.** Caption text is held in a small ring (last N lines, N small),
  cleared on tile removal, cast end, and toggle off, and zeroed where
  practical. It is not part of any "stats" copy.

## 7. Wire change and the consent gate

- **No wire change. `PROTOCOL_VERSION` stays 2.** Nothing is added to
  `openplay-protocol` (`audio_codecs` at
  `crates/core/openplay-protocol/src/message.rs:289,299` is untouched).
  Captions are computed from audio the receiver already decodes after the
  sender has passed Allow and the code (or remembered proof).
- **The gate is not weakened and not involved.** Captions run only on an
  already-approved tile; no code path starts a session, skips Allow, adds a
  timeout that accepts, or changes `net/gate.rs`. Ending one sender's session
  must not clear another sender's caption state or prompt: caption state hangs
  off the tile (keyed by `ConnectionId`, `net/mod.rs:86`), and teardown
  removes only that tile's state. A test mirrors the existing "ending one never
  clears another" rule.
- The sender's name shown beside captions is the existing sanitised
  `display_name` (security relevant, CLAUDE.md); captions add no new
  sender-chosen string.
- If the owner later wants a **sender-side** "do not caption my sound" signal,
  that is a wire change: additive optional field in `Capabilities`/`SessionRequest`
  with serde default, so an old peer ignores it; whether that still needs a
  `PROTOCOL_VERSION` bump is UNKNOWN (read `message.rs` and `docs/protocols.md`
  first). Not part of this plan.

## 8. Threading and latency

Rules: never block a GStreamer streaming thread; never block the egui thread;
every buffer bounded; when behind, drop the **oldest** audio.

- **Streaming thread side.** The `appsink` `new-sample` callback only copies
  the samples into a bounded queue and returns. Use a fixed-capacity SPSC or a
  `std::sync::mpsc::sync_channel` with `try_send`; on full, drop (counted in an
  `AtomicU64`, no text). The appsink and the `queue` before it are leaky and
  small so GStreamer itself never backs up the Opus decode into
  `webrtcbin` (that would starve the existing audio playback, which is the
  thing that must not regress). The callback is not async and must not use
  `Sender::blocking_send` (CLAUDE.md warns it panics inside a runtime thread;
  `try_send` on a std channel or `UnboundedSender::send` is fine, but unbounded
  is **not** acceptable here, unlike the WebRTC events, because audio is a
  continuous stream).
- **Engine thread.** One dedicated `std::thread` per active caption stream
  (not tokio's blocking pool, to keep it cancellable and named). It owns the
  engine, a ring of the last W seconds of PCM, and a simple energy gate: below
  a threshold it feeds nothing (Whisper is known to produce phantom text on
  silence; I am stating that as general knowledge, not measured here).
- **Windowing.** Whisper processes up to 30 s per call. Practical captions run a
  short sliding window (measured result: **5 s, hop 3 to 4 s**; 2 s windows are
  too slow, see "Slice 0 findings"; earlier proposal 5 to 10 s, step 2 to 3 s) and re-decode with
  overlap, committing text once it is stable. This yields a **latency of a few
  seconds** by construction (window step plus decode time). Both numbers are
  proposals; the commit rule is the hard part and is an experiment for slice 1.
- **Realtime factor.** The decode must be faster than the audio it covers, or
  the queue grows without bound. Measured on one idle 4-core machine: see "Slice
  0 findings" (tiny RTF 0.32 at 5 s, base about 0.9 to 1.0). Not measured under
  video load. The sources a reader should use: the whisper.cpp README and
  its benchmark discussion
  (`https://github.com/ggml-org/whisper.cpp/discussions/89`, UNVERIFIED that
  this URL is still right). Slice 1 includes a benchmark that prints the
  realtime factor (decode seconds per audio second) of `tiny` and `base` on a
  4-core x86 CPU **with the same quantisation we ship**, as an `#[ignore]`
  test, and the result is written into this note. Acceptance proposal:
  RTF below 0.5 on 4 cores for the default model, else the default is `tiny`,
  else the feature is not offered on that machine.
- **Self-protection.** The engine thread measures its own RTF over a rolling
  window. Above 1.0 for a sustained period: drop the oldest queued audio first
  (never queue more than a fixed number of seconds), then switch captions off
  with the message "Captions need a faster computer", never silently degrade
  the cast.
- **CPU share.** The receiver may also be decoding up to `max_screens` (default
  4, limit 5, `crates/core/openplay-common/src/config.rs:60`) H.264 streams. **Only one caption stream is active
  at a time** (the tile the user chose); turning it on for another tile moves
  it. Thread count of the engine is capped (proposal: 2 to 4, never all cores).
  Whether the engine should run at lowered priority is UNKNOWN (needs
  `nice` handling, platform specific).
- **UI side.** The engine thread publishes the current lines into a
  `Mutex<CaptionState>` (small, bounded) and calls the egui repaint handle, the
  same way a frame is handed over today (a `SharedFrame` with a sequence
  counter, `net/mod.rs:75`). egui reads under a brief lock.

## 9. Display and accessibility

- **Receiver overlay only.** Drawn over the tile at the bottom, in
  `crates/apps/openplay-receiver/src/window/` (a new `captions.rs` beside
  `video.rs`, which owns the tile painting and the audio controls at
  `video.rs:287-301`). Opaque dark band, large light text, two lines at most.
- **Text as data, not markup.** Caption text comes from a model that was fed
  arbitrary audio: it is untrusted. Draw it with egui's plain `Label`/painter
  text (no rich text or links), strip control and bidi-override characters,
  cap each line's length and the line count, and never use it as a window
  title, file name, status text or in any format string. For the **tile name**
  keep using the sanitised `display_name`. Reuse the same rule for hidden/control
  characters: `is_hidden_char` is today in the sender crate
  (`crates/apps/openplay-sender/src/receiver_list.rs:236`), and the VNC note
  already asks to move it to `openplay-common`; do that once, do not write a
  third copy.
- **Status text** of a live cast must not contain "ended", "failed", "stopped"
  or "error" (CLAUDE.md). The caption status ("Captions on", "Captions need a
  model", "Captions need a faster computer") is worded to respect that.
- **Accessibility.** Contrast and size are a user setting (small, medium, large);
  captions must not cover the area the presenter's drawing overlay uses
  (`window/annotate.rs`) more than needed; the toggle is a keyboard-reachable
  button with a text label (not icon-only). A screen-reader view of egui is
  limited (UNKNOWN how far egui 0.29's AccessKit support goes in this app), so
  do not claim screen-reader support.
- Shown for Sound Only tiles too (`audio_only: true`, `net/mod.rs:94`; sound
  card at `video.rs:144`) because that is where captions help most.
- Controls are for the person at the receiver. On a **shared smart board in a
  room** (`room_mode`, `config.rs:69`) who may toggle captions is a room
  admin question; UNKNOWN how `room_mode` limits controls, owner decision 5.

## 10. STRIDE sketch

Scope: the receiver-side caption path (tap, engine, model file, overlay).
Controls refer to the sections above. Not reviewed externally. Background on
what the project's gate and pairing guarantee is in `docs/crypto.md` (the
approval code section; this feature does not change it). The consent gate,
pairing, signaling and capture are untouched; captions add no new peer.

| | Threat | Control | Residual |
|---|---|---|---|
| S | A fake or swapped model file claims to be `ggml-base.bin` | Pinned name, exact size and SHA-256 checked before load; file is opened from the pinned table only | Whoever can write to `data_dir()` can already replace the receiver's keys; same trust level as that directory |
| S | Sender spoofs its name to make captions look like another speaker's | Name is the existing sanitised `display_name`; captions carry no name of their own | Name is chosen by the sender (existing property, CLAUDE.md) |
| T | **Hostile model file** (passes only if the pin is wrong, or the pinned upstream file is bad) exploits the C++ loader | Hash pin before load; a build with the `whisper` feature off by default; the loader is the largest third-party parse surface, so the feature is opt-in at build and at runtime; Option 2 (subprocess) remains the isolation fallback | A memory-safety bug in whisper.cpp's loader on a file with the right hash is possible in principle; not testable by us |
| T | Hostile audio (crafted by the sender) pushes the recogniser into output of its choosing | Treated as untrusted text (section 9); no action is ever taken on caption text | The sender can make the receiver *display* arbitrary text: it can already display arbitrary video, so nothing new is gained except that it appears in the receiver's own caption style, which may look more "official" than the video (the band is labelled "automatic captions" with the tile name) |
| T | Prompt/steering in Whisper's `initial_prompt` | We pass no prompt; no user text goes to the engine | none |
| R | No record of who turned captions on | Local only, session only; a one-line log "captions on/off for tile <connection id>" with no content | No signing; not needed |
| I | Caption text or audio in logs, `Debug`, errors, crash dumps, temp files | Section 6: fixed-text `Debug`, hygiene test, no files, engine logging off | Text is on screen by design; a screenshot or a camera sees it; core dumps are an OS setting |
| I | Caption text sent to the sender or off-LAN | No wire change, engine has no sockets, dependency test bans an HTTP crate in the engine path | A future downloader in the same process has a network client: kept in its own module/feature, used only for the one pinned URL |
| I | Audio of one sender leaks into another's captions | One engine, one tile at a time; state reset on switch; per-tile key | Two simultaneous senders mixed by the OS at the speaker are not in this path |
| D | Engine slower than the audio: unbounded queue, CPU starvation of the receiver's video decode | Bounded queue with drop-oldest, RTF watchdog that turns captions off, one active stream, capped threads, leaky tap that cannot stall `webrtcbin` | The user's machine may still feel slow while enabled; documented and the toggle is easy to flip |
| D | Huge or truncated model file fills the disk or memory | Exact size pin, download cap = pinned size, `.part` rename | A user who points the setting at a wrong file: refused by hash |
| D | Hostile audio makes the decoder loop (hallucination repetition) | Length caps on text, per-window decode time limit (engine abort callback if the binding offers one: UNKNOWN), drop on overrun | If the binding has no abort hook, one decode runs to its end; bounded by the window size |
| E | Caption path gets the sender more rights | It starts nothing and sends nothing back; no `Ability`; no input path | none |
| E | Bypass of Allow/code: captions shown before approval | The tap only exists inside `link_audio_chain`, which runs after the session has been approved and answered (CLAUDE.md protocol flow step 5); test asserts no tap and no engine call for an unapproved connection | Relies on the existing gate being right |

`docs/crypto.md` needs no change for slices 1 to 3. If the downloader slice
lands, add a short note there naming the pinned hash policy.

## 11. Test plan

Tiers per `docs/testing.md`: 1 unit, 2 in-process loopback, 3 real desktop,
4 two machines. Nothing here is "working" until tier 4 has a log (AGENTS.md).

**Tier 1 (CI, every PR; no GStreamer, no model):**
- `FakeEngine` implements `CaptionEngine`: returns `Segment`s from a scripted
  table keyed by the **number of samples fed**, so a test can tell if the
  right audio reached it. Tests that **can fail**: feed N frames, assert the
  engine saw exactly the frames after the gate and in order; feed beyond
  capacity and assert the oldest are dropped and the newest kept (a naive
  "drop newest" implementation fails this); feed silence and assert the engine
  is never called; make the fake sleep and assert the producer never blocks
  longer than a small bound (a blocking send fails it); make the fake panic
  and assert the cast state is untouched and captions go off.
- Model verification: a tiny file with a known SHA-256 passes; one flipped byte
  fails; wrong size fails; a symlink or `..` name is refused; `.part` is never
  loaded. Use a synthetic pinned entry for the test, not the real table.
- Text hygiene: control and bidi characters stripped; length and line caps hold;
  `Debug` of caption types has no text (marker test).
- Source hygiene: no `tracing`/`println!`/`dbg!` formatting caption values.
- Dependency test: the default feature set has no HTTP crate and no
  whisper crate.
- Window state: ending tile A's captions leaves tile B's untouched.
**Tier 2 (CI, Linux job with GStreamer):**
- Extend `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` (video with
  audio): `audiotestsrc` Opus loopback with the tap on and `FakeEngine`
  attached; assert the fake received roughly the expected sample count at
  16 kHz mono within a tolerance, **and** that with the valve closed it
  received none. Assert the playback branch still delivers audio (the stats
  counter `watch_audio` still advances) with the tap on, and with the tap
  full and slow (leaky works).
- Receiver loop test in `net/tests.rs` style: a connection that never passed
  the gate gets no tap and no engine call.
**Tier 3 (by hand, a desktop):** the real engine with the `whisper` feature
and a real model on a recorded speech sample: measure RTF for `tiny` and
`base`, time to first caption, behaviour on silence and on music. Result goes
into this note. A fixture of speech must be one we have the right to commit,
or not committed at all (no real recordings of people in the repo).
**Tier 4:** a real cast from a second machine with sound, captions on, in a
quiet and a noisy room, log and photo per `docs/two-machine-test.md`. Not done.

## 12. Slice plan

Each slice is one PR (`/op-plan`, `/op-build` in a worktree).

- **Slice 0 (spike): done 2026-12-16, results in "Slice 0 findings"; the
  engine (not the timing harness) merged in #174.** Original plan, on a machine with cmake: does `whisper-rs`
  0.16 build on 1.88 and with the CI apt set? `cargo deny check` with it
  present. RTF of tiny and base on 4 cores. Does whisper.cpp print text by
  default; is there an abort callback. Fill every UNKNOWN in this note.
- **Slice 1: engine trait plus fake, and a real engine behind a feature flag,
  no UI.** New crate `crates/media/openplay-captions` (manifest
  `workspace = true` throughout; paths only in the root `Cargo.toml`, per
  CLAUDE.md): `CaptionEngine`, `Segment`, `FakeEngine`, the bounded feeder
  with drop-oldest and the energy gate, the model verifier and pinned table,
  text sanitiser, hygiene tests, the dependency test. Feature `whisper`
  (off by default) holds `WhisperEngine`. Real hashes re-computed here. Tier 1
  plus an `#[ignore]` benchmark. CI: default build on all platforms and
  MSRV; one Linux job with the feature (cmake and libclang installed) if the
  owner accepts the cost. No receiver change, no pipeline change.
- **Slice 2: the tap.** `openplay-pipeline`: tee, valve, leaky queue, appsink
  and the `AudioControl` hook; no engine in it, only a callback. Tier 2 with
  the fake. No UI.
- **Slice 3: receiver wiring and overlay, behind a setting that is off.**
  Caption state per tile, overlay, toggle button, status text, "model
  missing" page with the file name and folder. Receiver feature `captions`
  enabling the engine crate's `whisper`. Tier 1 and 2, tier 3 by hand.
- **Slice 4: the "Download model" button** (separate HTTP dependency decision),
  `.part` and hash, progress, cancel. Tier 2 against a local HTTP test server,
  never the real host in CI. **Built** (`ureq` behind the `download` feature, the
  receiver's `captions-download` feature and a window panel that stays hidden
  until a provider and an installer exist; see section 5, "Slice 4 as built").
- **The provider (built, 17 December 2026):** the receiver's `captions-whisper`
  feature (also on `openplay-app`) adds `WhisperProvider`, the sliding window,
  the dedupe rule and the wiring into both windows. See "The provider as built".
- **Slice 5 (Track A):** packaging the model and the build feature for deb and
  Flatpak (`packaging/`, `flatpak/`). Not here.
- **Not scheduled:** other languages UI, sender-side signal, translation.

Blast radius: new crate `openplay-captions`; `openplay-pipeline` (slice 2,
`receiver_pipeline.rs` only); `openplay-receiver` (`window/`, a small
`net/mod.rs` state, slice 3); root `Cargo.toml`; `deny.toml` only if the
spike finds a licence or advisory problem; CI workflow for the feature job.
Not touched: `openplay-protocol` (`PROTOCOL_VERSION` stays 2),
`openplay-crypto`, `net/gate.rs`, `openplay-signaling`, `openplay-capture`,
`openplay-abilities`, `third_party/`. Test tiers: 1 and 2 in CI; 3 and 4 by
hand.

### The provider as built (17 December 2026)

What it is: `crates/apps/openplay-receiver/src/captions_whisper.rs`
(`WhisperProvider`, implements the `CaptionProvider` seam), `Committer` in
`openplay-captions/src/commit.rs`, and a sliding window in the runner
(`captions.rs`). Cargo feature `captions-whisper` on `openplay-receiver` and on
`openplay-app` (implies `captions-download`, `openplay-captions/whisper`). It is
in no default build, CI job or release. A build with it needs cmake, a C++
compiler and libclang (`LIBCLANG_PATH`, for example `/usr/lib/llvm-21/lib`); the
first build of `whisper-rs-sys` takes about two minutes.

- **Engine.** Pinned multilingual `ggml-tiny.bin` from `<data dir>/models/`, the
  folder `captions_download::models_dir()` returns and the installer writes to
  (one function, used by both). Language is **forced to English** with the
  multilingual file (`LANGUAGE = Some("en")`): automatic detection costs a second
  encoder pass, measured on the provider's first real run as RTF 0.69 instead of
  0.35 on a 5 s window (4-core machine, 2 threads, release build, one clip), which
  sits at the watchdog limit. Other languages are therefore captioned badly; it
  is owner decision 4. Threads: half the cores, 2 to 4.
- **Pipeline.** tap (16 kHz mono f32) to the bounded drop-oldest queue (10 s) to
  windows of 5 s, a new one every 4 s (1 s overlap), to the engine, to
  `Committer`, to `sanitise_caption`, to the band. A window whose RMS is below
  0.005 is a hard gate: it never reaches the engine. The numbers are the slice 0
  measurements, not tuned on real meeting audio.
- **Long text goes up a page at a time** (`Pager`, 31 December 2026). One window
  of fast speech wraps to three lines and the band holds two, so the first two
  are shown at once and the rest up to 2 s later; at most four lines wait.
  Before, only the newest two were kept and the start of the sentence was never
  shown. Run on one Mac with two clips of a synthetic voice only: no real cast,
  no person speaking.
- **Watchdog.** Three decodes judged together, limit 0.7, sustained for three
  judged decodes. The rate is decode seconds per second of **new** audio (the
  hop), because that is what decides whether the queue grows; at the hop of 4 s,
  tiny with English forced measured 0.44 on 2 threads (one clip, one machine). Over the limit: drop the oldest half of the queue;
  still over after three in a row: captions off for that tile with "Captions need
  a faster computer".
- **Dedupe (a known weak area).** After lower-casing and dropping everything but
  letters and digits, if the start of the new text equals the end of what was
  shown, for two words or more, that run is dropped; if the whole new text equals
  the end of what was shown, all of it is dropped. A quiet window forgets the
  history. A word the engine hears differently in the overlap is shown twice, and
  a phrase said twice in a row on purpose is shown once. No filler word is
  special-cased: the gate is the defence.
- **Model and download handshake.** `start()` reads the disk on every call and
  caches nothing. A missing file, or one failing the pinned size and SHA-256,
  gives "Captions need a speech engine and model" while the existing "Download
  model" panel (shown while the installer says the model is not there) offers
  the download. After it, the person switches captions off and on and they
  start, no app restart. They are not started by the end of the download: that
  stays the person's click. Edge: the panel checks size only, so a file of the
  right size and wrong content hides the panel while captions stay unavailable.
- **Logging.** `install_logging_hooks` runs once per process (`std::sync::Once`
  in `whisper.rs`) before the first engine; whisper-rs's `log_backend` and
  `tracing_backend` stay off.
- **Not verified:** the real window and band on a screen, a real cast between
  two machines, macOS and Windows, speed while video decodes, a touch board, real
  meeting audio or accents. (The band used to keep its last lines after the
  speaker stopped; since 23 December 2026 it is cleared once nothing new was
  shown for 8 s, `RunnerConfig::clear_after`, also when no sound arrives at all.)

### Release decision (23 December 2026)

**Captions are not turned on in release builds yet.** Everything for the opt-in
path is in the code (Captions button on a tile with sound, the two-click "Download
model" step, pinned size and SHA-256, storage in `<data dir>/models/`, the
on-device engine, no text in logs), so the only change a release needs is to build
with the feature: in `.github/workflows/release.yml`, the Linux job's
`cargo build --locked --release` becomes
`cargo build --locked --release --features openplay-app/captions-whisper,openplay-receiver/captions-whisper`.
That change is deliberately not made, for these reasons:

1. **Never seen working.** No one has watched the band with real speech on a real
   screen (tier 3), let alone a cast between two machines (tier 4). The project
   rule is that nothing is called working before that, and a release line would
   say it is there to use.
2. **Only two of the release platforms are proven to build it.** Linux: CI's
   `clippy --all-targets --all-features` compiles whisper.cpp on every PR on
   `ubuntu-24.04` (cmake, a C++ compiler and libclang are on the image). macOS
   (arm64, Xcode's libclang via `LIBCLANG_PATH`): built here on 23 December, see
   the numbers below. **Windows** (needs LLVM's libclang on the runner) and the
   **Flatpak** (the manifest would need cmake and libclang in the SDK and the
   crates vendored for an offline build) have never built it.
3. **Sound to caption exists on Linux senders only** (audio is captured with
   `pulsesrc` on Linux only), so captions in a macOS or Windows receiver would
   only ever see sound from a Linux sender.

What is **not** in the way:
- **Licences.** whisper-rs and whisper-rs-sys are Unlicense, whisper.cpp is MIT
  (checked in the vendored source in slice 0), ureq and rustls are already
  allowed; all three are in `deny.toml`'s allow list. `deny.toml` has
  `all-features = true`, so `cargo deny check` in CI already audits the captions
  tree on every PR. (Not run locally on 23 December: cargo-deny is not installed
  on that machine.)
- **Build cost.** Linux, slice 0: debug check 1 min 49 s, about 700 MB peak at
  `-j2`. macOS arm64, 23 December, 3 jobs: `openplay-captions` with `whisper` and
  `download`, test build from cold, 29 s; the whole `openplay-app` release build
  with `captions-whisper` from cold, 5 min 06 s; the release `openplay` binary
  is 19,573,840 bytes with the feature and 17,867,136 without (about 1.7 MB more).
- **The model is not shipped.** Nothing is downloaded until the person clicks
  twice, so a release with the feature carries only the engine code.

Order to turn it on: a tier-3 run on one Linux desktop (receiver with the feature,
a Linux sender sharing sound, the band read on screen, RTF noted), then the
Linux release job only; macOS next; Windows and Flatpak only after each has built
it in its own workflow.

### Android (#194): `android/core-captions` (23 December 2026)

Status (31 December 2026): **built, never run with a speech recogniser.** The
core is unit-tested on the JVM; the adapter (`android/app/.../receive/captions`),
the switch and the band are in both flavours; the sound tap ran on an API 27
emulator. No device with Android 13 or newer was available, so no recogniser,
no real speech, no phone, no speed or battery numbers.

**Engine.** Android's own recogniser, the on-device one only. (OpenPlay sends
nothing; whether the phone maker's recognition service makes network calls of
its own is not under OpenPlay's control and is not claimed either way.) Whisper on the phone
was not chosen: it would mean an NDK build of whisper.cpp and a 78 MB download
on a phone, where the platform already has an on-device recogniser. The rules,
with the API level of each name read from the SDK's `api-versions.xml`
(android-36):

| What | API | Used for |
|---|---|---|
| `SpeechRecognizer.createOnDeviceSpeechRecognizer(Context)` | 31 | the only recogniser made; never `createSpeechRecognizer`, which may send audio to a server |
| `SpeechRecognizer.isOnDeviceRecognitionAvailable(Context)` | 31 | the availability check |
| `RecognizerIntent.EXTRA_AUDIO_SOURCE` (+ `_ENCODING`, `_SAMPLING_RATE`, `_CHANNEL_COUNT`) | 33 | feeding the **cast's** sound through a pipe instead of the microphone |
| `RecognizerIntent.EXTRA_PREFER_OFFLINE` | 23 | set too, but only a preference, never the guard |
| `RecognizerIntent.EXTRA_PARTIAL_RESULTS` | 8 | words while a sentence is said |
| `RecognizerIntent.EXTRA_SEGMENTED_SESSION` | 33 | maybe, to avoid restarting per sentence (UNKNOWN until tried) |

So captions need **API 33**: on 31 and 32 the on-device recogniser exists but can
only listen to the microphone, which would caption the room, not the cast. Below
33 they are refused with "Captions need Android 13 or newer", with no fallback
(`captionsUnavailable`, tested, mutation-checked).

**Audio.** libwebrtc (m150, the AAR in use) has `AudioTrack.addSink(AudioTrackSink)`
and `AudioTrackSink.onData(ByteBuffer, int, int, int, int, long)` (read from the
AAR's class files with `javap`). `LiveCaptions.onAudio` takes exactly those
values, turns them into 16 kHz mono (`Downmix`: channels averaged, a box filter
down to 16 kHz, independent of how the input is cut), and copies them into a
10 s drop-oldest `AudioQueue`; it never waits for the recogniser. The adapter's
writer thread takes 16-bit little-endian PCM from `nextPcm` into the
`EXTRA_AUDIO_SOURCE` pipe; `nextPcm` returns `null` once captions are off.

**Text.** Partial results replace each other; final results go through
`Committer` (the desktop's overlap rule, which here drops a repeated final
sentence); then `sanitiseCaption`; two lines of 42 at most; cleared after 8 s
with nothing new (`tick`), on turn off, and on a recogniser problem. Notices are
fixed text without the words of a finished cast. No silence gate: that is for
Whisper's phantom text; Android's recogniser does its own endpointing (the port
of `is_silent` exists for parity only).

**Shared with Rust.** `sanitiseCaption`, `Committer`, `AudioQueue` and `isSilent`
replay `fixtures/captions/{text,commit,queue}.json`, written by
`crates/media/openplay-captions/tests/fixtures.rs`. The vectors pin the places a
JVM port goes wrong: Rust's White_Space set (not `Character.isWhitespace`),
code points not UTF-16 units, Rust's `is_alphanumeric` (Alphabetic or Nd/Nl/No),
per-character lower-casing (no final-sigma rule), and the work bound on huge
input.

**Privacy.** Off at every start; nothing remembered, written, logged or sent;
`toString` of every type holds counts only; a test scans the module for logging,
printing, files, sockets, the clipboard and `SharedPreferences`. The module has
no Android classes and no dependency beyond `core-protocol`.

**The interface inside the module** (`LiveCaptions.kt`): `CaptionsDisplay.show(phase,
notice, lines)` to draw; `SpeechBackend.start/stop` for the adapter;
`LiveCaptions.turnOn(captionsUnavailable(...))`, `turnOff()`, `onAudio(...)`,
`nextPcm(...)`, `onText(text, final)`, `onRecognizerReady()`,
`onRecognizerGone(problem)`, `tick()`.

**As built in the app, and where it differs from the text above:**
- The switch is for the one cast on screen, in its top bar (`CastCaptions`), off
  for every new cast. While a question for another sender or an ability question
  covers the picture, captions pause (nothing is tapped or recognised) and come
  back with the picture, without the earlier words. Leaving the screen turns them
  off.
- The tap is `ReceiverMedia.setAudioSink` (`AudioTrack.addSink`). Unlike the
  desktop's, it is after libwebrtc's jitter buffer and has no valve: without a
  sink nothing is called.
- No segmented session: one session per sentence, each with a new pipe,
  restarted by `RecognizerRestarts`. Audio between two sessions waits in the
  queue; what was in the old pipe and not yet read is lost.
- The writer `poll`s before each write of at most 4096 bytes, and captions turn
  off if the recogniser takes nothing for 15 s.
- **Captions never ask for `RECORD_AUDIO`, and are refused while the app holds
  it.** A recogniser that ignores `EXTRA_AUDIO_SOURCE` may open the microphone;
  the missing permission is the guard. The phone build holds it after "Share
  phone sound", so captions are greyed out there until it is taken away.
- No language is named in the request, so the recogniser uses its default.

**With Reach (phone build):** a relayed cast is captioned like any other, and
its questions pause captions like any other question. Never tried together.

**Privacy, as built:**
- The line over the words says they are made by this device's speech
  recognition. It does not say "offline": what that service does with the sound
  is not under OpenPlay's control.
- Once captions were on, the recents screenshot of the app stays off for the life
  of the activity.
- The sender is neither told that its sound is captioned nor asked. **An owner
  decision, not yet taken.**
- An accessibility service or assistant that the person has enabled can read the
  words on screen.
- Captions turn off if the app is given the microphone while they are on (checked
  once a second), and a recogniser that takes none of the sound for six sessions
  in a row, or for 15 s within one, is given up with a notice. A session counts
  as fed only above one and a half pipes (about 3 s of sound), so a run of very
  short sessions from a working recogniser would be given up too.

**Not known** (the installed SDK has stubs only, no documentation or
implementation):
- **Whether the recogniser service demands `RECORD_AUDIO` even when it is fed a
  pipe.** If it does, captions turn off and say so. Asking for the permission
  would remove the guard above: an owner decision.
- Whether a given device's on-device recogniser accepts `EXTRA_AUDIO_SOURCE`,
  whether the app must name the recognition service in `<queries>`, which
  languages it has, its delay, speed and battery cost, and whether it takes
  audio focus or makes sounds (issue #194's "done when").

## 13. Sprint swap-out wording (for the plan change log)

> Issue #117 (live captions, on-device Whisper) is a backlog item and is
> **not** in the 14-27 December sprint. If the owner pulls it in, take out an
> item of equal size. Only **slice 1** (engine trait, fake engine, model
> verifier, optional real engine behind a feature flag, no UI, no receiver
> change, no wire change) is a one-PR candidate; slices 2 to 5 stay in the
> backlog. Swap out: one Linux-only receiver or sender polish item of about one
> PR. Reason to refuse the swap: the slice 0 spike needs a machine with cmake
> and a 4-core test box, and nothing in the sprint depends on captions.
> `PROTOCOL_VERSION` is unchanged and no consent-gate code is touched, so no
> code-owner approval is needed for slice 1.

The location of the "plan change log" is UNKNOWN: I searched `docs/` and
`.claude/` for "change log" and found none. Put this text wherever the sprint
plan lives.

## 14. Decisions for the owner

1. **Receiver-side, no wire.** Recommend yes. Sender-side would need a wire
   change and load on the sender.
2. **Engine.** Recommend `whisper-rs` behind an off-by-default feature, with the
   trait so a subprocess or Vosk can replace it. Alternative: subprocess for
   isolation, at the cost of a second program to install.
3. **Persist the setting?** Recommend: the *ability to use captions* is a
   receiver setting (off by default, remembered), the *toggle per tile* is
   session only and never remembered. Alternative: never remember anything.
4. **Which model and language.** Recommend `ggml-base.en` vs `ggml-tiny.en`
   chosen by the slice 0 RTF result, or the multilingual files if the target
   rooms are not English. Needs the owner's target language.
5. **Who may toggle captions on a shared board in `room_mode`.** Recommend the
   admin PIN holder only there; UNKNOWN how `room_mode` limits controls today.
6. **Tell the sender?** Recommend no wire in v1 and the "Captions on" label on
   the tile only; revisit if remote senders arrive (`docs/reach.md`).
7. **Downloader.** Recommend manual file first, "Download model" later, as its own
   PR with its own HTTP-crate decision; never automatic. **Decided and built in
   slice 4 (the owner asked for it on 2026-12-17):** `ureq` 3 with rustls and the
   system roots, in its own `download` feature, a two-click button, never at
   start-up and never by turning captions on. The HTTP-crate choice is recorded in
   the slice 4 PR.
8. **CI cost of cmake and libclang.** Recommend one Linux job with the feature,
   and keep it out of the default receiver build and the cross-platform job.
9. **Move `is_hidden_char` to `openplay-common`** (shared with the VNC note's
   decision 6). Recommend yes.
10. **Acceptance bar** (RTF under 0.5, latency a few seconds). Recommend these as
    the bar to merge slice 3, measured, not assumed.

## 15. What could not be verified

- Whether `whisper-rs` 0.16.0 builds with CI's package set, or on macOS and
  Windows. It builds here on Linux, including on 1.88 (slice 0 findings).
- The whisper.cpp licence (MIT) is now checked in the vendored source; Vosk's
  licence is still only recalled. `cargo deny check` passed with whisper-rs
  (summary line only).
- Speed and accuracy: measured on one idle machine with one clip (slice 0
  findings); nothing under video load, nothing on real meeting audio.
- The model hashes and sizes were read from the Hugging Face API, not
  recomputed from a download.
- Whether whisper.cpp prints transcripts to stderr by default, whether the
  binding has an abort callback, and whether 16 kHz mono PCM is the exact
  required input of the pinned version.
- What `shared_input_hygiene.rs` actually scans (file exists, not read).
- How `room_mode` limits controls; how far egui 0.29 supports screen readers.
- Everything about behaviour on a real two-machine cast: tier 4 not done.
