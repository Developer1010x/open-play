# Quick Send (transfer): design note

Status: **slices 1 and 2 of section 8 are built: frames, folder paths, sender and receiver engines (tested against each other in `openplay-abilities/tests/quick_send_transfer.rs` with no network), and the `Channel` trait with its `DataChannel` impl (a folder crosses a real data channel in one process in `openplay-pipeline/tests/quick_send_loopback.rs`). Slice 3 is built too: the receiver asks "allow this device to send you files?" and "accept these files?", and saves into Downloads (`openplay-receiver/src/net/files.rs`, `window/files.rs`, tested with a real sending engine over a fake channel; the windows themselves have not been looked at on a screen). Not in slice 3: the free-space check (a full disk fails the transfer with "disk" and removes the half file). Slice 4 is built: during an OpenPlay cast the sender has "Send files...", "Send a folder..." (the system's own chooser: the desktop portal's on Linux, `IFileOpenDialog` on Windows, an `NSOpenPanel` of the app's own process on macOS) and drag and drop, asks the receiver for `files`, and sends on a `files` channel it opens per set of files (`openplay-sender/src/casting/openplay/files.rs`, `app/files.rs`; tested over a real data channel in one process against the receiving engine; the buttons, the chooser and drag and drop have not been tried on a screen). Slice 5 is partly done: small files went between two machines by hand with no cast running (`docs/evidence/quick-send-files-only/`), none during a cast, and the 2 GB run is open. The default `Limits` are unchanged (100 files, 2 GiB): D3 is still open.** The note below was written on 18 December 2026 as design only. The rules core is merged (#151, `crates/abilities/openplay-abilities/src/quick_send/`): it has no transport, no window and no wire change, and it has never moved a file between two machines. Written for issue #96 ("[B5] Quick Send": send files or a folder; the receiver accepts or declines each transfer; saved to Downloads, never overwritten, checksums verified; names sanitised; never open a file automatically; done when a 2 GB folder arrives intact between two Linux machines, and a test for a hostile file name). Flat file in `docs/`, like `docs/live-captions-design.md`.

Grounding: `AGENTS.md`, `CLAUDE.md`, `docs/protocols.md`, `docs/features-map.md`, `docs/roadmap.md`, `docs/testing.md`, `docs/two-machine-test.md` and the code cited below were read. Nothing was built or run for this note. Anything not checked is marked UNKNOWN. `docs/crypto.md` was not re-read in full; this note adds no key, no pairing step and no crypto (see STRIDE), so it only points there.

## 1. What exists, what is missing

Exists (read, not run):

- **Rules core.** `sanitize_file_name` takes ONE plain name, never a path (`quick_send/name.rs:37`, 200 bytes max, `:7`). `QuickSend` (`transfer.rs:213`) is the one incoming transfer: `offer` (`:252`) needs a `Files` grant, checks limits and every name, and returns the prompt text; `decide` (`:320`); then per file `begin_file` (`:344`), `chunk` (`:364`, fails on more bytes than announced before counting them), `end_file` (`:385`, size and SHA-256 checked); `tick` (`:417`, stall only, never accepts); `cancel` (`:429`); `end_session` (`:435`). `Limits::default()` is 100 files, 2 GiB, 60 s stall (`:59-76`). Disk helpers: `choose_destination` (`dest.rs:67`), `temp_path`/`create_temp` (`:83`, `:89`, `.openplay-<id>-<n>.part`, `create_new`, 0600), `install` (`:114`, hard link then remove, never replaces).
- **Abilities.** `Ability::Files` allows "always" (`ability.rs:43`); the consent prompt is exclusive (`openplay-abilities/README.md`, rules table). No app creates an `Abilities` yet.
- **Wire.** Protocol 3 (`openplay-common/src/lib.rs:28`). `{"type":"ability","kind":..,"action":request|grant|deny|stop}` carries NO payload (`openplay-protocol/src/message.rs:276-279`). `kind` is `^[a-z][a-z0-9_]{0,31}$`, not `openplay` (`message.rs:114`, `:359`). `AbilityMessage::unsupported_reply` (`:293`) is what the receiver sends today for every request (`openplay-receiver/src/net/session.rs:161-170`) and the sender too (`openplay-sender/src/casting/openplay/session.rs:385-398`). Signaling messages are capped at 64 KiB (`openplay-signaling/src/lib.rs:26`), and `docs/protocols.md` says ability payloads do not travel over signaling.
- **Data channels** (`openplay-pipeline/src/data_channel.rs`): ordered, reliable; 16 KiB per message (`:84`); 1 MiB of unread messages per channel, each counted as len+64, past it the channel is closed (`:88-96`); `send` returns `DataChannelBusy` while more than 1 MiB waits to go out (`:102`, `:113-132`); `buffered_bytes()` is the only back-pressure signal the module exposes (`:213`); one label per connection; the **asker opens** the channel after the grant. `accept_data_channels` takes `Fn(&str)->bool + Send + Sync + 'static` (`:402-407`), called once per `webrtcbin` before negotiation. Today the receiver's rule is `label == "openplay"` and the receiving end of the queue is dropped (`session.rs:238-246`); the sender's rule is `|_| false` (`sender session.rs:163`).
- **`SessionAccept.data_channels`**: the cast only has data channels when both ends have the SCTP elements (`protocols.md`, "Abilities and data channels").

Missing: a files frame format, an `Abilities` instance in either app, a real adapter between a `DataChannel` and the engines, `Limits` that fit a folder, folder paths in the core, a Downloads helper (`openplay-common/src/paths.rs` has only `config_dir` `:13`, `data_dir` `:18`), free-disk check, any window.

## 2. Question 1: does Quick Send need a cast?

Premise to question: "send a file" does not need video at all. The cast is the only thing that creates a `webrtcbin`, so the question is what carries the bytes.

Options:

- **A. Only inside a live OpenPlay cast.** The `files` channel rides the connection that already passed Allow and the code, so no gate is touched. Cost: you must be casting to send a file; the sender's "Send files" action exists only on a receiver that has a live OpenPlay cast. A sound-only cast already exists in the sender (`session.rs:~90`, `Media::Sound`, `settings.sound_only`) although `CLAUDE.md` still lists "Sound Only" as planned: UNKNOWN whether it is user-reachable and whether a receiver tile with no video behaves.
- **B. Its own session without video** (a "files-only" session: same `SessionRequest`, Allow and code, no video, data section only). Real AirDrop-like UX. Cost: it needs an intent signal so the Allow prompt can say "send you files" instead of "cast" (`window/prompt.rs`, the prompt text; `gate.rs`), which is a change to the gate and to the session wire; the receiver builds `ReceiverPipeline` on an offer and a data-only offer is untested (the loopback test deliberately uses a sound source, `data_channel_loopback.rs:1-5`). UNKNOWN whether `ReceiverPipeline`/the tile logic copes with no media.
- **C. Do not use WebRTC for files**: binary frames over the already pinned `wss` signaling socket. Dissolves the SCTP plugin dependency and the "needs a cast" problem. Lost: the socket is capped at 64 KiB per message, it is the control plane that carries Ping and SessionEnd (a 2 GB transfer would share its queue), `docs/protocols.md` records the opposite decision, and #168 built the data channels for exactly this.

**Recommendation: A for v1**, B as a later, separate decision. Reason: A adds no new way past the gate and no change to `gate.rs`, `webrtc.rs` or the Allow/code rules; the sender simply gains a command on an existing live session (control path: `openplay-sender/src/control.rs`, exact plumbing UNKNOWN until slice 4). B is owner decision D1 below. C lost because it duplicates what #168 built and mixes bulk bytes into the control plane.

What the user sees (A): the sender, casting to a receiver, picks "Send files" or "Send folder" for that receiver, picks the path(s) (a file picker; drag and drop is a later nicety, `dnd.rs` is unrelated, it is Do Not Disturb). The receiver's person sees, in this order: (1) if the device has no `Files` grant, the ability prompt "<name> wants to send you files" (Allow, Allow always, Deny; `Abilities::request`); (2) always, the transfer prompt with count, total size and the file list (Accept, Decline). So the first transfer is two clicks, later ones with "always" one. Merging the two into one prompt would need the file list before the channel exists, i.e. a payload on `request`, which is a wire change (D2). An unapproved sender gets nothing: the receiver already ignores an ability from a connection with no approved session (`session.rs:162-165`); the `files` rule must additionally be false until `Abilities::is_granted(device, Files)`.

Race to design for: the receiver's `accept_data_channels` rule only sees a label, on a GStreamer thread. It must read shared state (an `Arc` set of "device with open Files grant") that the session loop updates BEFORE it sends `grant`, otherwise the sender's channel can arrive first and be closed.

## 3. Question 2: wire design

Does it need `PROTOCOL_VERSION` 4? **No, if everything new rides the `files` channel.** The ability message already exists (`kind: "files"`, no new action, no new field). An older protocol-3 receiver without Quick Send answers `deny/unsupported` (`session.rs:166`), and the sender shows "This device cannot receive files". A newer receiver with an older sender never sees a request. Caveat: the channel's own frame format is not covered by the protocol version, so the first frame carries `"v":1` and an unknown `v` is declined. A payload on `request` or a new action WOULD need a version bump (`docs/protocols.md`: "cannot be loosened without raising `PROTOCOL_VERSION`").

Message sequence (proposal):

1. Sender: `ability files request` (signaling). Receiver: `Abilities::request`; a person answers; `grant` or `deny{denied|busy|unsupported}`. The sender has no timeout that gives up on its own, only a visible "Waiting for the other device" with Cancel, like the cast (the "no answer" rule `protocols.md:345` asks for; a malformed request cannot happen because `kind` is a constant).
2. After `grant` the sender opens channel `files` (`create_data_channel`). Receiver's rule keeps it only while the grant is open.
3. Sender sends the **offer** on the channel. Receiver `QuickSend::offer`, shows the prompt, a person answers, receiver sends `accept` or `decline` on the channel. **Before accept, the sender sends the offer and nothing else; no file bytes.** The receiver's `chunk` returns `WrongState` before `begin_file` anyway (`transfer.rs:364-368`).
4. Per file, in order: `file_begin`, data frames, `file_end`; receiver verifies, installs, answers `file_ok`. After the last: `done`.
5. Either side may send `cancel` at any time, or press Stop (`ability stop` over signaling), or the cast ends (`end_session`).

Framing. Every message is one byte of type, then the body, within 16 KiB total:

| Byte | Meaning | Body |
|---|---|---|
| `0x01` | control | UTF-8 JSON object, `{"t":"offer_part",...}` etc. |
| `0x02` | file data | raw bytes, at most 16383 |
| `0x03` | compressed file data | only after both ends agreed: [quick-send-compression.md](quick-send-compression.md) |

Control frames: sender to receiver `offer_part {v, seq, files:[{path:[components], size, sha256(hex)}]}`, `offer_end {count, total}`, `file_begin {index}`, `file_end {index}`, `cancel`; receiver to sender `accept`, `decline`, `ack {bytes}` (cumulative, this transfer), `file_ok {index}`, `done`, `cancel`, `fail {reason}` (a fixed enum, never text from the peer). An unknown type byte or control name closes the channel (fail closed). Ordering needs nothing more: the channel is ordered and reliable, one file at a time, so data frames carry no file index; `file_begin {index}` is checked equal to the index the core expects (`begin_file` mints it itself, `transfer.rs:344-355`), never trusted.

Why the offer is on the channel and is fragmented: the signaling socket caps at 64 KiB and ability messages have no payload; the channel caps at 16 KiB per message, so a folder's list spans several `offer_part` frames. The receiver caps the whole offer at 512 KiB, which is below the 1 MiB unread bound even if the receiver app is briefly slow; the sender refuses locally if its own list would exceed that.

Back-pressure (the important one). `DataChannel::send` only protects the SENDER's own buffer (`DataChannelBusy` at 1 MiB, `data_channel.rs:125`); nothing tells the sender that the RECEIVER app is slow. If the receiver's disk write is slower than the network and the reader waits on it, the unread queue passes 1 MiB (`MAX_QUEUED_BYTES`) and the receiver CLOSES the channel, ending the transfer. So:

- Receiver: a reader task does nothing but move frames to a bounded queue; a writer thread (`spawn_blocking`/dedicated thread) writes and hashes; after each write it advances a counter and the reader sends `ack`.
- Sender: at most `WINDOW` bytes unacked, proposal 512 KiB (32 frames of 16 KiB count 32 x 16448 = 526 KB < 1 MiB, leaving room for control frames). It sends while `unacked < WINDOW`, and on `DataChannelBusy` it sleeps a few ms and retries (there is no "buffer low" event in `data_channel.rs`; whether `webrtcbin` offers one is UNKNOWN, polling is enough).
- Throughput bound: window / RTT. At 2 ms LAN RTT, 512 KiB gives about 250 MB/s of headroom, so the window is not the limit; the SCTP stack and 16 KiB messages are, and the real rate is UNKNOWN until measured (it decides whether 2 GB takes 1 or 5 minutes).

Memory: constant, about window + queue (a few MB) on each side; the file is read and written in 16 KiB chunks, hashed incrementally by the core (`Sha256` in `Active`), never buffered whole. The sender needs each file's SHA-256 **before** the offer (the core takes it in `FileOffer`), so it reads the chosen files once to hash (progress "Preparing") and again to send; 2 GB read twice. A file that changes in between fails the receiver's check, which is the correct outcome. The hash is an integrity check against corruption and truncation. It is NOT authentication: the sender controls both file and hash; authenticity comes from the DTLS keys bound to the session the person approved.

One file at a time, resume: **no**. A broken transfer restarts from nothing; files already installed stay (core: `FailReason` comment, `transfer.rs:41`), the half file's `.part` is deleted.

Folders. The core takes a single name per file (`FileOffer.name`, `transfer.rs:81-85`) and installs flat into a base. Options:

- **F1, flat only**: a folder's files are flattened into Downloads. Cheap, wrong (name clashes become `a (1).txt`, structure lost), and fails the issue's "a 2 GB folder arrives intact".
- **F2, one new top-level folder** (recommended): the receiver creates ONE directory named from the sender's folder name (sanitised, made with `fs::create_dir` so an existing one is never merged, `Folder (1)` on clash, atomic like `install`), and each file's `path` is a list of components, each passed through `sanitize_file_name` (so `..`, separators, `:`, NUL, reserved names are refused per component), at most 8 components deep and 200 bytes each, whole path at most e.g. 1024 bytes. Intermediate directories are created one level at a time with `create_dir` inside the owned root; `create_temp` and `install` already work per directory if `base` is that directory (`dest.rs:89`, `:114` canonicalise and compare the parent). Empty directories are not sent. **This needs a core change** (additive): `FileOffer` gains a directory path, `IncomingOffer.files` shows relative paths, and a `create_folder_root`/`ensure_subdir` in `dest.rs`. Slice 1.
- **F3, send an archive** (tar/zip) and never unpack: dissolves the path problem and the sender needs no per-file list, but the receiver gets an opaque blob, no per-file verify, and "never open" makes it useless. Lost.

**Symlinks and special files: skipped.** The sender walks with `symlink_metadata`, sends regular files only, never follows a link, and tells the user "N items skipped (links or special files)". A symlink pointing out of the chosen folder therefore can never leak `~/.ssh`. (A plain file path chosen directly in the picker that is itself a symlink: refuse too, with the same message; UNKNOWN how the picker reports it.)

## 4. Question 3: limits and places

| Limit | Proposal | Where |
|---|---|---|
| Files per transfer | 1000 (core default is 100, too few for a photo folder) | `Limits::max_files` |
| Total size | 4 GiB (core default 2 GiB is exactly the issue's goal and a "2 GB" folder in GiB would not fit) | `Limits::max_total_bytes`; owner decision D3 |
| Offer size | 512 KiB total, checked while reassembling | new, receiver |
| Path depth / component / whole | 8 / 200 bytes / 1024 bytes | new, core |
| Stall | 60 s with no byte (core default) | `tick`, driven by a 200 ms-1 s timer from the session loop |
| Concurrent transfers | one per receiver (`Busy`), as in the core (`transfer.rs:259`) | core |
| Free disk | refuse the offer, before the prompt, if free space on the destination volume is under `total + 256 MiB` | new; **no free-space helper exists**: `std` has none, `libc`, `nix 0.29` and `rustix` are in `Cargo.lock` but not dependencies of `openplay-abilities`; adding a crate needs `cargo deny` review. UNKNOWN which. Re-check per file (a transfer can outlive the first check) |

Temp files: `.openplay-<id>-<n>.part` in the destination folder, 0600, deleted on any failure; atomic hard link on install, never overwrite (`dest.rs:83-114`). Caveat already in the core: a file system without hard links makes `install` fail and leaves the `.part` file (`dest.rs:109-113`); the receiver must then say so in plain words, and a FAT/exFAT Downloads folder is a realistic case (UNKNOWN how common). Stale `.part` files from a crash are cleaned when the receiver starts (`remove_stale_temps` in `dest.rs`): only plain files named exactly as `temp_path` names them, from another run, untouched for 10 minutes, never by anything from the sender. On Unix they must also be 0600; on Windows there is no mode check in the cleanup. Also on Windows, the sender has no file-identity check (stable Rust cannot read a file index), only the no-follow open and the size: a file of the same size swapped in after hashing is caught by the receiver's SHA-256, after its bytes were sent.

Never open, run, preview or thumbnail a received file; nothing in the transfer code calls an opener. File mode on install: do not set executable bits (the temp file is 0600 and a hard link keeps the mode; the received file is never marked executable).

Downloads folder: `directories` 5 `UserDirs::download_dir() -> Option<&Path>`; Linux reads `XDG_DOWNLOAD_DIR`, macOS `$HOME/Downloads`, Windows `FOLDERID_Downloads` (`directories-5.0.1/src/lib.rs:332-341`). It is `None` when the user-dirs file has no entry; then fall back to `~/Downloads` only if it exists, else refuse with "choose a folder" (never silently use the home directory). `openplay-common` already depends on `directories` (`Cargo.toml:15`), so the helper goes in `openplay-common/src/paths.rs` (as `docs/features-map.md` says). macOS and Windows: crate documentation only, not run. **Subfolder**: save into `Downloads/OpenPlay/` (D4). **Flatpak**: `flatpak/*.yml` finish-args (lines 15-21 area) grant no filesystem access, so `Downloads` is not writable in the sandbox. Options: `--filesystem=xdg-download` (simple, widens the sandbox for every user), or the FileChooser/Documents portal (the right way, bigger work), or keep Quick Send off in the Flatpak build until decided. Recommend the third for v1 and flag it (D5). UNKNOWN whether Flatpak's `xdg-download` would even resolve through `directories`.

## 5. Question 4: UI

Receiver (egui, a new page beside `window/prompt.rs`, which holds the cast consent and the code and is deliberately isolated so changes show in review; the Quick Send prompt should be its own file, not edits to the cast prompt):

- Prompt: "<sender name> (name chosen by the sender) wants to send you N files, 1.4 GB" (text from `IncomingOffer.text`, `transfer.rs:~290`); the name is the sanitised `display_name` and is shown as chosen-by-sender text, never styled as trusted; list of at most 50 relative paths with sizes, "and 120 more"; **Accept** and **Decline** only, **Decline is the default focus**, no timeout, no "Accept all future" on this prompt (the "always" choice lives on the ability prompt and still asks per transfer).
- Progress: bytes of total, current file number, **Cancel**; touch targets at least the size used by the existing prompt buttons (UNKNOWN exact value; copy `window/prompt.rs`). Stage text during a LIVE cast must not contain "ended", "failed", "stopped" or "error" (`CLAUDE.md`, status text rule): use "Receiving 3 of 12", "Cancelled by you", "The sender cancelled", "Not enough space", "File did not match, discarded".
- Result: "Saved N files to <folder>". "Show in folder": **v1 shows the path as text with a Copy path button and does not open anything.** A "Show in folder" on Linux would be the portal `OpenDirectory`; the repo has only `PortalUrlOpener` for http(s) (`platform`, README), and opening a folder in a file manager is a new action on a path derived from received data; recommended later (D6).
- Several approved senders can be shown at once (`max_screens`); one Quick Send prompt at a time: a second sender's offer gets `Busy` via the core and `deny{busy}`; ending one sender's transfer never clears another's prompt (same rule as the cast prompt, `CLAUDE.md`).

Sender: a "Send files / Send folder" action on each receiver row that has a live OpenPlay cast (`app/list.rs:204` `receiver_row`, `app/cast_view.rs`), a "Preparing" progress (hashing), "Waiting for the other device to accept", progress, Cancel, result. The PC app Share page (`openplay-app`) also uses the sender as a library; whether it shows the action is D7. AirPlay and Miracast receivers get no action: the data channel is OpenPlay only.

## 6. STRIDE (Quick Send transfer)

Not touching: the Allow button, the 6-digit code, SPAKE2 and the pairing code (`openplay-crypto/src/pairing.rs`), `gate.rs`, `webrtc.rs`, signaling TLS pinning, `PROTOCOL_VERSION`. Any slice that wants to touch one of these stops and becomes an owner decision. No new key or crypto: the bytes ride the DTLS the cast already negotiated; see `docs/crypto.md` for the pairing and pinning this relies on.

| | Threat | Control / where | Residual |
|---|---|---|---|
| **S**poofing | A stranger sends files | Needs an approved session first (`session.rs:162-165`), then a `Files` grant, then a person's Accept per transfer (`transfer.rs:252`, `:320`) | The gate is only as strong as Allow + code, unchanged |
| S | Sender name chosen to mislead ("Mum", "System update", lookalike) | Name already passes `check_name` (`transfer.rs:~266`); shown as "(name chosen by the sender)"; sanitised; file list shown | A convincing name still convinces some people; same residual as the cast prompt |
| **T**ampering | Bytes altered or truncated | DTLS on the channel; SHA-256 and size per file checked before rename (`transfer.rs:385-410`) | Hash is integrity, not authentication (section 3) |
| T | Hostile names: `..`, `/etc/x`, `C:\x`, NUL, `\`, `a:stream`, `CON`, 300 bytes, bidi override, trailing dots/spaces, `.ssh`-style hidden names | `sanitize_file_name` per path component, refuse not repair (`name.rs:26-37`); `choose_destination` re-sanitises (`dest.rs:63-67`); folder root made by `create_dir` | A leading-dot name (hidden file) is allowed by the core? UNKNOWN; the test must pin the answer |
| T | Symlink or planted file in the destination (TOCTOU) | `create_new` never follows a link (`dest.rs:87-104`); `choose_destination` looks at the link itself (`:52-60`); install by hard link, fails if the name exists | Another local process running as the same user can still do anything the user can |
| T | Symlinks in the SENT folder pointing out of it | Skipped by the sender (`symlink_metadata`); a malicious sender is bounded by the receiver's rules, not the sender's | Receiver never creates links |
| **R**epudiation | "I never sent that" | No log of names or bytes. Optional: a count-only line (count, total bytes, device id, result) | Accepted; no audit trail of names |
| **I**nfo disclosure | Names or bytes in logs, `Debug`, crash text | Core's `Debug` impls print `..` (`transfer.rs:88-92`, `:103-107`, `:162-168`); errors hold no name (`name.rs:9`). **Add** a source-scan hygiene test over the new transport code, copying `tests/shared_input_hygiene.rs` (forbidden tokens `tracing`, `println!`, `{:?}`; the module has none of its own tests) | The `files` label and `kind` are logged by length / as checked text only (existing rule) |
| I | Sender leaks files outside its chosen folder | Symlinks skipped; paths are relative components only | A picker mistake by the user |
| **D**oS | Size lie (offer 1 KB, sends 10 GB) | `chunk` fails at the first byte over the announced size, before counting (`transfer.rs:364-378`); `Short` on fewer; total capped at the offer | None beyond the announced size |
| D | Disk fill | Free-disk check before the prompt and per file; total cap; one `.part` at a time | A second process filling the disk |
| D | Stall / flood | `tick` fails a 60 s stall (`:417`); queue over 1 MiB closes the channel (`data_channel.rs:88`); window keeps an honest sender below it | A sender that sends slowly but never stalls ties up the single slot until the person cancels; Cancel must be one click |
| D | Offer bomb (10^6 files, long paths) | 1000 files, 512 KiB offer, depth/length limits, checked before the prompt | |
| D | Second sender during a transfer | `QuickSend::offer` returns `Busy` (`:259`); exclusive consent prompt | The first sender can hold the slot until cancelled |
| **E**oP | A received file runs | Never opened, never marked executable, no preview, `.part` hidden until verified | The user may open it themselves; the prompt says what it is |
| E | A `Files` grant used as general file access | A grant only enables the `files` channel; one transfer per Accept; "always" never skips the transfer prompt (`ability.rs:43`, core) | |
| E | Path escape via folder structure | per-component sanitiser; owned root created by us; depth limit | UNKNOWN until the hostile-folder test exists |

## 7. Test plan (tiers per `docs/testing.md`)

- **Tier 1 (unit, in `openplay-abilities`)**: frame encode/decode (round trip, unknown type byte, truncated, oversize, bad JSON); offer reassembly caps; folder path sanitiser per component (list of hostile names above, run through the real `QuickSend::offer`); window accounting; the sender and receiver engines over a **fake channel** (both ends in one test, like `tests/shared_input.rs`); cancel from either side at each state; size lie; short file; wrong hash; stall via `tick`; second offer `Busy`; `Files` grant removed mid-transfer; disk-full simulated by a limit hook; the hygiene source scan. **The "test for a hostile file name"** required by the issue is a unit test of the whole path (offer with `../../etc/x`, `a/../../b`, `C:\x`, `con.txt`, NUL, 300 bytes, bidi): nothing is written outside the temp base, assert the directory listing is empty or contains only allowed names.
- **Tier 2 (in-process loopback, `openplay-pipeline/tests/`)**: copy the pattern of `data_channel_loopback.rs` (two `webrtcbin`s, sound-only sender, real `ReceiverPipeline`, in-process signaling): real `files` channel, a few MB with several files, a 5 MB single file, cancel mid-file, the receiver closing the channel, slow writer (sleep in the writer) proving the window keeps the queue under 1 MiB (the channel must NOT close), an unallowed label closed. Needs the `nice` plugin and `sctpenc`/`sctpdec`.
- **Tier 3 (manual, one machine, log kept, no fixtures committed)**: a generated 2 GB folder (script writes files with `head -c` from `/dev/urandom` into a temp dir outside the repo), loopback transfer through the real apps on one machine, `sha256sum -r` before and after, peak memory (`/usr/bin/time -v`) and time. The log goes in the PR description, not in the repo.
- **Tier 4**: two Linux machines per `docs/two-machine-test.md` (the cast itself is still unconfirmed on two machines, `docs/testing.md`; Quick Send inherits that). Done when a 2 GB folder arrives intact, with the log and a photo, as that doc asks. **Not done.**
- **Cannot be tested here**: real throughput over a real network, behaviour of `sctpenc`/`sctpdec` under 2 GB, macOS and Windows Downloads and file semantics, FAT/exFAT without hard links, Flatpak sandbox, touch targets on a real touch board, anything with a real person pressing Accept.

## 8. Slices (each one PR, a few hours of agent work)

1. **Wire and engines over a fake channel** (`openplay-abilities` only, `quick_send/`): frame codec, receiver engine (reassemble offer, drive `QuickSend`, write via the dest helpers, window and acks), sender engine (hash, walk without links, send with window), fake channel pair, core change for folder paths (`FileOffer` directory path, `dest.rs` folder root), `Limits` changes, hygiene scan. Must not touch: any app crate, `openplay-pipeline`, `openplay-protocol`, `gate.rs`, `openplay-common`. Tests tier 1.
2. **Real data-channel adapter and loopback** (`openplay-pipeline` plus a small adapter in `openplay-abilities` or the pipeline crate; UNKNOWN which side owns the trait, decide in the PR: prefer a `Channel` trait in abilities, an impl for `DataChannel` in pipeline, so abilities does not depend on GStreamer): tier 2 loopback test. Must not touch: `webrtc.rs`, receiver/sender apps, `data_channel.rs` behaviour (additive only).
3. **Receiver wiring and prompt** (`openplay-receiver` `net/` for the `Abilities` instance, `files` accept rule over shared state, ability handler replacing `unsupported_reply` for `files` only; `window/` for the new page; `openplay-common` Downloads helper and free-space check). Touches `net/session.rs:161-170` and `:238-246`, which are session code, not `gate.rs`; any edit to `gate.rs` is stopped and flagged (D8). Must not touch the cast prompt text, Allow or code logic. Tests: receiver `net/tests.rs` style unit tests plus a window test that draws a frame.
4. **Sender picker and progress** (`openplay-sender` `casting/openplay/session.rs` for the command and the `files` channel after `grant`, `app/` for the action and view). Must not touch `handshake.rs` (the proof), AirPlay or Miracast code.
5. **Hardening and the runs** (tests and docs only): hostile-folder tests, tier 3 log for 2 GB, update `docs/protocols.md` (the `files` kind and frames; the "no ability uses them yet" status line), `docs/features-map.md`, `docs/testing.md`, `docs/two-machine-test.md` addendum, and the tier 4 two-machine run (a person with two machines; I cannot do that).

Slices 3 and 4 can run in parallel after 2 (disjoint crates). Slice 1 first: it is the largest and nothing else can start without its frame types.

## 9. Decisions for the owner

- **D1 was decided on 30 December 2026: B is built as well as A.** `SessionRequest.files_only`, no `PROTOCOL_VERSION` change; the intent is shown on the Allow prompt and the receiver holds the session to data channels. What follows is the question as it was asked.
- **D1. Standalone files-only session (option B) or only within a live cast (A)?** Recommend A for v1; B later, because it needs an intent signal on the Allow prompt (`gate.rs` / `window/prompt.rs`) and a no-video session that is untested.
- **D2. One prompt or two?** Two (ability grant, then the transfer) needs no wire change. One would need a payload on `request` and a `PROTOCOL_VERSION` 4. Recommend two.
- **D3. Max total size and file count.** Recommend 4 GiB and 1000 files (core defaults 2 GiB and 100 are tight for the issue's own goal). Lower is safer for disk; the free-space check is the real guard.
- **D4. Subfolder.** Recommend `Downloads/OpenPlay/`, so a received file is never mixed with the user's own and "never overwrite" is easy to explain.
- **D5. Flatpak.** Recommend Quick Send off in the Flatpak build until a portal-based destination exists; `--filesystem=xdg-download` is the owner's call.
- **D6. "Show in folder".** Recommend not in v1 (copyable path only), opening a folder is a new action driven by received data.
- **D7. Quick Send on the PC app Share page?** Recommend yes after slice 4, on the same receiver row, but only where a live OpenPlay cast exists.
- **D8. Anything touching `gate.rs`, `webrtc.rs`, or the Allow/code rules.** None proposed. If slice 3 finds it needs one, stop.
- **D9. Per transfer, not per file.** The core is per transfer (`transfer.rs:320`); recommend keeping it. Per file would make a folder unusable.
- **D10. New dependency for free-disk check** (`libc`, `rustix` or `fs4`; each needs `cargo deny` and an MSRV 1.88 check).

## 10. What could not be verified

- That any of this works: nothing was built or run for this note, and the core has never moved a byte between machines.
- Real data-channel throughput with `sctpenc`/`sctpdec` at 16 KiB messages, and whether a 2 GB transfer finishes in minutes or tens of minutes.
- Whether `webrtcbin` exposes a buffered-amount-low callback (the module does not).
- Whether a receiver copes with a session that has no video, and whether "Sound Only" is user-reachable (`CLAUDE.md` says planned, the sender code has a `Media::Sound` path).
- How the sender UI sends a command into a live session (`control.rs`), and the exact touch-target sizes.
- Whether the core's sanitiser allows a leading dot (hidden names); the new test must decide.
- macOS and Windows Downloads behaviour (crate docs only), FAT/exFAT without hard links, the Flatpak sandbox.
- Whether an unknown extra JSON field on an ability message is ignored by every older build (there is no `deny_unknown_fields` near `message.rs:276`, but this was not tested), which is why no payload is proposed there.
