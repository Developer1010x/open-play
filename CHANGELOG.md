# Changelog

All notable changes to OpenPlay. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

**How to read this:** an entry says what was *built*. It does not say a feature
works unless it says it was tried, and where. The README's Status table is the
current word on what has been confirmed on real hardware. A release's section is
copied into the GitHub Release by `.github/workflows/release.yml`, so write each
line as something a person who does not read the code can understand.

## [Unreleased]

Everything below is on `master` and is **not in any release yet**. When the
version is chosen, move these lines under `## [x.y.z] - date` (see
`docs/releasing.md`).

### Added
- **Android receiver: Allow and the 6-digit code, run against a Rust sender on a desktop JVM (built; no app, no screen, never run on Android).** A new `android/core-crypto` module calls the real Rust pairing code through the JNI library and keeps remembered senders in the same `paired-senders.json` file format as the Linux receiver (mode 0600). `ReceiverSession` in `android/core-net` connects the signaling server to the gate on one thread. `scripts/android-pairing-interop` shows, on one machine over loopback: Allow and the shown code let a Rust sender in, and the sender checks the receiver's proof; a wrong code is refused, and so is a second guess after a wrong one on the same Allow; a second sender gets busy; a remembered sender skips the code but still needs Allow. The gate's on-screen status no longer prints the code when written to a log. Refs #187
- **Android: the ability rules in Kotlin (built and unit tested on a desktop JVM; no app, nothing run on a phone).** New module `android/core-abilities`, the shared base for Quick Send, Shared Clipboard, Pick Up, Notice Sync and touch control on Android: the ten abilities and their names on the wire, per-device permissions (this session by default, "always" only for links and files and only for a remembered device), and the one permission question at a time, where an answer counts only for the question it answers and a second request gets Busy. The rules are the Rust ones: a Rust test writes them to `fixtures/abilities/` and the Kotlin test replays them, so a change on one side fails the other. The phone's own clipboard, notifications and input are interfaces only. Refs #195 #196 #197 #198 #199
- **Android core: Shared Clipboard and Quick Send on the data channels, in Kotlin (built and unit tested on a desktop JVM; no WebRTC, no app, nothing run on a phone).** New Gradle module `android/core-links`: the frames of the `clipboard` and `files` data channels, both ends of each (the clipboard rules, the Quick Send sender and receiver with the transfer rules, file name sanitising, and a folder sink that never overwrites), with every Rust limit enforced on the receiving side, driven through a `DataChannel` interface the app will implement over its WebRTC library. Clipboard text, file names and file bytes are never in a `toString`, an exception message or a log. The shared vectors in `fixtures/links/` are written by a new Rust test (`cargo test -p openplay-abilities --test links_fixtures`) and replayed by the Kotlin tests, including whole transfers between a Rust sender and receiver, so a change on either side fails. No wire change. Refs #195, #196
- **Shared Clipboard: Stop is there from Allow, text with a line break is shown, and the internet is mentioned (built and unit tested, not tried on a real desktop).** The receiver shows the permission, with Stop, as soon as Allow is pressed and not only when the sender opens its channel. Text from the other device that contains a line break (what a terminal runs when pasted) now shows its first line and a warning; single-line text is still not shown, as it may be a password. When a cast comes through the relay, the receiver's question and the sender's clipboard line say that clipboard text crosses the internet. Refs #97
- **Shared Clipboard no longer loses text on Wayland or overwrites a newer copy (built and unit tested, not tried on a real desktop).** Text from the other device is put on the clipboard only while the window has focus, so the notice "was put on the clipboard" is true. Text that waited more than 60 seconds is dropped with a sentence instead, because it would replace something copied since. Refs #97
- **Reach through a relay (EXPERIMENTAL, off by default; built, never tried between two networks):** cast to a screen on another network without a VPN. You run a small server yourself, `openplay-relay`; the receiver shows a short Reach ID, and the sender types it under "Reach ID...". An ID works for one cast and 15 minutes. The relay passes on the usual encrypted connection and cannot read it. The Allow prompt says that the request came through a relay, and the 6-digit code is needed every time. The video does not go through the relay: if the two computers find no direct way, the cast ends and points to the VPN way. No relay and no STUN server is built in, and a cast on your own network never contacts one. Tested only inside one computer. Refs #99
- **iPhone and Mac receiving: the PIN now really stops a device that does not know it.** UxPlay 1.73.7 served `SETUP`, `RECORD`, `/fp-setup` and the other session requests to any connection, PIN or not, and crashed on pairing steps sent out of order. The new `patches/uxplay/0003-openplay-require-pairing.patch` refuses (470) everything but the PIN pairing steps on a connection which has not paired, never serves legacy `/pair-setup`, and fixes the crashes; patch 0002 now moves the event pipe to a close-on-exec descriptor. Shown with a crafted local client against the real UxPlay binary (11 session requests answered 200 and 4 crashes before; 21 of 21 checks passed after), not with an Apple device. Switching receiving off and on no longer resets the wrong-code count or its wait; the code file is removed once UxPlay confirms the code, and leftover code files are cleaned up at start; UxPlay is also looked for in `/usr/lib/openplay/uxplay`, where the .deb puts it. The .deb now says its UxPlay is modified and ships the patches. After a security review, 0003 also refuses to run without `-reg` and trusts at pair-verify only keys paired in the same run (a self-made key used to get through), and an unpaired client can no longer keep every other device out with a `409` by holding a connection open (shown with a crafted client: before, `SETUP` `200` after a fresh key's pair-verify, and `409` for a second device; after, `470` and `200`). Pair-setup-pin step 1 no longer fails about 1 time in 128 (UxPlay's random salt or verifier with a leading zero byte), which counted as a wrong code and broke a real pairing as often. Refs #98
- **iPhone and Mac receiving: OpenPlay picks the PIN, shows it large, limits guessing, and no longer trusts UxPlay's output.** UxPlay's own code, a new one for each try, was refused twice by an iPhone (AirPlay/1005.13.1) on 22 Dec 2026, while a fixed code was accepted. OpenPlay now picks a code (0001 to 9999) for each run of UxPlay, passes it in a startup file only this user can read, and shows it only after UxPlay confirmed that exact code; otherwise UxPlay is stopped. Events (wrong code, paired, mirroring started or ended) come from a new patch, `patches/uxplay/0002-openplay-event-channel.patch`, which writes fixed tokens to a pipe only OpenPlay reads: UxPlay's stdout carries text a device chooses (request headers, the pairing user string, the device name), and a device could print fake lines into it, so it is no longer read at all, and no device name is shown. After 3 wrong codes UxPlay is stopped at once and started with a new code after 2, 4, 8, 16, 32, then 60 s ("Too many wrong codes. A new code in N s."); a restart because a device left keeps the count, and the wait shortens only after 30 minutes with no wrong code: at most 3 guesses a minute in the steady state. The code is shown in the middle of the screen while a device asks for it (it was the last line of the waiting page and a laptop screen cut it off), and counting goes on while an OpenPlay cast plays and on the PC app's Share page. Rebuild UxPlay with `scripts/build-uxplay`: an unpatched build is stopped after 10 s. Built and unit tested with a fake UxPlay; the patched UxPlay was only smoke-tested with no Apple device. Refs #98
- **Keyboard shortcuts you can change, an opening animation, an app icon in seven colours and a bigger tray menu (built and unit tested; not tried on a real screen, the tray not on a real Linux desktop).** One table of actions for the PC app, the sender and the receiver, kept in `config.toml` under `[shortcuts]`, with a Settings page to change, reset or reset all of them; a key already in use is refused and named, and a bad entry falls back to its default with a warning. F11, F, Esc and S work as before. No shortcut can allow, accept, remember a device or enter a code; while such a question is on screen Esc says no, Tab reaches the no button and Enter and Space press only that, and a locked room screen keeps its own keys. The settings page writes only what was changed, in one step, and shows keys set by an administrator as read only. The opening animation lasts under a second, runs behind a window that already works, ends on any key, click or touch, never takes the tap meant for a prompt, and is off with "Less motion" (`reduce_motion`); the desktop's own reduced-motion setting is not read. The icon colour (`icon_colour`, default "Indigo and amber", now also the installed icon) is used in the window, the animation, the window icon and the tray, and on Linux for the launcher through a file in `~/.local/share/icons` that is only written for a non-default colour and never replaces a file that is not OpenPlay's. The Linux tray adds Stop casting to each receiver and Stop all, Disconnect each sender, Mute, quality and computer sound for the next cast, pausing notifications, Settings and the shortcut list. A selected receiver now also says "Selected", and a button that is on has a wide light edge.
- **Colours and buttons that work with colour blindness.** Allow and Deny were green and red, which look almost the same to many people. Yes is now cyan and no is orange red, with a tick and a cross; start and stop have a triangle and a square. Text on buttons, small text and the edges of checkboxes are easier to see. A test simulates the three kinds of colour blindness and fails if two status colours look alike. Checked by simulation, not yet by people with colour blindness.
- **Shared Clipboard during a cast, on demand (#97, built and tested in one process, not tried between two machines).** "Share clipboard" on a live OpenPlay cast asks the receiver, where a person presses Allow for that cast only. After that each side sends its text only when its own "Send clipboard" button is pressed, and either side can press Stop. Off by default, text only, control characters refused, nothing logged. "Text from X was put on the clipboard" stays until it was on screen in a focused window, and only one text is written to the clipboard per frame. The app and tray say "A device is waiting for an answer" only for a question the window would show. A board in room mode does not share its clipboard, because text would stay on it for the next guest. The question uses the same one slot as the other prompts: it never replaces one on screen, its buttons wait 0.8 seconds, and an answer names the question it was for. **Not built:** automatic sync on KDE, and seeing the mark a password manager puts on a copied password, so both "Send clipboard" buttons say that they send whatever is copied, passwords included. Refs #97
- **The Linux sender keeps the computer awake while it casts.** The desktop's idle lock stops screen capture, so a cast ended after a few minutes with nobody at the keyboard (seen on 18 Dec 2026 on Ubuntu 26.04 with GNOME, 5 minutes and 10 seconds into a cast to a Mac). The sender window and `openplay cast` now ask the desktop not to go idle from the first cast to the last, through `org.freedesktop.ScreenSaver`. Locking by hand still works and still stops the capture. Unit tested; a full cast with it has not been run yet, KDE has not been tried, and macOS and Windows are not covered. Refs #87
- **Receiver prompts can no longer be swapped under a tap (Quick Send fix, built and unit tested, not tried on two machines).** The cast prompt, the code, "send you files?" and "accept these files?" now share one place on screen: a visible question is never replaced by another, its buttons stay off for a moment when it appears, and an answer counts only for the question or offer it was given to. #96
- **Live captions, the speech provider (built behind the receiver feature `captions-whisper` and the app feature of the same name, off by default and in no release build; needs cmake and libclang to compile):** captions can now be switched on with a real engine (whisper tiny, on this computer only). Sound goes through a silence gate, 5 second windows every 4 seconds, repeated words are dropped, and captions switch off with "Captions need a faster computer" if the computer cannot keep up. With no model file the "Download model" step shows; after the download, switching captions off and on starts them. Tried only with test engines and, once on one Linux machine, a real model on one 11 second speech clip; no real cast, no real screen, no touch board. Refs #117
- **Live captions, slice 4 (built behind the Cargo features `download` and `captions-download`, off by default, dormant: no caption engine is wired to the app):** a "Download model" step for the speech model. The window shows "Captions need a speech model (78 MB, downloaded once from Hugging Face)" with a "Download model" button, a second "Download" click to confirm, a progress bar, Cancel and Retry; nothing downloads by itself or when captions are turned on. The file must be exactly the pinned size and SHA-256 or it is thrown away. Tested against a local test server; one real download of the 78 MB file was run once on one Linux machine and matched the pinned hash. Not tried on a real screen or touch board. Refs #117
- **Live captions, slice 3 (built behind the receiver feature `captions`, off by default, dormant: no speech engine exists):** a runner thread, a hub that keeps captions on one tile at a time and drops them with the tile, and a Captions toggle with a labelled text band, not offered in room mode. The app gives it no engine, so nothing shows. Tried only with a test engine, in-process tests and a one-machine sound loopback; no real recognition, no real cast and no touch board. Refs #117
- **Live captions, slice 2 (built, not wired to anything):** the receiver's audio chain now has a closed-by-default tap (`AudioControl::set_caption_tap`) which hands mono 16 kHz samples to a callback, taken before volume and mute, on its own leaky branch. Nothing calls it yet, there is no caption engine behind it and no window. Tried only in an in-process test on one machine. Refs #117
- **Android design note, both roles (docs only, nothing built):** `docs/android-receiver-design.md` now covers phones and tablets as receivers and senders, with smart boards as a receive-only build, the sender's consent, pinning and capture risks, and a new slice plan. No Android code exists.
- **Firewall help for "Receive from iPhone or Mac" (Linux only, built, never tried on a real firewall):** when ufw or firewalld seems to be running, the receiver shows the exact commands for UxPlay's ports (TCP and UDP 47000 to 47002, from the private network of the default-route connection only; the ufw rule is tied to that connection) with a Copy button, an "Open the firewall for me" button that runs them through `pkexec` (the system password window) and an "Undo" button that is enabled only after Open worked in that run. Nothing runs unless a button is pressed, and "The commands ran" is not shown as proof that the phone can connect. Tested only with a fake runner: no real `pkexec`, `ufw` or `firewall-cmd` was run, and firewalld, other firewalls, IPv6 and desktops without a polkit agent were not tried. Refs #98
- **UxPlay now pairs with a PIN, and the receiver gives it fixed ports.** UxPlay 1.73.7 refused every PIN pairing ("client_proof_len 20 invalid": a length check wants 64 bytes, SHA-1 SRP gives 20). `scripts/build-uxplay` now builds a copy with `patches/uxplay/0001-accept-20-byte-srp-proof.patch`; `third_party/` is untouched. The receiver starts UxPlay with `-p 47000` (TCP and UDP 47000 to 47002) and shows a one-line firewall hint under the checkbox. A device on a firewalled machine needs those ports allowed from the home network, both protocols. Tried on 16 Dec 2026 with one iPhone, through the checkbox: PIN shown, the iPhone paired, mirrored, and audio and video played, a little laggy (the picture window reported dropped frames). One device, one run, one machine; Macs and other iPhones not tried. Refs #98
- **Receive from iPhone or Mac, opt-in (built, never tried with an Apple device):** the receiver (Linux only) can start the vendored UxPlay when "Receive from iPhone or Mac (AirPlay)" is ticked on the waiting page. It is off at every start and only drawn where a `uxplay` binary is found. UxPlay shows video in its own fullscreen window, not inside OpenPlay's. **This is not the Allow prompt:** UxPlay cannot ask a person per connection, so a new device types UxPlay's 4-digit PIN, which OpenPlay shows on the receiver screen, and the PIN is asked again only for a device not registered during this run; that this is enforced has not been shown with an Apple device. OpenPlay's own Allow and 6-digit code are unchanged and do not apply to Apple devices. Findings and limits in `docs/uxplay-wiring.md`. Refs #98
- **Remote View window, view only** (`openplay view [host:port]`, and a "Remote view" tab in the PC app; slice 2 of #113). It shows another computer's VNC screen with a banner "Viewing <host> (view only)" and a Disconnect button on every page while connected. Nothing connects until you press Connect; a VNC password is sent only if you tick "Use a VNC password" (weak, not encrypted), and a server that needs no password is refused unless you tick "Allow a computer with no password". It sends no key, mouse or clipboard: controlling the other computer is not built. Tested against a scripted server only; **never tried against a real VNC server or on a touch screen.** Refs #113
- **Live captions, core only (built, not wired, no real recognition):** a new `openplay-captions` crate with the engine interface and a test engine, a check that a captions model file is exactly the pinned file (size and SHA-256) before it can be loaded, a cleaner for caption text (hidden and direction-changing characters removed, length caps), a bounded audio queue that drops the oldest sound, and a watchdog for a recogniser that is too slow. No speech engine, no model download, no pipeline tap and no screen text exist yet, and neither app calls it. The model hashes are copied from the design note and were not recomputed from a real download. Refs #117
- **Touch screens, desktop apps (built, not tried on a touch screen):** the sender now switches to finger sized buttons, checkboxes and sliders from the first touch it sees and shows a number pad for the approval code (the code is still typed and sent as before); "Remove" on a receiver is a full size button; the receiver has a "Fill screen" button as the tap way to what a double tap does, and drawing makes no ink while two fingers are down. The Allow, Deny and code steps are unchanged.
- **Camera Link, rules only:** the session rules for using a phone as this computer's webcam (explicit Allow each time, one phone at a time, a "camera is on" indicator, stream limits, a stall watchdog, and a policy that only opens the virtual camera device you chose). No Android app or network part exists yet, and nothing has been tried with a real camera. Refs #115
- **Notice Sync, rules only** (`openplay-abilities::notice_sync`): the checks for showing a phone's notifications on the computer. It needs the Notices permission and a per-app allow list (nothing allowed by default), strips hidden and direction-changing characters, limits length and rate, keeps a bounded queue, and handles replace and dismiss. There is no Android app, no connection and no screen for it yet, so nothing shows a notification today. Refs #116

### Added
- **View-only VNC client core** (new crate `openplay-vnc`, slices 0 and 1 of the
  Remote View card #113, design in `docs/vnc-design.md`). It connects to a VNC
  server over any stream and decodes the screen into a picture. It sends no
  keys, mouse or clipboard, and refuses VNC password login unless the caller
  opts in. Built and tested against a scripted server inside the test suite;
  **not tried against a real VNC server.** The PC app's Remote View window uses it (see below).

- Receivers you add by address are now remembered, so they are still in the list after the sender restarts, and each one has a "Remove" button. Only the name, address, port and protocol are saved: never a code or a fingerprint, so a remembered OpenPlay receiver still asks for Allow and then the 6-digit code. Built and unit-tested; not tried through a real restart on a desktop.
- **Quick Send, first slice (card #96):** the rules for receiving files, in `openplay-abilities`
  (`quick_send`): a strict file-name check, a destination that never overwrites and never
  leaves the chosen folder, and a one-at-a-time transfer that needs a person's Allow each time
  and checks size and SHA-256 before a file is put in place. Built and unit-tested only: no
  network transport, no window, never tried between two machines, no large-file run.
- Shared Clipboard, first slice (#97): the rules only, in `openplay-abilities`. Off by default; text only with a size limit; copies marked secret by a password manager are never sent; text from the other device is not sent back; rate limited; asked for once per session. Built, not tried: it reads no real clipboard, has no screen and sends nothing over the network yet.

### Changed
- **Quick Send: a device that takes back its "send you files?" question three times in one cast is not asked about again in that cast.** Built and unit tested. #96
- **CI now builds and tests every crate on Windows**, with the same GStreamer
  version the Windows installer ships. Before, it only compiled the crates that
  need no GStreamer there, and ran no test.

## [0.2.0] - 2026-12-20

### Added
- **macOS `.dmg` build script and a manual dry-run workflow** (`packaging/build-dmg.sh`,
  `macos-dmg.yml`), with GStreamer bundled. Ad-hoc signed only, not
  notarised. The workflow has built it on a CI Mac and a smoke check passed;
  nobody has installed it on a clean Mac or seen a cast.
- **Release pipeline, rest of it:** a daily nightly build of `master` (kept 14 days
  as a workflow artifact, not a release), a Flatpak bundle workflow, and
  `scripts/release-notes` for draft notes. The Flatpak workflow has never run;
  nothing says the Flatpak works.
- **CI image, dev container, UxPlay build.** A Docker image with GStreamer
  and Rust preinstalled (`docker/ci/`, built by a new workflow, not used by CI
  yet), a `.devcontainer/` for contributors, a workflow that builds the bundled
  UxPlay and keeps the program as a download, and the `.deb` now includes UxPlay
  when it was built. Nothing in OpenPlay starts UxPlay yet, so it does nothing
  at run time.
- **Windows installer, dry run only.** An Inno Setup script, a build script and a manual-only workflow that bundle GStreamer. Never built, never installed on a real Windows machine, unsigned; a cast on Windows is not claimed.
- **Pick Up, first part.** The check that a link is safe to show, and the
  one-at-a-time prompt that opens it only after a person presses Allow. Nothing
  calls it yet: no transport and no window prompt, so you cannot use it.
- **Linux tray icon** with the screens found on the network, Stop casting,
  Receive on/off, Settings and Quit. Read back over D-Bus; not yet seen working
  by a person.
- **Second Screen on GNOME** (extend the desktop to an OpenPlay receiver).
  Capture of a virtual monitor and a sender option exist. Never cast for real.
- **Permissions model** (`openplay-abilities`): per-device grants, a session-only
  default, and the platform services with fakes for tests. Not called by either
  app yet.
- **Receivers over a VPN:** the receiver's waiting page shows its VPN address,
  and the sender labels a receiver reached that way ("via VPN").
- **Tidy drawings** on the smart-board receiver.
- **Command line:** `openplay list` and `openplay cast`.
- **Sound Only** to AirPlay speakers and TVs (Linux). Not tested on real AirPlay
  hardware.
- **Play a file on a DLNA TV** (`openplay-dlna`). Never tried on a real TV.
- **Room mode** and **presenter control with drawing** for boards. Unit-tested only.
- **Bitrate follows the network** (`BitrateHint`).
- Vendored **UxPlay** for receiving from iPhones and Macs. Built separately;
  nothing wires it into the receiver yet.
- **Agent and guardrail files** (`AGENTS.md`, agents, skills, `scripts/check-agents`).
- Release tooling: `scripts/release-check`, the Release workflow, this changelog.
- Process tooling: a CI check that fails a PR body with a missing or empty heading (`scripts/check-pr-body`), a Test report issue form, a proposed `CODEOWNERS`, `scripts/protect-branch` (prints by default), `scripts/verify-release`, and draft QA sheets in `docs/qa/`.

### Changed
- The README was rewritten with window screenshots and a Status table.
- The crates now live in folders by layer (`core`, `net`, `media`, `protocols`,
  `ui`, `apps`, `abilities`). Crate names did not change.
- Every change is checked for dependencies with known security problems or with
  licences we cannot use. The ones we accept are listed with reasons in
  `deny.toml`. SQLite, which had a known problem and which nothing used, is gone.

### Fixed
- **A Windows receiver refused every sender on an ordinary (IPv4) network**,
  whether picked by name or added by address. It now listens on IPv4 and IPv6.
- **A hardening pass** on the Allow prompt, the signalling server, pairing,
  capture and casting (#79).
- **A receiver advertised a Docker address** (`172.17.0.1`) to the network, so
  senders tried a bridge nobody could reach. Virtual interfaces are now left out.
- A cast dropped after two minutes, and a second cast never started.
- On Windows, a receiver that ended or refused a cast could close the connection
  before the sender had read why.
- A green picture instead of the screen, and dropped video packets.

### Known limits
- OpenPlay casting between two separate machines has **never been reported
  working**. See issue #55 and `docs/two-machine-test.md`.
- AirPlay video after pairing is not built (#66). Miracast has never been
  verified against a real sink.
- Capture is only exercised on Linux.
