# OpenPlay

[![CI](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml/badge.svg)](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org)

OpenPlay is an open-source screen casting system written in Rust. It is meant for casting a screen from a Linux machine to AirPlay receivers, Miracast receivers, or another machine running OpenPlay, without proprietary software or cloud accounts. The macOS and Windows capture paths are written but not tested. None of the three protocols is finished. Please read [Status](#status) first.

## What it does

A computer installs one app which does both. A smart board or TV installs only the
receiver.

- **openplay** is the PC app, with a **Share my screen** page and a **Receive** page. Receiving is off till you press **Start receiving**.
- **openplay-sender** captures your screen and sends it to the receiver you pick.
- **openplay-receiver** receives an OpenPlay cast and shows it.

The sender finds receivers on the local network by itself (mDNS). You can also add any receiver by IP address. An OpenPlay receiver shows **Allow / Deny** for each cast, and then a 6-digit code which you type on the sender. See [Security model](#security-model).

## Status

OpenPlay is under active development. All three casting paths are connected to
the programs, but each one is incomplete. **Wired** means the code path is there.
**Verified** means somebody has watched it work on the real hardware or on a
second machine. These are not the same thing.

**Done in code**

- mDNS discovery of OpenPlay, AirPlay and Miracast receivers
- Adding any of the three by IP address
- Screen or single-window capture on Linux through XDG Desktop Portal and
  PipeWire. A portal that cannot share windows offers screens only
- Hardware encoder probing, with x264 as fallback
- Quality presets, and a "Stop after N min" option (all protocols)
- A self-signed TLS certificate on the receiver, pinned by the sender for
  discovered receivers
- Approval code and remembered devices (OpenPlay)
- Computer sound (OpenPlay only, Linux, off by default)
- Cropping the picture (OpenPlay only)
- Live numbers on both ends, and fullscreen on the receiver

**Partly working**

- **OpenPlay (WebRTC).** The commit history records one cast between the two
  programs on a single machine (commit 71e2f83), from before the approval code,
  sound and cropping were added. Nothing records a cast between two machines.
  Needs the `nice` GStreamer plugin (see Prerequisites).
- **Miracast sending**, including Wi-Fi Direct on Linux. RTSP M1 to M7, the
  control channel and the RTP/MPEG2-TS pipeline are connected. **Never verified
  against a real sink.** The negotiated resolution is not applied to the video.
- **AirPlay sending.** Video goes only to a receiver which accepts
  `POST /stream` without authentication. For a receiver which asks for
  authentication, transient pairing and the encrypted control channel are
  there, but the cast **always stops with an error**, because video cannot yet be
  sent over the encrypted connection
  ([#66](https://github.com/Developer1010x/open-play/issues/66)). The receivers
  tested (a Mac, and UxPlay 1.73.7) need FairPlay for the mirror stream after
  that point, so this cannot be built for them. Pairing itself was
  reported working against a Mac ([#27](https://github.com/Developer1010x/open-play/issues/27); a reported result, not independently reproduced). FairPlay will
  not be implemented (see [docs/crypto.md](docs/crypto.md)).

**Not built**

- Sound on AirPlay and Miracast. These two send video only.
- AirPlay and Miracast receiving.
- **"Sound Only" casting** (planned).

**Started, never tried with a real cast**

- **"Second Screen"**, that is, extending the desktop to the receiver. Capture and a sender option exist on Linux (GNOME) for OpenPlay receivers; no real cast has used it.

**Written but not tested:** screen capture on macOS and Windows.

See the [roadmap](docs/roadmap.md) for what comes next.

## Security model

Please read this before you point a receiver at anything you care about.

**Two steps are needed for every OpenPlay cast.**

1. Somebody at the receiver presses **Allow**. There is no timeout which accepts.
2. The receiver shows a 6-digit code, and you type it on the sender.

The code itself is never sent over the network. It is used in a SPAKE2 key
exchange which is tied to the receiver's TLS certificate. So a machine sitting in
between, with its own certificate, fails the check. One press of Allow gives only
one guess. A wrong code ends the request. The sender also refuses a receiver
which says "accepted" without proving that it knows the code.

**Remembered devices** skip the code the next time. They never skip the Allow
button. The receiver keeps its secrets in `paired-senders.json` and the sender in
`paired-receivers.json`, both in the data directory and readable only by you.
The "Remember this device" box on the receiver is ticked by default. The
**Forget remembered devices** button on the receiver clears its list.

**Keep in mind:**

- The sender's name on the prompt is chosen by the sender. Allow only a device
  you know.
- The mDNS record is not authenticated. Anyone on the LAN can advertise a
  receiver. The code is what proves that you are connected to the screen you can
  see.
- A receiver added by IP has no fingerprint to pin. The code does that checking.
  A discovered receiver is always pinned, and there is no fallback.
- This design has not been reviewed by an outside security expert.
- AirPlay and Miracast have their own rules. The above is for OpenPlay only.

**No STUN or TURN server is configured.** Casts stay on the local network. There
is no config key for this; a deployment which needs STUN has to call
`WebRtcPeer::set_stun_server`.

**Old and new builds do not work together.** The OpenPlay protocol version is now
2. Update both ends.

## Protocol support

| Protocol | Direction | Video | Sound | State |
|---|---|---|---|---|
| OpenPlay (WebRTC) | Sender and receiver | Yes | Optional, from Linux | Wired; no cast between two machines on record |
| Miracast / Wi-Fi Display | Sender only | Yes | No | Wired; **never verified against a real sink** |
| AirPlay | Sender only | Partly | No | Only receivers which need no authentication get video; pairing reported working on a Mac ([#27](https://github.com/Developer1010x/open-play/issues/27)), video after pairing not built: tested receivers need FairPlay for it ([#66](https://github.com/Developer1010x/open-play/issues/66)) |

## Features

- Hardware H.264 encoding with automatic fallback to software
  - Linux: VA-API (Intel/AMD, including the low-power and legacy encoders), NVENC (NVIDIA)
  - macOS: VideoToolbox
  - Windows: Media Foundation, NVENC
  - All platforms: x264
- **Quality presets** on the sender:

  | Preset | Bitrate | Frames per second | Note |
  |---|---|---|---|
  | My config | from `config.toml` | from `config.toml` | default |
  | Light | 2 Mbps | 20 | also scales to 720p (OpenPlay only) |
  | Low latency | 5 Mbps | 60 | |
  | Balanced | 6 Mbps | 30 | |
  | Sharp | 15 Mbps | 30 | |

- Share only a part of the picture by cutting pixels from the edges (OpenPlay only)
- Cast to up to 5 receivers at once (only one AirPlay and one Miracast among them)
- "Share computer sound": Opus, taken from the default output, not the microphone
- Casts have no time limit, unless you set "Stop after N min"
- If an approved OpenPlay cast loses the connection, the sender tries again till
  you press Stop. Allow must be pressed again each time
- Sender shows frames per second, video Mbps, audio kbps, round trip and encoder
- Receiver: shows up to 5 senders together in a grid (4 by default). Each one needs
  Allow, and can be disconnected on its own. Double-tap a tile to enlarge it
- Receiver: works by touch (large buttons; tap the video for controls, double-tap
  for fullscreen)
- Receiver: fullscreen (F11, F or double-click; Esc to leave; `--fullscreen`) and
  a stats overlay (S)
- Lightweight egui windows, no browser runtime

## Building from source

### Prerequisites

- Rust 1.88 or later (`rust-version` in the root `Cargo.toml`, also checked by
  the `MSRV` CI job)
- GStreamer 1.22 or later with `gst-plugins-base`, `gst-plugins-good`,
  `gst-plugins-bad` (`webrtcbin` and `h264parse`), `gst-plugins-ugly`
  (`x264enc`), and **the `nice` plugin from libnice**
- For sound on Linux: PulseAudio, or PipeWire with `pipewire-pulse`, and the
  `pulsesrc`, `opusenc`, `opusdec` and `rtpopuspay`/`rtpopusdepay` elements
- On Linux: PipeWire and XDG Desktop Portal with a backend such as
  `xdg-desktop-portal-gnome` or `xdg-desktop-portal-wlr`
- For Miracast Wi-Fi Direct: `wpa_supplicant` with D-Bus support

> **The `nice` plugin is a must for OpenPlay casts.** It comes separately from
> `gst-plugins-bad` on every distribution. Without it `webrtcbin` gets created
> and then refuses every pad request, so the cast fails with no useful error.
> `gst-inspect-1.0 nice` should print a plugin.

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

The `-dev` packages are for compiling. The plugin packages are needed at run
time. See [docs/install.md](docs/install.md#ubuntu--debian) for what each one
gives.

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

On Fedora the ICE plugin is `libnice-gstreamer1`. The software decoder
`avdec_h264` is in `gstreamer1-libav` from RPM Fusion; see
[docs/install.md](docs/install.md#fedora).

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

The programs will be at `target/release/openplay-sender` and
`target/release/openplay-receiver`, with the PC app at `target/release/openplay`.

## Running

On a computer, one app does both:

```bash
./target/release/openplay
```

On Linux it also puts an OpenPlay icon in the system tray (a StatusNotifierItem),
with **Cast to** (the screens found on the network; picking one selects it in the
window, where you press Start), **Stop casting**, **Receive** on/off,
**Settings** (opens the window on the Share page, where the cast options are),
**Open OpenPlay** and **Quit**. Closing the window then hides it and OpenPlay keeps running; **Quit**
ends it. The tray never accepts a cast for you: when someone asks to cast, it
only opens the window with the real prompt.

- **KDE** shows the icon as it is.
- **GNOME** shows it only with the AppIndicator extension
  (`gnome-shell-extension-appindicator`; Ubuntu has it on, Fedora does not).
  Without a tray host there is no icon, OpenPlay logs why at startup, and
  closing the window quits as before.
- **Wayland** sessions cannot hide the window (the windowing library has no way
  to) or bring a minimised one back, so there closing the window quits even with
  the icon shown, and a tray click only flags the window.

The separate programs are below, for a smart board or for development.

On the machine which will show the picture:

```bash
./target/release/openplay-receiver
```

On the machine whose screen you want to cast:

```bash
./target/release/openplay-sender
```

1. Pick the receiver from the list, or use **+ Add by address**.
2. Choose the options and press **Start casting**.
3. For an OpenPlay receiver, press **Allow** on the receiver.
4. Type the code shown there into the sender. A remembered device skips this.

### Command-line options

```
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

## Configuration

On first launch a config file is created at:

- Linux: `$XDG_CONFIG_HOME/openplay/config.toml` (usually `~/.config/openplay/config.toml`)
- macOS: `~/Library/Application Support/org.openplay.OpenPlay/config.toml`
- Windows: `%APPDATA%\openplay\OpenPlay\config\config.toml`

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

Values are checked on load: the name must not be empty, the port not zero,
`max_bitrate_kbps` between 100 and 100000, `framerate` between 1 and 240, and
`max_screens` (senders the receiver shows together) between 1 and 5.
See [docs/configuration.md](docs/configuration.md).

## Repository layout

A flat Cargo workspace of fifteen crates. The programs are `openplay` (PC app),
`openplay-sender` and `openplay-receiver`; the rest are libraries.

```
openplay/
  crates/
    openplay-app/         Program: PC app, share and receive in one window
    openplay-sender/      Program: sender window, receiver list, casting logic
    openplay-receiver/    Program: receiver window, consent, code and video
    openplay-ui/          Common theme and widgets of both windows
    openplay-airplay/     AirPlay: HAP pairing, NTP, mirror stream, TLV8 (FairPlay file unused)
    openplay-miracast/    Miracast: RTSP, WFD params, Wi-Fi Direct (Linux)
    openplay-signaling/   WebSocket signaling client and server
    openplay-protocol/    OpenPlay message format and state machines
    openplay-discovery/   mDNS advertisement and browsing
    openplay-pipeline/    GStreamer pipelines and encoder probing
    openplay-capture/     Screen capture (XDG Portal / PipeWire on Linux)
    openplay-crypto/      TLS certificate, TLS settings and the approval code
    openplay-common/      Configuration, logging, paths, constants
    openplay-abilities/   Abilities, grants, ability consent prompt, OS service traits (no caller yet)
  data/                   Desktop entry, AppStream metainfo, icon, D-Bus policy file
  flatpak/                Flatpak manifest
  docs/                   Documentation
  .github/workflows/      CI
```

Each crate has its own `README.md`.

## Documentation

- [Requirements](docs/REQUIREMENTS.md): what the system should do, and how far it does
- [Design](docs/DESIGN.md): overview and main decisions
- [Standards](docs/standards.md)
- [Roadmap](docs/roadmap.md)
- [All documentation](docs/README.md): install, configuration, architecture, protocols and troubleshooting

## Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), or go
straight to the
[good first issues](https://github.com/Developer1010x/open-play/labels/good%20first%20issue).

The most useful thing most people can do is **run it and tell us what
happened**. No test here can replace an Apple TV, a Miracast dongle, or two
machines on a real network. A failure report is as valuable as a success.

| Area | Difficulty |
|---|---|
| Running an OpenPlay cast between two real machines and reporting the result | Easy |
| Testing against real AirPlay / Miracast hardware | Easy |
| Documentation corrections | Easy |
| Verifying macOS and Windows capture | Medium |
| Sending AirPlay video over the encrypted channel | Medium |
| [Receiving AirPlay on Linux](docs/airplay-receiver-design.md) | Hard |

Open an issue before a large change. Small fixes can go straight to a pull
request. No CLA.

## Credits

Receiving from iPhones, iPads and Macs (being added; not yet wired into the receiver) builds on **[UxPlay](https://github.com/FDH2/UxPlay)** by F. Duncanh and contributors, and on the work it inherits from RPiPlay, ShairPlay, PlayFair and dsafa22's AirplayServer. It is included unmodified under its own GPL-3.0 licence in `third_party/uxplay/`; see [third_party/README.md](third_party/README.md) for every author and licence.

## Licence

OpenPlay is licensed under the GNU General Public License v3.0 or later. See [LICENSE](LICENSE).

---

Built by **S. Prajwall Narayana** · [Portfolio](https://sprajwallnarayana.vercel.app) · [GitHub](https://github.com/Developer1010x)
