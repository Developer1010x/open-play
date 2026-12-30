# openplay-airdrop

The receiving side of the AirDrop file protocol **above the radio link**, in the open
"Everyone" mode only. A library with one hand-run example; no app calls it yet.

**Never tried with an Apple device.** Every test is in one process, against a small
sender written for the tests from the same understanding of the protocol. Do not call
it working.

**It needs an AWDL link, which OpenPlay does not provide off macOS.** An iPhone looks
for AirDrop receivers only over Apple's own radio link (AWDL), never over ordinary
Wi-Fi. This crate serves on whatever network interface its caller names:

| System | Interface | State |
|---|---|---|
| macOS | `awdl0` (the system's own AWDL) | The probe starts and registers there (see below). Whether an iPhone lists it is **unknown**: no report exists of an iPhone on iOS 26 or later listing a third-party receiver on a Mac. |
| Linux | the interface of a separate AWDL program (it needs a Wi-Fi card and driver with monitor mode and frame injection) | NOT VERIFIED: nothing here was run on Linux. |
| Windows | none known | Written to build there (every platform call is gated); NOT VERIFIED, never built or run on Windows. |
| Tests | loopback | Run on one Mac. |

## What it does

- **mDNS** `_airdrop._tcp` with a random 12-digit service id and the TXT key `flags`
  (`src/advertise.rs`). Off macOS it is `mdns-sd` limited to the named interface. On
  macOS our own sockets cannot publish over AWDL, so `/usr/bin/dns-sd -includeAWDL -R`
  runs while the receiver lives; calling the system's DNS-SD API directly is a follow-up.
  A small `/bin/sh` between the two ends `dns-sd` when the receiver's process is gone,
  also after a kill that runs no destructor. If that shell itself is killed, `dns-sd`
  stays until someone ends it (`pkill -f 'dns-sd -includeAWDL -R'`).
- **HTTPS** (rustls, a self-signed certificate the caller passes in;
  `CertificateManager::server_config` of `openplay-crypto` fits) on every address of the
  named interface and on no other: `POST /Discover`, `/Ask`, `/Upload`, several on one
  connection, bodies as binary property lists. The body of `/Ask` comes from a stranger
  before any consent, so it is read by our own reader with a fixed budget
  (`src/bplist.rs`: 4096 objects, 8 levels); the `plist` crate only writes our answers.
  The body of `/Discover` is never parsed.
- **`/Ask` is the consent step.** It gives the caller a `Question`. Its `text()` is the
  only way to read what the sender chose: the name the sender gave itself, in quotes it
  cannot close and labelled "(name chosen by the sender)", the sender's address, the
  count, and the first 10 checked file names ("and N more" after that; a folder is
  marked "folder, contents not listed"). It waits for `accept()` or `refuse()`.
  **No timer accepts**; the time limit (2 minutes) only refuses. One question at a
  time: a second offer is told busy, also while an accepted upload is awaited or
  running. After a refusal, or a question nobody answered in time, the same address is
  refused without a question for 30 s, and after any question nobody gets a new one for
  3 s. A sender that leaves while its question is open has it taken down at once and
  gets nothing, whatever is answered afterwards.
  An offer does not say how large it is (see the table), so the question shows the
  most that would be taken instead of a size.
- **`/Upload`** is a gzip cpio archive (our own reader, `src/cpio.rs`), unpacked as it
  arrives and never held in memory. It is taken only from the address whose offer was
  accepted, once, within 60 s.
- **"Everyone" mode only.** No Apple identity, no Apple ID certificate, no contact
  hashes, no validation record: `/Discover` is answered the same for everyone and the
  body of its request is not used. "Contacts Only" is not built and is not planned.

## What a hostile sender cannot do

| Attack | Rule | Where |
|---|---|---|
| Send without consent | No byte of an upload is read without an accepted `/Ask` from the same address; a permission is used once | `gate.rs`, `server.rs` |
| Send other files than shown | A file entry must be a file of the accepted offer, by exact name, once; a folder of the offer becomes a new folder | `upload.rs` |
| Leave the folder | Absolute paths, `..`, `.`, empty names, backslashes and drive letters are refused; every name goes through Quick Send's `sanitize_file_name` | `upload.rs`, `message.rs` |
| Plant a hidden file | No name may start with a dot, in the offer or inside a folder (so a folder holding `.DS_Store` fails as a whole) | `message.rs`, `upload.rs` |
| Links and devices | Anything that is not a plain file or a folder ends the transfer | `upload.rs` |
| Overwrite a file | Files are written to hidden `.part` names and moved with Quick Send's `install`, which never overwrites and never follows a link; a received folder is always a new folder | `upload.rs` |
| Fill the disk or memory | 2 GiB in all (packed and unpacked), 100 files and 100 folders, 16 levels, 1024-byte paths, 200 unpacked bytes per packed byte after the first 1 MiB | `limits.rs`, `upload.rs` |
| Leave half a transfer | A failed upload removes its half files, the folders it made and, if moving into place fails partway, the files already moved. Half files of a run that was killed are cleared at the next start once they are older than the longest upload plus 10 minutes. They are named `.openplay-airdrop-<mark>-<n>-<i>.part`, a shape Quick Send's own clean-up never matches, as ours never matches Quick Send's | `upload.rs`, `server.rs` |
| Oversized or odd requests | Head 8 KiB and 48 headers, `/Discover` 64 KiB, `/Ask` 512 KiB and 100 entries, a length given twice or with chunking is refused | `http.rs`, `message.rs` |
| A small property list that unfolds into gigabytes | Every object reached counts against 4096, every string byte copied against twice the body's size; `/Discover`'s body is not parsed | `bplist.rs` |
| Hold connections | 16 connections, 2 from one address, 32 requests and 2 hours for one connection; 20 s for the TLS handshake and for a small body, 60 s for a request head, 20 s of silence or 1 hour in all for an upload | `server.rs`, `limits.rs` |
| Fake a name | The sender's name passes `check_name` (no line break, hidden or direction-changing character, 64 characters); its own `"` and `\` are escaped; the label cannot be left out by a caller | `message.rs`, `gate.rs` |

Nothing received is opened, run or previewed, and a saved file is owner-only and not
executable on Unix. No event holds file bytes, the crate writes no log, and the `{:?}`
form of an event or a request note holds no address, name or path.

One weakness to know: the protocol has no token that ties an upload to its offer, so
the tie is the sender's address. Another device that takes over that address within
the 60 s could upload in its place, but still only the announced names.

## Where each fact comes from

Nothing here was captured from a device. **PAPER** marks facts reported from two
published analyses, "Protocol Prying" (arXiv 2606.26967, on iOS 26.3) and the AWDL
paper (arXiv 1808.03156); they were passed on to the author of this crate, who had no
network access and did not re-read them. **FROM MEMORY** marks facts from the author's
memory of public descriptions of the protocol. No code of another project was copied.

| Fact | Source | A run with a real iPhone must confirm |
|---|---|---|
| Service `_airdrop._tcp`, on the AWDL interface, IPv6 link-local | PAPER | that the iPhone lists the receiver at all |
| TXT `flags` bits: 0x01 links, 0x02 DVZip, 0x04 pipelining, 0x08 mixed types; macOS advertises 0x3fb; without 0x02 the sender uploads gzip | PAPER | that `flags=136` (0x08 and 0x80) is accepted and gives a gzip upload |
| Bit 0x80 means "answers `/Discover`" | FROM MEMORY | whether it is needed, or harmful |
| The instance name is 12 hexadecimal digits | FROM MEMORY | that this form is accepted |
| TLS with a self-signed certificate; Apple's port is 8770, any port in the SRV record should do | PAPER | that an ECDSA P-256 certificate is accepted (ours is; an RSA one may be needed), and a port other than 8770 |
| "Everyone" mode needs no peer authentication | PAPER | that the iPhone shows a receiver that sends no identity record |
| `/Discover` (optional), `/Ask`, `/Upload`, on one connection, binary property lists | PAPER | the order, and whether `/Discover` is sent |
| Upload is cpio "newc", gzip unless DVZip was advertised | PAPER | the format (the old character format is read too) |
| Keys read: `SenderComputerName`, `Files` with `FileName`, `FileBomPath`, `FileIsDirectory` | FROM MEMORY | every key name and type; whether `FileBomPath` is `./name` |
| Keys answered: `ReceiverComputerName`, `ReceiverModelName`, and for `/Discover` `ReceiverMediaCapabilities` (`{"Version":1}`) | FROM MEMORY | that these answers make the iPhone go on |
| An offer carries no size | FROM MEMORY | whether a size key exists, so the question can show it |
| An offer may carry links (`Items`) instead of files | FROM MEMORY | not built: an offer with no file is refused with 400 |
| Paths in the archive start with `./` and match the offer | FROM MEMORY | the paths, for one file, several files and a folder |
| The upload body is chunked and may ask `Expect: 100-continue` | FROM MEMORY | both are handled; which is used |
| Statuses: refused 403, busy 503, cooldown 429, no answer 408 | our own choice, UNKNOWN on the Apple side | which status makes the iPhone show "Declined" and not an error |
| macOS hands AWDL traffic only to a socket with option 0x1104 at `SOL_SOCKET` (believed `SO_RECV_ANYIF`) | PAPER; **not in the macOS SDK headers on the build machine**, so unconfirmed; a test shows the kernel takes the option | that a connection from the iPhone reaches the listener |
| A program must publish with `kDNSServiceFlagsIncludeAWDL` to be seen over AWDL | CHECKED: `dns-sd -H` on macOS lists `-includeAWDL`, and a browse on the same Mac showed the probe's service on `awdl0` | that the iPhone sees it |
| An iPhone starts looking only after a Bluetooth exchange, and the Mac's AWDL must be awake | FROM MEMORY | whether a receiver with no Bluetooth part is ever asked |
| The Mac's own AirDrop may use port 8770 on `awdl0` | FROM MEMORY | if the probe cannot listen, give another port |

## Try it on a Mac with an iPhone

The outcome of this test is unknown. It may well be that the iPhone never lists the
receiver; that result is worth recording too.

1. Make a folder for the files: `mkdir -p ~/Downloads/airdrop-probe`.
2. On the Mac, set AirDrop to "No One" (Control Centre, AirDrop), so that the Mac's own
   AirDrop is not what the iPhone finds. Keep Wi-Fi and Bluetooth on.
3. In the repository run
   `cargo run -p openplay-airdrop --example airdrop_probe -- awdl0 ~/Downloads/airdrop-probe`.
   It prints the service id, the address it listens on and any warning. If it cannot
   listen on port 8770, add another port as a third argument (0 takes any free one).
4. On the iPhone: Settings, General, AirDrop, "Everyone for 10 Minutes".
5. On the iPhone open a photo, press Share, then AirDrop, and look for "OpenPlay".
6. If it is listed, tap it. The terminal prints the offer; type `y` and Enter to accept
   or `n` and Enter to refuse. Every request is printed with its status.
7. Write down what happened: was it listed; which requests were printed; did the file
   arrive in the folder with the same size; what the iPhone showed on refusal. Keep
   the terminal output. Until such a record exists, this crate stays "never tried".

To see whether the Mac itself publishes the service, run in a second terminal
`dns-sd -includeAWDL -B _airdrop._tcp local` while the probe runs.

## Not built

Links and other items that are not files; DVZip uploads; "Contacts Only"; the
Bluetooth part; the AWDL link itself; sending; any use from the OpenPlay apps; the
system DNS-SD API on macOS (the `dns-sd` program is used instead).

## Layout

| Name | What it holds |
|---|---|
| `src/` | The library: see [its README](src/README.md). |
| `tests/` | The receiver against a minimal sender in one process: see [its README](tests/README.md). |
| `examples/` | The hand-run probe: see [its README](examples/README.md). |
| `Cargo.toml` | The crate's manifest. |

Check it with `scripts/check openplay-airdrop`.
