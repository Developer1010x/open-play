<div align="center">

<img src="data/icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg" alt="OpenPlay" width="96" height="96">

# OpenPlay

**Show your screen on another screen. No account and no cloud service.**

<a href="https://github.com/Developer1010x/open-play/releases/latest"><img src="docs/images/buttons/download-linux.svg" alt="Download for Linux"></a>
<a href="https://github.com/Developer1010x/open-play/releases/latest"><img src="docs/images/buttons/download-macos.svg" alt="Download for macOS"></a>
<a href="https://github.com/Developer1010x/open-play/releases/latest"><img src="docs/images/buttons/download-windows.svg" alt="Download for Windows"></a>
<a href="https://github.com/Developer1010x/open-play/releases/latest"><img src="docs/images/buttons/download-android.svg" alt="Download for Android"></a>
<a href="https://github.com/Developer1010x/open-play/releases/latest"><img src="docs/images/buttons/download-all.svg" alt="All downloads"></a>

<a href="docs/user-guide.md"><img src="docs/images/buttons/user-guide.svg" alt="User guide"></a>
<a href="docs/install.md"><img src="docs/images/buttons/install-help.svg" alt="Install help"></a>
<a href="https://github.com/Developer1010x/open-play/issues/new/choose"><img src="docs/images/buttons/report-a-problem.svg" alt="Report a problem"></a>
<a href="docs/contributing.md"><img src="docs/images/buttons/contribute.svg" alt="Contribute"></a>

