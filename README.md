<div align="center">

<img src="data/icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg" alt="OpenPlay" width="96" height="96">

# OpenPlay

**Show your screen on any screen. No cloud account, no proprietary app.**

[![CI](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml/badge.svg)](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org)
[![Platform: Linux first](https://img.shields.io/badge/platform-Linux%20first-lightgrey.svg)](#platform-support)

[Quick start](#quick-start) · [How it works](#how-it-works) · [Status](#status-what-works-and-what-has-been-seen-working) · [Security](#security-model) · [Build](#building-from-source) · [Contribute](#contributing)

</div>

OpenPlay casts a screen from a computer to a TV, a smart board or another computer over your own network. It is written in Rust, uses GStreamer for video, and speaks three protocols: its own (WebRTC), **AirPlay** and **Miracast**.

> **Please read [Status](#status-what-works-and-what-has-been-seen-working) first.** All three protocols are connected to the programs, but none is finished, and **no OpenPlay cast between two separate machines has been fully verified yet**: a few hand runs have connected and shown a picture, none with logs from both ends ([beta sheet](docs/qa/v0.3.0-beta-go-no-go.md)). The macOS and Windows capture paths are written but untested.

<table>
  <tr>
    <td align="center" width="50%"><img src="docs/images/share-page.png" alt="The Share page: the screens found, one of them chosen, and the button Share to Living room" width="320"><br><sub><b>Share</b>: choose a screen, press one button</sub></td>
    <td align="center" width="50%"><img src="docs/images/receiver-allow-prompt.png" alt="The receiver asks Allow or Deny for each cast" width="420"><br><sub><b>Allow or Deny</b>: somebody at the receiver must press it, every time</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/images/receive-page.png" alt="The Receive page of the PC app" width="320"><br><sub><b>Receive</b>: off until you press Start receiving</sub></td>
    <td align="center"><img src="docs/images/receiver-waiting.png" alt="A receiver waiting for a cast" width="420"><br><sub><b>Receiver</b>: for a smart board or TV, with its name and what to do in three steps</sub></td>
  </tr>
</table>

<sub>These are pictures of the real windows, taken from the program itself on Linux. The names are examples.</sub>

## Contents

- [What it is](#what-it-is)
- [How it works](#how-it-works)
- [Quick start](#quick-start)
- [Status: what works and what has been seen working](#status-what-works-and-what-has-been-seen-working)
- [Features](#features)
- [Security model](#security-model)
- [Protocol support](#protocol-support)
- [Platform support](#platform-support)
- [Using OpenPlay](#using-openplay)
- [Configuration](#configuration)
- [Building from source](#building-from-source)
- [Repository layout](#repository-layout)
- [Testing](#testing)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Credits](#credits) · [Licence](#licence)

## What it is

A computer installs one app that does both jobs. A smart board or a TV box installs only the receiver.

| Program | What it does |
|---|---|
| **`openplay`** | The PC app: a **Share** page, a **Receive** page and, under **More**, **Remote view** (see another computer over VNC, view only), the settings, a help page and an About page. Receiving is off until you press **Start receiving**. Also a command line (`list`, `cast`, `view`) and, on Linux, a status icon in the system tray. |
| **`openplay-sender`** | Only the sending half: captures your screen and sends it to the receiver you pick. |
| **`openplay-receiver`** | Only the receiving half, for boards and TVs: shows incoming casts, up to 5 senders at once, with fullscreen, touch control and drawing. |

The sender finds receivers on the local network by itself (mDNS), and you can add any receiver by IP address. An OpenPlay receiver shows **Allow / Deny** for every cast, then a 6-digit code that you type on the sender. See the [security model](#security-model).

## How it works

```mermaid
sequenceDiagram
    participant S as Sender (openplay)
    participant R as Receiver
    S->>R: finds it over mDNS (name, port, certificate fingerprint)
    S->>R: SessionRequest over TLS (certificate pinned)
    Note over R: a person presses Allow
    R->>S: PairingChallenge (6-digit code shown on the receiver)
    S->>R: proof from the code you typed (SPAKE2)
    R->>S: SessionAccept
    S-->>R: WebRTC: SDP and ICE over the same link
    S->>R: H.264 video (and Opus sound if you chose it)
```

1. The receiver advertises itself over mDNS with the fingerprint of its self-signed certificate.
2. The sender connects over TLS and checks that fingerprint. A receiver you added by IP has none, so the code does that checking.
3. Nothing happens until a person at the receiver presses **Allow**. There is no timeout that accepts.
4. The code is never sent over the network: it is the password of a SPAKE2 key exchange tied to the receiver's certificate.
5. Only then does the sender start capturing, encode H.264 (hardware if present, x264 otherwise) and send it over WebRTC.

**AirPlay** and **Miracast** do not use this approval flow. They have their own rules, described in [docs/protocols.md](docs/protocols.md).

## Quick start

You need two computers on one network, both with the build prerequisites below (or the `.deb`, see [Packaging](#packaging)).

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
cargo build --release
```

**On the computer that will show the picture:**

```bash
./target/release/openplay-receiver          # or: openplay, then Receive > Start receiving
```

**On the computer whose screen you want to share:**

```bash
./target/release/openplay                   # or: openplay-sender
```

1. Choose the other screen in the list (or press **Not listed?**).
2. Press **Share to** with its name. Quality, a time limit and the rest are under **More options**.
3. On the receiver, press **Allow**.
4. Type the 6-digit code shown there into the sender. A remembered device skips this step, never the Allow.

Without a window:

```bash
./target/release/openplay list             # receivers found: name, protocol, address
./target/release/openplay cast --to "Living Room" --minutes 30
```

> **The `nice` GStreamer plugin is a must for OpenPlay casts.** Without it `webrtcbin` starts and then refuses every pad request, so a cast fails with no useful error. `gst-inspect-1.0 nice` must print a plugin. See [Prerequisites](#prerequisites).

### Install on Windows (untested)

> **There is no Windows release.** An installer is built by a manual GitHub Actions dry run (`windows-installer.yml`) and **has had almost no testing on a real Windows machine**. It builds in CI, it is unsigned, and screen capture on Windows is untested. Do not expect a working cast. Details: [docs/packaging.md](docs/packaging.md#windows-installer-untested).

If you have such an installer anyway, Windows SmartScreen will warn because it is unsigned:

1. Download `OpenPlay-<version>-windows-x64-setup.exe` and check it against the `.sha256` file (`Get-FileHash <file> -Algorithm SHA256`).
2. Run it. On "Windows protected your PC", choose **More info**, then **Run anyway**.
3. Start **OpenPlay** or **OpenPlay Receiver** from the Start menu. Allow the firewall prompt on a private network if asked.

## Status: what works and what has been seen working

OpenPlay is under active development. **Wired** means the code path is there. **Verified** means somebody has watched it work on real hardware or on a second machine. These are not the same thing, and this page says which is which.

| Area | State |
|---|---|
| Finding receivers (OpenPlay, AirPlay, Miracast over mDNS; Wi-Fi Direct on Linux), adding by IP | Built and tested on one machine |
| **OpenPlay cast** (WebRTC), with Allow, code, remembered devices | Wired and tested in one process and on one machine. **No fully recorded cast between two machines**: hand runs in December 2026 connected and showed a picture (Linux to Windows, a Mac to an Android tablet), without logs from both ends |
| Screen or one window on Linux (XDG portal and PipeWire) | Works on the author's GNOME desktop |
| Hardware H.264 (VA-API, NVENC, VideoToolbox, Media Foundation) with x264 fallback | Probed at run time; only Linux paths exercised |
| Sound from the computer (OpenPlay, Linux, off by default) | Wired, tested in one process |
| **Sound Only** from Linux, to an OpenPlay receiver or to AirPlay speakers and TVs (classic RAOP) | Built. OpenPlay: tested in one process, never between two machines. AirPlay: **not tested on real AirPlay hardware** |
| **Second Screen** (extend the desktop to the receiver; from Linux with GNOME, or from a Mac, experimental; OpenPlay) | Started: capture of a virtual monitor and a sender option exist. From Linux, one hand run to an Android tablet (25 December 2026, [#189](https://github.com/Developer1010x/open-play/issues/189), no photo); never cast to a desktop receiver. On a Mac it is EXPERIMENTAL: the extra display is made with classes of macOS that Apple does not document (`CGVirtualDisplay`), and may stop working after a macOS update. On 31 December 2026 one Mac (macOS 26.7.3) cast its extra display to one Android tablet (Lenovo TB-X304L), from the command line (`openplay cast --second-screen`) and from a test program with a window: the tablet's log counted 1280x720 pictures at 16 to 31 a second, and a screenshot of the tablet showed the extra desktop with a Finder window that had been moved onto it. The sender window itself was not used for it by a person after the fix, the delay was not measured and no log or photo is kept; never cast from a Mac to a desktop receiver. |
| **AirPlay sending** | Only to receivers that accept `POST /stream` without authentication. For others, pairing works (reported working against a Mac, [#27](https://github.com/Developer1010x/open-play/issues/27); not independently reproduced) but video over the encrypted channel is not built ([#66](https://github.com/Developer1010x/open-play/issues/66)). The receivers tested need FairPlay, which **will not be implemented** |
| **Miracast sending** | RTSP M1 to M7, control channel and RTP/MPEG2-TS are connected. **Never verified against a real sink** |
| Receiver: grid of up to 5 senders, presenter control, drawing, touch, room mode for boards | Unit-tested; not tried on a real board |
| Linux tray icon, command line | Built; the tray menu was read back over D-Bus, never seen working by a person |
| macOS menu bar icon, Windows task bar icon | Built. macOS: on one Mac on 28 December 2026 the menu was read back, closing the window hid it, **Open OpenPlay** brought it back and **Quit** ended the app, all driven by a script; the picture of the icon was not looked at by a person. Windows: compiled and unit tested only, never run |
| Play a file on a DLNA TV | Built; never tried on a real TV |
| Receiving from iPhones and Macs (vendored UxPlay) | Built separately with `scripts/build-uxplay`; the receiver can start it (Linux only, off by default, a 4-digit PIN). Tried once with one iPhone (16 December 2026): it paired and mirrored, a little laggy ([record](docs/uxplay-wiring.md)) |
| Receiving from iPhones and Macs with OpenPlay's own receiver (Rust; behind Allow and a 4-digit code, off by default) | Tested over loopback. On the desktop **never tried with an Apple device**; in the Android app one Apple device has mirrored to one tablet, picture only ([record](docs/airplay-rust-receiver.md)) |
| **Quick Send** (files) and **Shared Clipboard** during an OpenPlay cast | Built and tested in one process; not confirmed between two machines |
| **Pick Up** (a web link to the other device) during an OpenPlay cast | Built and tested in one process; never between two running apps, and no real browser opened by it yet |
| **Quick Send** to a receiver with no cast running (desktop apps) | Built; tried by hand on 30 December 2026 on one Mac and between a Mac and a Linux laptop (`docs/evidence/quick-send-files-only/`); never on Windows |
| **Remote view** (see another computer over VNC, view only) | Built and tested in one process; never tried against a real VNC server |
| **Print Inbox** (the computer appears as a printer on the local network; a printed page is saved as a file after a person accepts) | A library only, no app calls it yet. Tested in one process; **never tried with a real phone**, and never built on Linux or Windows |
| Android app (`android/`): receive on a phone, tablet or board, and share the phone's screen | Built; tried on an emulator, and by hand on one tablet: casts to it, the tablet sharing its screen, and AirPlay receiving ([#188](https://github.com/Developer1010x/open-play/issues/188), [#190](https://github.com/Developer1010x/open-play/issues/190); no full log or photo kept). Never on a phone. Not released. See [android/README.md](android/README.md) |
| Screen capture on macOS and Windows | Written, **not tested** |

The full table, with the files behind each row, is in [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md). What comes next is in the [roadmap](docs/roadmap.md).

## Features

- **Find receivers by themselves.** mDNS for OpenPlay, AirPlay and Miracast, plus Wi-Fi Direct for Miracast on Linux. Names are cleaned, and an advertised address that cannot be reached (Docker bridges, loopback) is left out.
- **Hardware encoding with automatic fallback.** VA-API (Intel/AMD) and NVENC on Linux, VideoToolbox on macOS, Media Foundation and NVENC on Windows, x264 everywhere.
- **Quality presets**:

  | Preset | Bitrate | Frames per second | Note |
  |---|---|---|---|
  | Automatic | from `config.toml` | from `config.toml` | default |
  | Smooth | 5 Mbps | 60 | |
  | Balanced | 6 Mbps | 30 | |
  | Sharp | 15 Mbps | 30 | |
  | Save data | 2 Mbps | 20 | also scales to 720p (OpenPlay only) |

- **Adapts to the network.** The OpenPlay receiver reports loss and jitter and the sender changes the live encoder bitrate (never tried on a real lossy network).
- **Share a part of the picture** by cropping pixels from the edges (OpenPlay only).
- **Cast to up to 5 receivers at once** (only one AirPlay and one Miracast among them).
- **Quick Send** and **Shared Clipboard** during an OpenPlay cast: send files or share the clipboard, each only after the person at the receiver allows it.
- **Pick Up** during an OpenPlay cast: send one web link to the other device, either way. It is shown there with its full host and opens only when somebody presses **Open**.
- **Remote view**: see another computer's screen over VNC, view only.
- **Computer sound** as Opus, from the default output and not the microphone (from Linux; built for Windows but never run there; not from a Mac). Or **Sound Only**, without the screen, to an OpenPlay receiver or an AirPlay speaker (from Linux).
- **No time limit** unless you tick "Stop by itself after a time". A lost OpenPlay cast reconnects until you press Stop (Allow is asked again); a Reach cast does not.
- **Pauses the sender's notifications while casting** on KDE and GNOME, and restores them after (never tried on a real desktop).
- **A better receiver for a board**: up to 5 senders in a grid, each with its own Allow and Disconnect; presenter control (spotlight one, swap, remove); drawing over the video with colours, undo and tidy shapes; touch-friendly buttons; fullscreen (F11) and a stats overlay (S); a locked **room mode** behind an admin PIN with a waiting page that dims when idle.
- **Status icon** (Linux tray, macOS menu bar, Windows task bar) with the screens found on the network, Stop sharing to each screen and Stop all, Receive on/off, Disconnect each sender, Mute, quality, computer sound, pausing notifications, Settings, the shortcut list and Quit. The tray never accepts a cast for you.
- **Keyboard shortcuts you can change** on the Settings page, an **app icon in seven colours**, a short **opening animation** (off with "Less motion"), and colours, ticks and crosses that work with colour blindness. Built and unit tested; not yet tried on a real screen.
- **Command line** (`openplay list`, `openplay cast`, `openplay view`) for scripts and headless use.
- **Lightweight egui windows**, no browser runtime.

## Security model

Please read this before you point a receiver at anything you care about.

**Two steps are needed for every OpenPlay cast.**

1. Somebody at the receiver presses **Allow**. There is no timeout that accepts.
2. The receiver shows a 6-digit code, and you type it on the sender.

The code itself is never sent over the network. It is used in a SPAKE2 key exchange tied to the receiver's TLS certificate, so a machine sitting in between with its own certificate fails the check. One press of Allow gives only one guess, and a wrong code ends the request. The sender also refuses a receiver that says "accepted" without proving that it knows the code.

**Remembered devices** skip the code the next time, **never the Allow button**. Secrets are kept in `paired-senders.json` and `paired-receivers.json` in the data directory, readable only by you, and written so a crash cannot leave half a file. "Remember this device" starts unticked. **Forget remembered devices** on the receiver clears its list. A sender shows each receiver a different id, so two receivers cannot tell that one sender visited both.

**A prompt is exclusive.** While one sender waits for an answer or a code, another gets "Busy". Ending one sender never clears another's prompt. After a Deny, a wrong code or an unknown device, that address waits 10 seconds (doubling, up to 2 minutes) before it can ask again. A connection must send a valid request within 15 seconds, and a flood of messages closes it.

**Keep in mind:**

- The sender's name on the prompt is chosen by the sender. Allow only a device you know. Hidden characters (control, zero-width, direction marks) are stripped from names.
- The mDNS record is not authenticated. Anyone on the LAN can advertise a receiver. The code is what proves you are connected to the screen you can see.
- A receiver added by IP has no fingerprint to pin; the code does that checking. A discovered receiver is always pinned, with no fallback.
- **This design has not been reviewed by an outside security expert.**
- AirPlay and Miracast have their own rules. The above is for OpenPlay only.
- **No STUN or TURN server is configured.** Casts stay on the local network, so that nobody learns that a cast is happening. The one exception is Reach (EXPERIMENTAL, off by default), and only with a STUN server you name yourself.
- **Old and new builds do not work together.** The OpenPlay protocol version is 3. Update both ends.

How the cryptography works, and what is not protected, is in [docs/crypto.md](docs/crypto.md). There is no `SECURITY.md` yet. If you find a vulnerability, please contact the maintainer through [their GitHub profile](https://github.com/Developer1010x) rather than opening a public issue.

## Protocol support

| Protocol | Direction | Video | Sound | State |
|---|---|---|---|---|
| OpenPlay (WebRTC) | Sender and receiver | Yes | Optional, or Sound Only, from Linux | Wired; no fully recorded cast between two machines |
| Miracast / Wi-Fi Display | Sender only | Yes | No | Wired; **never verified against a real sink** |
| AirPlay | Sender only | Partly | Sound Only (RAOP, Linux) | Video only to receivers that need no authentication; video after pairing is not built ([#66](https://github.com/Developer1010x/open-play/issues/66)) |
| DLNA | Sender only | A file | A file | Built; never tried on a real TV |

## Platform support

| | Linux | macOS | Windows |
|---|---|---|---|
| Build and tests (CI) | Yes | Compile check only | Yes |
| Screen capture | **Yes** (portal, PipeWire; GNOME on Wayland checked) | Written, untested | Written, untested |
| Hardware encoding | VA-API, NVENC | VideoToolbox | Media Foundation, NVENC |
| Status icon | Tray: yes (KDE; GNOME with the AppIndicator extension) | Menu bar: built, tried by script on one Mac | Task bar: built, never run |
| Packages | `.deb` and tarball (v0.2.0); Flatpak manifest | Unsigned `.dmg` from a manual workflow, not released | Unsigned installer from a manual workflow, not released |

On a Wayland session the window cannot be hidden and a minimised window cannot be brought back by the app, so closing the window quits even with the tray icon shown, and a tray click only flags the window.

## Using OpenPlay

### The PC app

```bash
./target/release/openplay
```

The first time it asks what you want to do: share this screen, or show another screen here. After that it opens on the page you used last. **Share** lists the screens found and has one button for the chosen one; quality, Sound Only, Second Screen, a time limit, crop and sending files without sharing are under **More options**. **Receive** turns this computer into a receiver. **More** has **Remote view** (another computer's screen over VNC, view only), **Settings**, **Keyboard shortcuts**, **Help** and **About OpenPlay**, a page that says how a share goes, every way to connect, every feature with where it works, and what OpenPlay runs on. The receive-only app and the sender have the same page.

It also puts an OpenPlay icon in the system tray on Linux (a StatusNotifierItem), in the menu bar on macOS and in the notification area of the task bar on Windows, with **Share to** (the screens found; picking one selects it in the window, where you press the button), **Stop sharing to** each screen and **Stop all**, **Receive** on/off, **Disconnect** each sender shown here, **Mute**, **Quality** and, where it can work, **Share sound too** (both for the next time while you share), **Pause notifications while sharing**, **Settings…**, **Keyboard shortcuts**, **Open OpenPlay** and **Quit**. Names from the network are cleaned, shortened and put in quotes. When someone asks to cast, the tray only opens the window with the real prompt; it never accepts, shows a code or answers a question.

Every window has **Settings**: the text size (Normal, Large, Extra large; also Ctrl and +, - or 0), the app icon's colour (seven, shown as pictures with their names), "Less motion", and every keyboard shortcut with **Change**, **Reset** and **Reset all**. F1 lists the shortcuts. See [docs/configuration.md](docs/configuration.md#notes-on-individual-keys).

- **KDE** shows the icon as it is.
- **macOS:** a click on the menu bar icon opens the menu. Closing the window hides it; the app stays in the menu bar till **Quit**.
- **Windows:** a left click opens the window, a right click the menu. Windows may put the icon behind the **^** arrow of the task bar. Never run on Windows yet.
- **GNOME** shows it only with the AppIndicator extension (`gnome-shell-extension-appindicator`; Ubuntu has it on, Fedora does not). Without a tray host there is no icon, OpenPlay logs why at startup, and closing the window quits.

### The separate programs

For a smart board, a TV box or development:

```bash
./target/release/openplay-receiver          # shows the picture
./target/release/openplay-sender            # captures and sends
```

### Command line

```
openplay [--config <path>] [--name <name>] [--pick-screen]
openplay list [--wait <seconds>]
openplay cast --to <name or address> [--protocol openplay|airplay|miracast] [--minutes <n>] [--max-height <n>] [--second-screen]
openplay view [<address>] [--allow-no-password]

openplay-sender
  --config <path>   Use a custom config file
  --name <name>     Override the display name shown in the window and sent to AirPlay and OpenPlay receivers
  --pick-screen     Forget the remembered screen; the next cast shows the picker again (Linux)

openplay-receiver
  --config <path>   Use a custom config file
  --name <name>     Override the display name (shown in the window and advertised over mDNS)
  --port <port>     Override the signaling port (default: 7290)
  --fullscreen      Start in fullscreen
```

`openplay cast` asks for the 6-digit code on its input when the receiver wants one, so run it in a terminal.

## Configuration

On first launch a config file is created at:

- Linux: `$XDG_CONFIG_HOME/openplay/config.toml` (usually `~/.config/openplay/config.toml`)
- macOS: `~/Library/Application Support/org.openplay.OpenPlay/config.toml`
- Windows: `%APPDATA%\openplay\OpenPlay\config\config.toml`

The main keys (every key is in [docs/configuration.md](docs/configuration.md)):

```toml
display_name = "My Laptop"
port = 7290
max_bitrate_kbps = 6000
framerate = 30
force_sw_encode = false
airplay_enabled = true
miracast_enabled = true
max_screens = 4
```

Values are checked on load: the name must not be empty, the port not zero, `max_bitrate_kbps` between 100 and 100000, `framerate` between 1 and 240, and `max_screens` (senders the receiver shows together) between 1 and 5. A board can also be locked with a system-wide `/etc/openplay/receiver.toml` (room mode). See [docs/configuration.md](docs/configuration.md).

## Building from source

### Prerequisites

- Rust 1.88 or later (`rust-version` in the root `Cargo.toml`, also checked by the `MSRV` CI job)
- GStreamer 1.22 or later with `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad` (`webrtcbin` and `h264parse`), `gst-plugins-ugly` (`x264enc`), and **the `nice` plugin from libnice**
- For sound on Linux: PulseAudio, or PipeWire with `pipewire-pulse`, and the `pulsesrc`, `opusenc`, `opusdec` and `rtpopuspay`/`rtpopusdepay` elements
- On Linux: PipeWire and XDG Desktop Portal with a backend such as `xdg-desktop-portal-gnome` or `xdg-desktop-portal-wlr`
- For Miracast Wi-Fi Direct: `wpa_supplicant` with D-Bus support

**Ubuntu / Debian:**

```bash
sudo apt install \
  libgstreamer1.0-dev \
  libgstreamer-plugins-base1.0-dev \
  libgstreamer-plugins-bad1.0-dev \
  gstreamer1.0-plugins-base \
  gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-ugly \
  gstreamer1.0-nice \
  gstreamer1.0-libav \
  gstreamer1.0-pipewire \
  libpipewire-0.3-dev
```

The `-dev` packages are for compiling. The plugin packages are needed at run time. See [docs/install.md](docs/install.md#ubuntu--debian) for what each one gives.

**Fedora:**

```bash
sudo dnf install \
  gstreamer1-devel \
  gstreamer1-plugins-base-devel \
  gstreamer1-plugins-bad-free-devel \
  gstreamer1-plugins-base \
  gstreamer1-plugins-bad-free \
  gstreamer1-plugins-good \
  gstreamer1-plugins-ugly-free \
  libnice-gstreamer1 \
  pipewire-gstreamer \
  pipewire-devel \
  xdg-desktop-portal
```

On Fedora the ICE plugin is `libnice-gstreamer1`. The software decoder `avdec_h264` is in `gstreamer1-libav` from RPM Fusion; see [docs/install.md](docs/install.md#fedora).

**Arch:**

```bash
sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad \
  gst-plugins-ugly gst-libav gst-plugin-pipewire libnice pipewire \
  xdg-desktop-portal
```

On Arch the `nice` plugin is inside the `libnice` package.

**macOS (Homebrew):**

```bash
brew install gstreamer
```

Check `gst-inspect-1.0 nice` after installing.

### Compile

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
cargo build --release
```

The programs are at `target/release/openplay` (PC app), `target/release/openplay-sender` and `target/release/openplay-receiver`.

### Install on macOS

There is **no released macOS build.** A `.dmg` can be produced by the manual
workflow `macos-dmg.yml` (`packaging/build-dmg.sh`), and it is **unsigned, not
notarised, and has never been installed on a clean Mac by a person.** Whether it
launches, finds screens or casts is unknown; screen capture on macOS is untested.

If you build or are handed one, open the `.dmg` and drag OpenPlay to
Applications. macOS refuses the first launch because the app is unsigned:

1. Open **System Settings > Privacy & Security**, scroll to Security, and click
   **Open Anyway** next to "OpenPlay was blocked", then confirm with your
   password. This button appears only after the first blocked launch. (From
   macOS 15, right-click > Open no longer bypasses the block.)
2. Or, in Terminal: `xattr -dr com.apple.quarantine /Applications/OpenPlay.app`
3. To share your screen, allow **Screen Recording** for OpenPlay in Privacy &
   Security when macOS asks, and Local Network access if prompted.

### Packaging

On Linux, `scripts/check` builds a Debian package (`dist/openplay_<version>_amd64.deb`) through `packaging/build-deb.sh`, and `flatpak/org.openplay.OpenPlay.yml` is the Flatpak manifest. [v0.2.0](https://github.com/Developer1010x/open-play/releases/tag/v0.2.0) is the only release so far: a Linux `.deb` and a tarball. See [docs/packaging.md](docs/packaging.md).

## Repository layout

A Cargo workspace of 27 crates (24 under `crates/`, grouped by layer, and 3 in `tools/`). The programs are `openplay`, `openplay-sender` and `openplay-receiver`; the rest are libraries, but for two programs in `tools/`.

```
open-play/
  crates/
    core/        openplay-common       Configuration, logging, paths, constants
                 openplay-protocol     OpenPlay message format and state machines
                 openplay-crypto       TLS certificate, pairing (SPAKE2), remembered devices
                 openplay-crypto-jni   The pairing code behind JNI, for the Android app
    net/         openplay-signaling    TLS WebSocket signaling, client and server
                 openplay-discovery    mDNS advertisement and browsing
                 openplay-reach        Reach through a relay, client side (experimental)
                 openplay-local-send   Quick Send for helper programs on the same computer
    media/       openplay-capture      Screen capture (XDG Portal / PipeWire on Linux)
                 openplay-pipeline     GStreamer pipelines, encoder probing, WebRTC
                 openplay-captions     Live captions on the device (off by default)
    protocols/   openplay-airplay      AirPlay: HAP pairing, NTP, mirror stream, RAOP sound
                 openplay-miracast     Miracast: RTSP, WFD, Wi-Fi Direct (Linux)
                 openplay-airplay-rx   OpenPlay's own AirPlay receiver, a port of UxPlay
                 openplay-airplay-rx-jni  That receiver behind JNI, for the Android app
                 openplay-dlna         Play a file on a UPnP/DLNA TV
                 openplay-vnc          View-only VNC client, for Remote view
                 openplay-airdrop      Receiving files over AirDrop (a library, used by no app yet)
                 openplay-ipp          Print Inbox: a printer on the network (no app calls it yet)
    abilities/   openplay-abilities    Abilities, grants, the consent model, OS service traits
    ui/          openplay-ui           Theme and widgets shared by the windows
    apps/        openplay-app          Program: PC app, share and receive, tray, command line
                 openplay-sender       Program: sender window, receiver list, casting
                 openplay-receiver     Program: receiver window, Allow and code gate, video
  tools/         openplay-relay (the self-hosted Reach relay), openplay-nekodrop-plugin
                 (a plugin for the Windows app NekoDrop, never run under it), uxplay-ref (test-only)
  android/       The Android app (Kotlin; see android/README.md)
  data/          Desktop entries, icon, AppStream metainfo, autostart entry, D-Bus policy file
  docs/          Documentation (and docs/images for the pictures above)
  flatpak/       Flatpak manifest
  packaging/     .deb build, macOS .dmg build (untested)
  scripts/       check (what CI runs), build-uxplay, two-machine-test
  third_party/   UxPlay, vendored and unmodified (GPL-3.0)
  patches/       The small patches OpenPlay builds UxPlay with
  .github/       CI workflows
```

Most crates have their own `README.md`. The map from each feature to its crate is [docs/features-map.md](docs/features-map.md).

## Testing

```bash
cargo test --all            # unit and in-process tests
scripts/check               # what CI runs: fmt, clippy, tests, release build, MSRV, dependency audit, .deb (Linux)
```

There are four tiers, and each is said plainly in [docs/testing.md](docs/testing.md): unit, in-process loopback (two real peers in one process), a real desktop on one machine, and **two real machines, by hand**. That last tier is the one that has not been completed: the hand runs so far are in the [beta sheet](docs/qa/v0.3.0-beta-go-no-go.md). `scripts/two-machine-test` prints the report a tester should paste into the issue.

## Documentation

- [Requirements](docs/REQUIREMENTS.md): what the system should do, and how far it does
- [Design](docs/DESIGN.md): overview and main decisions
- [Architecture](docs/architecture.md), [Protocols](docs/protocols.md), [Crypto](docs/crypto.md)
- [Install](docs/install.md), [Configuration](docs/configuration.md), [Troubleshooting](docs/troubleshooting.md)
- [Testing](docs/testing.md) and the [two-machine test](docs/two-machine-test.md)
- [Standards](docs/standards.md) and the [roadmap](docs/roadmap.md)
- [All documentation](docs/README.md)

## Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), or go straight to the [good first issues](https://github.com/Developer1010x/open-play/labels/good%20first%20issue). AI tools are allowed; the rules for them, the issue and PR formats, and the review agents you can run on your own change are all in that file.

**The most useful thing most people can do is run it and tell us what happened.** No test here can replace an Apple TV, a Miracast dongle, or two machines on a real network. A failure report is as valuable as a success.

| Area | Difficulty |
|---|---|
| Running an OpenPlay cast between two real machines and reporting the result | Easy |
| Testing against real AirPlay / Miracast hardware | Easy |
| Documentation corrections | Easy |
| Verifying macOS and Windows capture | Medium |
| Sending AirPlay video over the encrypted channel | Medium |
| Trying [iPhone and Mac receiving](docs/airplay-rust-receiver.md) with real Apple devices | Easy |

Open an issue before a large change. Small fixes can go straight to a pull request. No CLA.

## Credits

Receiving from iPhones, iPads and Macs (Linux only, off by default) builds on **[UxPlay](https://github.com/FDH2/UxPlay)** by F. Duncanh and contributors, and on the work it inherits from RPiPlay, ShairPlay, PlayFair and dsafa22's AirplayServer. Its source is included as upstream wrote it, under its own licences (GPL-3.0, with LGPL-2.1+ and MIT parts), in `third_party/uxplay/`; OpenPlay builds it with the small patches in `patches/uxplay/`, so the binary it ships is a modified UxPlay. OpenPlay's own receiver in Rust (`openplay-airplay-rx`) is a port of UxPlay. See [third_party/README.md](third_party/README.md) for every author, licence and patch.

Live captions (being added; off by default, nothing is shown to users yet) use **[Whisper](https://github.com/openai/whisper)**, OpenAI's speech recognition model, run on the device only. They load it through **[whisper.cpp](https://github.com/ggml-org/whisper.cpp)** by Georgi Gerganov and the ggml authors (MIT) and its Rust bindings **[whisper-rs](https://codeberg.org/tazz4843/whisper-rs)** by tazz4843 and contributors (Unlicense). The model file is downloaded by the user, not shipped.

## Licence

OpenPlay is licensed under the GNU General Public License v3.0 or later. See [LICENSE](LICENSE).