[![CI](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml/badge.svg)](https://github.com/Developer1010x/open-play/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org)

</div>

OpenPlay shows the screen of one device on another over your own network: a computer on a computer, a smart board or an Android tablet, and an Android device on a computer. It can also send files, a web link and copied text between them. It is free software for Linux, macOS, Windows and Android.

It speaks its own protocol (WebRTC) between devices with OpenPlay. It can also send to **AirPlay** and **Miracast** screens, but those two are far from finished.

> **OpenPlay is young.** Casts between two devices have been seen working by hand, on a few machines only, and none is recorded with the logs of both ends. [Status](#status-what-works-and-what-has-been-seen-working) says what has been tried and what has not.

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

<sub>These are the program's own windows, drawn with example names.</sub>

## Contents

- [What it is](#what-it-is)
- [Download](#download)
- [Quick start](#quick-start)
- [Features](#features)
- [Status: what works and what has been seen working](#status-what-works-and-what-has-been-seen-working)
- [How it works](#how-it-works)
- [Security model](#security-model)
- [Protocol support](#protocol-support)
- [Platform support](#platform-support)
- [Command line](#command-line) and [configuration](#configuration)
- [Building from source](#building-from-source)
- [Repository layout](#repository-layout)
- [Testing](#testing)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Maintainers and contributors](#maintainers-and-contributors)
- [Credits](#credits) and [licence](#licence)

## What it is

A computer needs one app, which both shares and receives. A smart board or a TV box needs only the receiver.

| Program | What it does |
|---|---|
| **OpenPlay** (`openplay`) | The app for a computer. **Share** sends your screen, **Receive** shows somebody else's, and **More** has **Remote view** (see another computer over VNC, view only), the settings, help and an About page. |
| **OpenPlay Receiver** (`openplay-receiver`) | Only receives, for boards and TV boxes: up to 5 senders at once, fullscreen, drawing over the picture. |
| **OpenPlay for Android** | The phone app shares and receives. The board app only receives. |

There is also `openplay-sender`, with only the sharing half, mostly for development.

## Download

All files are on the [page of the latest release](https://github.com/Developer1010x/open-play/releases/latest), under **Assets**. `<version>` below stands for its number.

> **Releases before 1.0.0 have only the `.deb` and the `.tar.gz` for Linux.** If the latest release has a lower number, the Flatpak and the files for macOS, Windows and Android are not there yet: use the tarball, or build from source.

| System | File | Needs | How to install |
|---|---|---|---|
| **Linux**: Ubuntu | `openplay_<version>_amd64.deb` | 64-bit PC (x86_64); Ubuntu 24.04 or newer | `sudo apt install ./openplay_<version>_amd64.deb` |
| **Linux**: any other | `OpenPlay-<version>.flatpak` | 64-bit PC (x86_64) with Flatpak | `flatpak install --user ./OpenPlay-<version>.flatpak` |
| **macOS** | `OpenPlay-<version>-macos-arm64.dmg` | Apple Silicon (not Intel), macOS 13 or newer | Open it and drag OpenPlay to Applications |
| **Windows** | `OpenPlay-<version>-windows-x64-setup.exe` | 64-bit Windows 10 or 11 | Run it and follow the steps |
| **Android** phone or tablet | `OpenPlay-<version>-android-phone.apk` | Android 8.0 or newer | Open it, and allow your browser or file app to install apps when Android asks |
| **Android** board or TV, receive only | `OpenPlay-<version>-android-board.apk` | Android 8.0 or newer | The same |

There is also `openplay-<version>-linux-x86_64.tar.gz`, the bare Linux programs. It brings nothing else, so you install GStreamer yourself: see [docs/install.md](docs/install.md).

An Android file whose name ends in `-debug.apk` is signed with a throwaway key. You may have to uninstall it before you can install a newer one.

The Flatpak and the Windows installer are new and have been tried very little. [Tell us what you find](https://github.com/Developer1010x/open-play/issues/new/choose).

### The first start on macOS and Windows

> The macOS and Windows builds are not signed with a paid certificate yet, so each system warns you the first time. The app is fine — the warning is the operating system doing its job with any unsigned binary. Continue only if the file came from the release page above.

**macOS** shows: *"Apple could not verify 'OpenPlay.app' is free of malware that may harm your Mac or compromise your privacy."* This is the standard Gatekeeper dialog for unsigned apps. To get past it:

1. Drag OpenPlay to Applications, then double-click it. The warning appears — press **Done** (do not press Move to Trash).
2. Open **System Settings → Privacy & Security**, scroll to Security, press **Open Anyway** beside the line about OpenPlay, and confirm with your password. The button is there only after the first blocked start.
3. Double-click OpenPlay again. The warning now has an **Open** button — press it. macOS remembers the choice from then on.
4. The first time you start sharing the screen, macOS asks for **Screen Recording** — open **System Settings → Privacy & Security → Screen & System Audio Recording**, turn OpenPlay on, and start it again. Without this macOS hands OpenPlay a black picture.
5. To send the computer's sound, grant **Microphone** the same way. To let a phone's touches move the pointer (touch control), grant **Accessibility**. Each of these is asked only when the feature is used for the first time.

Or, one line in Terminal after dragging to Applications, which removes the quarantine flag macOS added when your browser saved the file and lets the app open without the warning:

```sh
xattr -cr /Applications/OpenPlay.app && open /Applications/OpenPlay.app
```

On older macOS (12 Monterey and earlier), the path is **System Preferences → Security & Privacy → General → Open Anyway**; the dialog wording is *"'OpenPlay.app' cannot be opened because the developer cannot be verified."* The steps are otherwise the same.

**Windows** shows: *"Windows protected your PC. Microsoft Defender SmartScreen prevented an unrecognized app from starting. Running this app might put your PC at risk."* with only a **Don't run** button in sight. To get past it:

1. In the "Windows protected your PC" dialog, click the small **More info** link above the button (it is easy to miss).
2. A **Run anyway** button appears below the app name — click it, and the installer starts.
3. In the installer, leave the firewall box ticked if this computer will receive. "Only for me" cannot set the firewall.
4. The first time you open OpenPlay, Windows Defender Firewall may ask which networks OpenPlay can use — tick **Private networks** (and Public if you need it) and press **Allow access**. Without this, other devices on the network won't see the receiver.

**Linux** (`.deb`, `.flatpak`, tarball) shows no such warning and needs no step.

**Android** shows two warnings. First Android asks for permission to install from your browser or file app — allow it. Then Google Play Protect may show: *"App blocked to protect your device. This app can request access to sensitive data. This can increase the risk of identity theft or financial fraud."* The **OK** button in that dialog only closes it without installing. To get past it:

1. In the "App blocked to protect your device" dialog, tap **Learn more** (the underlined link), not OK.
2. On the next screen, scroll to the bottom and tap **Install anyway**. If you don't see it, tap the three-dot menu (⋮) in the top right and pick **Install anyway** from there.
3. Confirm once more if Android asks, and the install proceeds.

If Play Protect won't show "Install anyway" at all (some carrier builds of Android enforce scanning), turn it off for the install and back on after: **Settings → Security → Google Play Protect → gear icon (top right) → turn off "Scan apps with Play Protect"**, install the APK, then turn it back on.

The warning is because the APK is sideloaded, not because anything is wrong with it. It is signed with a throwaway debug key, so Android treats it as from an unknown source; and OpenPlay asks for screen capture and network permissions, which Play Protect treats as sensitive by default.

### Check the file

`SHA256SUMS`, on the same page, tells whether your file arrived whole. Put it in the same folder as your file, and open a terminal there.

- **Linux:** `sha256sum --ignore-missing -c SHA256SUMS`
- **macOS:** `shasum -a 256 --ignore-missing -c SHA256SUMS`

  Both must print the name of your file and `OK`.
- **Windows** (PowerShell): `Get-FileHash .\OpenPlay-<version>-windows-x64-setup.exe -Algorithm SHA256`

  The long number must be the one beside that name in `SHA256SUMS`. Capital and small letters do not matter.

## Quick start

Install OpenPlay on both devices and put them on the same network.

1. **On the device that will show the picture,** open OpenPlay, press **Receive** (or **Show another screen here**, the first time), then **Start receiving**. On Android, opening the app is enough.
2. **On the computer that shares,** open OpenPlay and press **Share** (or **Share this screen**, the first time). Choose the other device in the list and press **Share to** with its name.
3. **On the receiving device,** check the name and press **Allow**.
4. **On the sharing computer,** type the 6-digit code that the receiving device shows.

To end it, press **Stop sharing**.

- The first time, your system asks too: Linux lets you pick the screen or window, and macOS wants **Screen Recording** switched on for OpenPlay in Privacy & Security (then close OpenPlay, open it again and share again), and may ask for access to your local network.
- If you tick **Remember this device** at the question, the code is not asked next time. **Allow** always is.
- Device not in the list? Press **Not listed?** and type the address the other device shows. Guest Wi-Fi often stops devices from finding each other. A firewall there must let port 7290 in.
- From an Android phone, press **Share screen** and pick the computer.

The [user guide](docs/user-guide.md) covers everything else, and [troubleshooting](docs/troubleshooting.md) helps when a cast fails.

## Features

[Status](#status-what-works-and-what-has-been-seen-working) says how far each one was tried.

**Sharing**

- **The whole screen**, or one window on Linux. You can also crop the edges.
- **To up to 5 devices at once**, at most one AirPlay and one Miracast screen among them.
- **Share sound too**: the computer's sound, never the microphone. From Linux and Windows, not from a Mac.
- **Sound Only**: the sound without the screen, to a device with OpenPlay or an AirPlay speaker. From Linux.
- **Second Screen**: the other device becomes an extra screen. From Linux with GNOME, or from a Mac (experimental).
- **Quality**: Automatic, Smooth (60 frames a second), Balanced, Sharp, or Save data (720p). The picture adapts to a bad network. The hardware encoder is used when there is one.
- **No time limit**, unless you tick "Stop by itself after a time". A lost cast connects again, and Allow is asked again.

**More than a picture**

- **Quick Send**: files and folders, during a cast or, between computers, without one.
- **Shared Clipboard** and **Pick Up**: copied text, or one web link, during a cast.
- **From an Android phone that shares its screen:** touch control of the computer, **Camera Link** (the phone as a webcam, Linux) and **Notice Sync** (its notifications on the computer).
- **Play a file** on a DLNA TV, and **Remote view** of another computer over VNC, view only.
- **Reach**: over the internet, through a relay that you run yourself. Experimental and off by default. See [docs/reach.md](docs/reach.md), also for a VPN.

Between devices with OpenPlay, each of these asks a person at the other device first. Remote view and DLNA follow the rules of the other device.

**Receiving**

- **Up to 5 senders in a grid**, each with its own Allow and Stop (4 unless you set 5).
- **For a board:** presenter control, drawing over the picture, large touch buttons, fullscreen, and a locked room mode with an admin PIN.
- **From an iPhone, iPad or Mac** through their own screen mirroring. Off until you switch it on.

**The app itself**

- An icon in the Linux tray, the macOS menu bar or the Windows task bar. It never accepts a cast for you.
- Three text sizes, keyboard shortcuts you can change, less motion, and colours that work with colour blindness.
- A [command line](#command-line) for scripts.

## Status: what works and what has been seen working

**Wired** means the code path is there. **Verified** means somebody has watched it work on real hardware or on a second machine. These are not the same thing, and this table says which is which.

| Area | State |
|---|---|
| Finding receivers (OpenPlay, AirPlay, Miracast over mDNS; Wi-Fi Direct on Linux), adding by IP | Built and tested. Wi-Fi Direct never used with a real screen |
| **OpenPlay cast** (WebRTC), with Allow, code, remembered devices | Tested in one process, and **tried by hand between two machines** in December 2026: Linux to Windows, and on 31 December, on one network with Allow and the code, a Mac to a Linux laptop and a Mac to an Android tablet. **No run is fully recorded**, with the logs of both ends |
| Screen or one window on Linux (XDG portal and PipeWire) | Works on the author's GNOME desktop |
| Hardware H.264 (VA-API, NVENC, VideoToolbox, Media Foundation) with x264 fallback | Chosen at run time. Tested on Linux; not on record for the others |
| **Share sound too** (OpenPlay, off by default) | Linux: tested in one process. Windows: built, never run. A Mac cannot |
| **Sound Only** from Linux, to an OpenPlay receiver or to AirPlay speakers and TVs (classic RAOP) | Built. OpenPlay: tested in one process, never between two machines. AirPlay: **not tested on real AirPlay hardware** |
| **Second Screen** (extend the desktop to the receiver; OpenPlay) | From Linux with GNOME: one hand run to an Android tablet ([#189](https://github.com/Developer1010x/open-play/issues/189), no photo). From a Mac, **experimental**: it uses a part of macOS that Apple does not document, and may stop working after a macOS update. On 31 December 2026 one Mac showed its extra screen on one Android tablet, started from the command line and from a test program, not from the app's window by a person. Never to a desktop receiver. Not on Windows |
| **AirPlay sending** | Only to receivers that accept `POST /stream` without authentication. For others, pairing works (reported working against a Mac, [#27](https://github.com/Developer1010x/open-play/issues/27); not independently reproduced) but video over the encrypted channel is not built ([#66](https://github.com/Developer1010x/open-play/issues/66)). The receivers tested need FairPlay, which **will not be implemented** |
| **Miracast sending** | RTSP M1 to M7, control channel and RTP/MPEG2-TS are connected. **Never verified against a real sink** |
| Receiver: grid of up to 5 senders, presenter control, drawing, touch, room mode for boards | Unit-tested; not tried on a real board |
| Linux tray icon, command line | Built. The tray menu was read back over D-Bus, never seen working by a person |
| macOS menu bar icon, Windows task bar icon | macOS: its menu was driven by a script on one Mac, and the icon was not looked at by a person. Windows: compiled and unit tested only, never run |
| Adapting to a bad network; pausing the computer's notifications while sharing (KDE, GNOME); text size, shortcuts and icon colours | Built and unit tested. Never tried on a real lossy network, nor by a person on a real desktop |
| Play a file on a DLNA TV | Built; never tried on a real TV |
| Receiving from iPhones and Macs (vendored UxPlay) | Built separately with `scripts/build-uxplay`; the receiver can start it (Linux only, off by default, a 4-digit PIN). Tried with one iPhone (16 and 22 December 2026): it paired and mirrored, a little laggy ([record](docs/uxplay-wiring.md)) |
| Receiving from iPhones and Macs with OpenPlay's own receiver (Rust; behind Allow and a 4-digit code, off by default) | Tested over loopback. On the desktop **never tried with an Apple device**; in the Android app one Apple device has mirrored to one tablet, picture only ([record](docs/airplay-rust-receiver.md)) |
| **Quick Send** (files) during an OpenPlay cast | Built and tested in one process; not confirmed between two machines |
| **Shared Clipboard** during an OpenPlay cast | Tried once, between a Mac and an Android tablet (29 December 2026); never between two computers |
| **Pick Up** (a web link to the other device) during an OpenPlay cast | Built and tested in one process; never between two running apps, and no real browser opened by it yet |
| **Quick Send** with no cast running (desktop apps) | Tried by hand on 30 and 31 December 2026: Mac to Mac, Mac to Linux and back, and Linux to Linux, each file arriving with the same checksum ([record of the first runs](docs/evidence/quick-send-files-only/README.md)). Never on Windows |
| Touch control, **Camera Link** and **Notice Sync** from an Android device | Touch control: on one Mac a tablet's swipes moved the pointer; never on Windows. Camera Link: tried with one tablet and a Linux computer. Notice Sync: never with a real phone |
| Casting **over a VPN** | One try, a Mac on a phone hotspot to a Linux laptop at home over Tailscale: it connected and showed a picture, then dropped after about 55 seconds. A long cast between two networks has not been seen |
| **Reach** (over the internet through your own relay) | Experimental, off by default. Tested in one computer only, never between two networks |
| **Remote view** (see another computer over VNC, view only) | Built and tested in one process; never tried against a real VNC server |
| **Print Inbox** (a page printed from a phone is saved as a file on the computer) | A library only: no app has it yet. **Never tried with a real phone** |
| Android app: receive on a tablet or board, and share the device's screen | Tried on emulators and by hand on one tablet: casts to it, sharing its screen, and AirPlay receiving ([#188](https://github.com/Developer1010x/open-play/issues/188), [#190](https://github.com/Developer1010x/open-play/issues/190); no full log or photo kept). Never on a phone. See [android/README.md](android/README.md) |
| Screen capture on macOS and Windows | macOS: used in the hand runs above, no recorded test. Windows: **never tried** |
| The download files | The `.dmg`, the Windows installer and the Flatpak are built by GitHub Actions. The Windows installer was installed on one Windows 10 PC. Built is not the same as tried |

The full table, with the files behind each row, is in [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md). What comes next is in the [roadmap](docs/roadmap.md).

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
| OpenPlay (WebRTC) | Sender and receiver | Yes | Optional, or Sound Only | Tried by hand between two machines; no fully recorded run |
| Miracast / Wi-Fi Display | Sender only | Yes | No | Wired; **never verified against a real sink** |
| AirPlay, sending | Sender only | Partly | Sound Only (RAOP, Linux) | Video only to receivers that need no authentication; video after pairing is not built ([#66](https://github.com/Developer1010x/open-play/issues/66)) |
| AirPlay, receiving | Receiver only | Yes | Not with OpenPlay's own receiver | Tried with one iPhone on Linux (UxPlay) and one Apple device on an Android tablet |
| DLNA | Sender only | A file | A file | Built; never tried on a real TV |

## Platform support

| | Linux | macOS | Windows | Android |
|---|---|---|---|---|
| Runs on | x86_64; `.deb` for Ubuntu 24.04 or newer, Flatpak for others | 13 or newer, Apple Silicon | 10 or 11, 64-bit | 8.0 or newer |
| Build in CI | Build and tests | Compile check | Build and tests | Build and tests |
| Screen capture | **Yes** (portal and PipeWire; GNOME on Wayland checked) | Tried by hand | Never tried | Phone app only |
| Hardware encoding | VA-API, NVENC | VideoToolbox | Media Foundation, NVENC | The device's own |
| Status icon | Tray: KDE, and GNOME with the AppIndicator extension | Menu bar | Task bar, its menu never run | None |

With the status icon shown, closing the window on macOS and Windows only hides it, and **Quit** in its menu ends the app. On a Wayland session, and wherever there is no icon, closing the window quits.

## Command line

The `.deb` puts these on your path. With the Flatpak, write `flatpak run org.openplay.OpenPlay` in place of `openplay`. From a build they are in `target/release/`.

```bash
openplay list                                       # receivers found: name, protocol, address
openplay cast --to "Living Room" --minutes 30       # cast without a window; Ctrl-C stops
openplay view                                       # Remote view
openplay-receiver --fullscreen                      # a board that only receives
```

`openplay cast` asks for the 6-digit code on its input when the receiver wants one, so run it in a terminal. Every option is in [docs/configuration.md](docs/configuration.md#command-line-options).

## Configuration

Most settings are in the app, under **More**, **Settings**. The rest are in a file made at the first start:

- Linux: `$XDG_CONFIG_HOME/openplay/config.toml` (usually `~/.config/openplay/config.toml`)
- macOS: `~/Library/Application Support/org.openplay.OpenPlay/config.toml`
- Windows: `%APPDATA%\openplay\OpenPlay\config\config.toml`

[docs/configuration.md](docs/configuration.md) has every key with its limits, and the system-wide file that locks a board (room mode).

## Building from source

You need Rust 1.88 or newer and GStreamer 1.22 or newer with its base, good, bad and ugly plugins and **the `nice` plugin from libnice**. Linux also needs PipeWire and XDG Desktop Portal. [docs/install.md](docs/install.md) has the one command that installs all of it on Ubuntu, Debian, Fedora, Arch and macOS.

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
cargo build --release
./target/release/openplay
```

The other programs are `target/release/openplay-sender` and `target/release/openplay-receiver`.

> **`gst-inspect-1.0 nice` must print a plugin.** Without it a cast fails with no useful error, because `webrtcbin` starts and then refuses every connection. It is a package of its own on most systems.

The Android app is built with Gradle: see [android/README.md](android/README.md). How the `.deb`, `.dmg`, installer and Flatpak are made is in [docs/packaging.md](docs/packaging.md).

## Repository layout

A Cargo workspace of 27 crates: 24 under `crates/`, grouped by layer, and 3 in `tools/`.

| Folder | What it holds |
|---|---|
| [`crates/`](crates/README.md) | The Rust code: `core/`, `net/`, `media/`, `protocols/`, `abilities/`, `ui/` and `apps/` |
| [`tools/`](tools/README.md) | The self-hosted Reach relay, a plugin for the Windows app NekoDrop (never run under it), and a test-only crate |
| [`android/`](android/README.md) | The Android app (Kotlin) |
| [`docs/`](docs/README.md) | Documentation |
| [`data/`](data/README.md), [`flatpak/`](flatpak/README.md), [`packaging/`](packaging/README.md) | Desktop entries and icon, the Flatpak manifest, and the scripts that build the other packages |
| [`scripts/`](scripts/README.md) | Checks and builds, for instance `check` and `two-machine-test` |
| [`third_party/`](third_party/README.md), [`patches/`](patches/uxplay/README.md) | UxPlay as upstream wrote it (GPL-3.0), and the patches OpenPlay builds it with |

The map from each feature to its crate is [docs/features-map.md](docs/features-map.md).

## Testing

```bash
cargo test --all            # unit and in-process tests
scripts/check               # what CI runs: fmt, clippy, tests, release build, MSRV, dependency audit, .deb (Linux)
```

There are four tiers, and each is said plainly in [docs/testing.md](docs/testing.md): unit, in-process loopback (two real peers in one process), a real desktop on one machine, and **two real machines, by hand**. That last tier has only been done in part: no run has the logs of both ends yet. `scripts/two-machine-test` prints the report a tester should paste into the issue.

## Documentation

- **Using it:** [User guide](docs/user-guide.md), [Install](docs/install.md), [Configuration](docs/configuration.md), [Troubleshooting](docs/troubleshooting.md), [Casting across networks](docs/reach.md)
- **How it is made:** [Requirements](docs/REQUIREMENTS.md), [Design](docs/DESIGN.md), [Architecture](docs/architecture.md), [Protocols](docs/protocols.md), [Crypto](docs/crypto.md)
- **Working on it:** [Contributing](docs/contributing.md), [Standards](docs/standards.md), [Testing](docs/testing.md), [Two-machine test](docs/two-machine-test.md), [Roadmap](docs/roadmap.md)
- [All documentation](docs/README.md) and the [changelog](CHANGELOG.md)

## Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), or go straight to the [good first issues](https://github.com/Developer1010x/open-play/labels/good%20first%20issue). AI tools are allowed; the rules for them, the issue and PR formats, and the review agents you can run on your own change are all in that file.

**The most useful thing most people can do is run it and tell us what happened.** No test here can replace an Apple TV, a Miracast dongle, or two machines on a real network. A failure report is as valuable as a success.

| Area | Difficulty |
|---|---|
| Running an OpenPlay cast between two real machines and reporting the result, with the logs of both | Easy |
| Testing against real AirPlay / Miracast hardware | Easy |
| Documentation corrections | Easy |
| Trying the Windows app and sharing a Windows screen | Easy |
| Installing the `.dmg` or the Flatpak on a clean computer | Easy |
| Sending AirPlay video over the encrypted channel | Medium |
| Trying [iPhone and Mac receiving](docs/airplay-rust-receiver.md) with real Apple devices | Easy |

Open an issue before a large change. Small fixes can go straight to a pull request. No CLA.

## Maintainers and contributors

Maintainers:

- [Prajwall Narayana](https://github.com/Developer1010x)
- Nikhil
- Bhavana
- Karthik

Contributors:

- Nikhil
- Bhavana
- Karthik

## Credits

Receiving from iPhones, iPads and Macs (Linux only, off by default) builds on **[UxPlay](https://github.com/FDH2/UxPlay)** by F. Duncanh and contributors, and on the work it inherits from RPiPlay, ShairPlay, PlayFair and dsafa22's AirplayServer. Its source is included as upstream wrote it, under its own licences (GPL-3.0, with LGPL-2.1+ and MIT parts), in `third_party/uxplay/`; OpenPlay builds it with the small patches in `patches/uxplay/`, so the binary it ships is a modified UxPlay. OpenPlay's own receiver in Rust (`openplay-airplay-rx`) is a port of UxPlay. See [third_party/README.md](third_party/README.md) for every author, licence and patch.

Live captions (being added; off by default, nothing is shown to users yet) use **[Whisper](https://github.com/openai/whisper)**, OpenAI's speech recognition model, run on the device only. They load it through **[whisper.cpp](https://github.com/ggml-org/whisper.cpp)** by Georgi Gerganov and the ggml authors (MIT) and its Rust bindings **[whisper-rs](https://codeberg.org/tazz4843/whisper-rs)** by tazz4843 and contributors (Unlicense). The model file is downloaded by the user, not shipped.

## Licence

OpenPlay is licensed under the GNU General Public License v3.0 or later. See [LICENSE](LICENSE).
