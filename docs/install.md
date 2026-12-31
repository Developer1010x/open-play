# Installing OpenPlay

This page has two parts. The first installs the published files and is all most
people need. The second, from [Building from source](#building-from-source), is
for people who want to compile OpenPlay.

- [Which file do I need?](#which-file-do-i-need)
- [Check the download](#check-the-download)
- [Linux](#linux) · [macOS](#macos) · [Windows](#windows) · [Android](#android)
- [Firewall](#firewall)
- [Start it from a terminal](#start-it-from-a-terminal)
- [Update](#update) · [Remove](#remove)
- [Building from source](#building-from-source)

After installing, go on with [your first cast](user-guide.md#your-first-cast).

## Which file do I need?

All files are on the
[page of the latest release](https://github.com/Developer1010x/open-play/releases/latest).
The names below are those of version 1.0.0. A later version has another number in
the name. A release older than 1.0.0 has only the `.deb` and the tarball for Linux.

| Your device | File |
|---|---|
| Ubuntu 24.04 or newer, and Debian-based systems as new as that | `openplay_1.0.0_amd64.deb` |
| Another Linux, 64-bit (x86_64) | `OpenPlay-1.0.0.flatpak` |
| Linux, without a package | `openplay-1.0.0-linux-x86_64.tar.gz` |
| Mac with Apple Silicon, macOS 13 or newer | `OpenPlay-1.0.0-macos-arm64.dmg` |
| Windows 10 or 11, 64-bit | `OpenPlay-1.0.0-windows-x64-setup.exe` |
| Android phone or tablet, Android 8.0 or newer | `OpenPlay-1.0.0-android-phone.apk` |
| Android board or TV box that only receives | `OpenPlay-1.0.0-android-board.apk` |

There is no file for a Mac with an Intel processor or for Linux on ARM.

How far each one was tried:

- **Linux** is tested most. The Flatpak is new.
- **macOS:** casts and Quick Send were tried by hand from a Mac.
- **Windows** is new. It was installed on one Windows 10 PC so far.
- **Android** was tried on one tablet, never on a phone.

An Android file whose name ends in `-debug.apk` is signed with a test key. It
works, but a later version signed with the real key cannot be installed over it;
see [Update](#update).

## Check the download

`SHA256SUMS` on the same page has the checksum of every file. Download it to the
same folder. If the values differ, delete the file and download it again.

```bash
# Linux: prints "OK" after the name of each file you have
sha256sum -c SHA256SUMS --ignore-missing

# macOS: compare the result with the line in SHA256SUMS
shasum -a 256 OpenPlay-1.0.0-macos-arm64.dmg
```

```powershell
# Windows, in PowerShell: compare the result with the line in SHA256SUMS
Get-FileHash OpenPlay-1.0.0-windows-x64-setup.exe -Algorithm SHA256
```

## Linux

### The .deb

```bash
sudo apt install ./openplay_1.0.0_amd64.deb
```

Keep the `./`, so that apt takes the file and also installs what it needs. The
menu then has **OpenPlay** and **OpenPlay Receiver**.

Sharing the screen goes through your desktop's portal. If no window asks what to
share, see [troubleshooting](troubleshooting.md#the-portal-dialog-never-appears-linux).

### The Flatpak

You need Flatpak and the Flathub remote, which has the system parts OpenPlay uses.

```bash
flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak install --user ./OpenPlay-1.0.0.flatpak
flatpak run org.openplay.OpenPlay
```

Two limits of the Flatpak:

- **Received files.** The package has no access to your Downloads folder, so files
  from Quick Send may not be there. Give it access before you receive files:

  ```bash
  flatpak override --user --filesystem=xdg-download org.openplay.OpenPlay
  ```

- **Miracast over Wi-Fi Direct** does not work in it.

### The tarball

It has the three programs and no menu entries. It does not install the libraries
they need, so install the plugin packages under [Prerequisites](#prerequisites)
first. The programs are built on Ubuntu 24.04 and may not start on an older
system.

```bash
tar -xzf openplay-1.0.0-linux-x86_64.tar.gz
./openplay-1.0.0-linux-x86_64/openplay
```

## macOS

1. Open the `.dmg` and drag OpenPlay to Applications.
2. Open OpenPlay. macOS blocks it the first time, because it is not signed by
   Apple.
3. Open **System Settings**, **Privacy & Security**, scroll down to Security and
   press **Open Anyway** next to the line about OpenPlay. The button is there only
   after the first try. Confirm with your password.

Do this only for a file from the release page whose checksum is right.

OpenPlay needs these permissions. All are under **System Settings**, **Privacy &
Security**:

| Permission | Needed for | When |
|---|---|---|
| **Screen Recording** (newer macOS: Screen & System Audio Recording) | Sharing this screen | macOS asks at the first cast. Open OpenPlay again after you turn it on |
| **Local Network** | Finding other devices | Say yes if macOS asks |
| **Accessibility** | Letting a phone control this Mac. Nothing else needs it | OpenPlay never asks. Turn it on by hand, then open OpenPlay again |

If macOS asks whether OpenPlay may accept incoming connections, choose Allow. It
is needed to receive.

After an update macOS can forget a permission, because the app is not signed. If
sharing fails then, turn the permission off and on again.

## Windows

1. Run the `.exe`. Windows says "Windows protected your PC", because the installer
   is not signed. Choose **More info**, then **Run anyway**. Do this only for a
   file from the release page whose checksum is right.
2. The installer can install for everybody or only for you. Installing for
   everybody needs an administrator.
3. Leave **Allow OpenPlay through Windows Firewall on private networks (needed to
   receive)** ticked. It is offered only when you install for everybody. Otherwise
   Windows asks when you first receive: allow private networks.
4. Start **OpenPlay** or **OpenPlay Receiver** from the Start menu.

The firewall rule is for **private** networks. If Windows calls your home network
public, other devices cannot reach this computer: change the network to private in
the Windows network settings.

## Android

1. Download the `.apk` on the device and open it. Use the phone app for a phone or
   tablet, and the board app for a board that only receives. Both can be installed
   on one device.
2. Android asks whether this app (your browser, for example) may install apps.
   Allow it, and turn it off again afterwards if you like.
3. Open **OpenPlay**. Receiving needs no permission.

The phone app asks for a permission when a feature needs it: to capture the screen
at each share, the microphone permission for **Share phone sound** (it takes what
apps play, not the microphone), the camera for **Use as webcam**, and notification
access for **Notice Sync**.

## Firewall

A device that only **shares** needs no change. A device that **receives** must let
these in:

| Port | For |
|---|---|
| TCP 7290 | OpenPlay connections. [`port`](configuration.md#keys) changes it |
| UDP 5353 | Being found by name on the network |
| UDP, ports chosen for each cast | The picture, sound and files. Often works without a rule |

Allow them on your own network only, never from the internet. On Ubuntu with
`ufw`, with your own network in place of `192.168.1.0/24`:

```bash
sudo ufw allow from 192.168.1.0/24 to any port 7290 proto tcp
sudo ufw allow from 192.168.1.0/24 to any port 5353 proto udp
```

If a cast connects and no picture comes, allow UDP from the same network too:

```bash
sudo ufw allow from 192.168.1.0/24 proto udp
```

For Tailscale and other VPNs, see [reach.md](reach.md).

Receiving from Apple devices uses other ports. OpenPlay's own receiver listens on
TCP 7000, or on any free port when that one is taken. UxPlay uses TCP and UDP 47000
to 47002.

## Start it from a terminal

Start OpenPlay from a terminal for the
[command line](user-guide.md#the-command-line), or to read its log. There is no
log file.

| Installed from | Command |
|---|---|
| `.deb` | `openplay`, `openplay-receiver` or `openplay-sender` |
| Flatpak | `flatpak run org.openplay.OpenPlay`. For the receiver: `flatpak run --command=openplay-receiver org.openplay.OpenPlay` |
| Tarball | `./openplay` in its folder |
| macOS | `/Applications/OpenPlay.app/Contents/MacOS/openplay` |
| Windows | `& "C:\Program Files\OpenPlay\bin\openplay.exe"` in PowerShell, when it is installed for everybody. Installed only for you: right-click its Start menu entry and choose **Open file location** to find the folder |

Add the command after it, for example `openplay list`.

## Update

OpenPlay does not look for updates. Download the new file from the
[release page](https://github.com/Developer1010x/open-play/releases/latest) and
close OpenPlay first. Update **both** devices: two versions that speak differently
refuse each other and say so.

| System | How |
|---|---|
| `.deb` | `sudo apt install ./` and the new file, as at first |
| Flatpak | `flatpak uninstall --user org.openplay.OpenPlay`, then install the new file. Your settings stay |
| Tarball | Unpack the new one and delete the old folder |
| macOS | Drag the new OpenPlay to Applications and replace the old one. The first-start steps can come again |
| Windows | Run the new installer |
| Android | Open the new `.apk`. If Android refuses it because the signature is different, remove the old app first. Its settings and remembered devices are then lost |

Settings and remembered devices are kept unless the table says otherwise.

## Remove

| System | How |
|---|---|
| `.deb` | `sudo apt remove openplay` |
| Flatpak | `flatpak uninstall --user org.openplay.OpenPlay` (add `--delete-data` to delete its settings too) |
| Tarball | Delete the folder |
| macOS | Move OpenPlay from Applications to the Trash |
| Windows | **Uninstall OpenPlay** in the Start menu. It removes the firewall rules too |
| Android | Remove the app as any other. This deletes its settings |

On a computer the settings and the remembered devices stay. To remove those as
well, delete the [settings folder](configuration.md#where-the-file-lives) and the
[data folder](configuration.md#data-directory).

## Building from source

You need this only to change OpenPlay, or for a system without a published file.

## Prerequisites

- Rust **1.88** or later (`rust-version` in the root `Cargo.toml`, also pinned in
  the `MSRV` CI job)
- GStreamer 1.22 or later, with `gst-plugins-base`, `gst-plugins-good`,
  `gst-plugins-bad` (`webrtcbin`, `h264parse`), `gst-plugins-ugly` (for the
  `x264enc` fallback), the GStreamer PipeWire plugin (for `pipewiresrc` on
  Linux), and **the `nice` plugin from libnice**
- Linux: PipeWire, and `xdg-desktop-portal` plus a backend
  (`xdg-desktop-portal-gnome`, `-kde` or `-wlr`)
- Linux, for Miracast Wi-Fi Direct: `wpa_supplicant` with D-Bus support, **plus
  the D-Bus policy file from `data/dbus/` and membership of the `netdev` group** —
  see [packaging.md](packaging.md#wi-fi-direct-needs-d-bus-permission). The `.deb`
  installs the policy file, not the membership. Without
  this, Wi-Fi Direct silently finds no peers
- Linux, only for "Share sound too" and "Sound Only": PulseAudio, or PipeWire with
  `pipewire-pulse`. See [Sound](#sound)

### The `nice` plugin, specifically

Read this one before filing a WebRTC bug. `webrtcbin` lives in
`gst-plugins-bad`, but the ICE implementation it needs lives in **libnice** and
is packaged separately on every distribution. Installing `gst-plugins-bad` alone
is not enough.

The failure mode is nasty because nothing errors early: `webrtcbin` constructs
fine, and then **refuses every `sink_%u` pad request**, so the pipeline never
links and a cast dies with no message that names the cause. This was hit for
real during the WebRTC work, on a machine where every other GStreamer package
was already installed, which is why it gets a section of its own.

Check before anything else:

```bash
gst-inspect-1.0 nice        # must print a plugin with nicesrc and nicesink
```

Data channels (protocol 3, used by Quick Send and Shared Clipboard) also need
the `sctp` plugin from `gst-plugins-bad` (`gst-inspect-1.0 sctpenc sctpdec`). Without
it a cast still works, but the receiver says in `SessionAccept` that it has no
data channels and no ability can be used.

`No such element or plugin 'nice'` means install the package for your
distribution below. The same requirement applies to
`cargo test --all`: `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` asserts
the plugin is present up front, so the suite fails loudly rather than obscurely
on a machine without it.

### Ubuntu / Debian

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

The `-dev` packages and the plugin packages are **not** interchangeable, and the
overlap in their names hides that. `libgstreamer-plugins-base1.0-dev` gives you
headers and `libgstreamer-plugins-base1.0-0`; the `appsink` and `videoconvert`
*factories* come from `gstreamer1.0-plugins-base`, which the dev package does not
depend on. List it explicitly rather than relying on some other plugin package
happening to pull it in.

What each of the rest supplies:

- `gstreamer1.0-plugins-good` — `rtph264pay` / `rtph264depay`
- `gstreamer1.0-plugins-bad` — `webrtcbin` and `h264parse`; the *runtime* twin of
  `libgstreamer-plugins-bad1.0-dev`, not a substitute for it
- `gstreamer1.0-plugins-ugly` — `x264enc`, the universal software encoder
- `gstreamer1.0-libav` — `avdec_h264`, the software decode fallback the receiver
  needs on any machine without a working VA-API or NVENC decoder
- `gstreamer1.0-nice` — the ICE plugin, from the `libnice` source package; on
  Ubuntu it lives in **universe**
- `gstreamer1.0-pipewire` — `pipewiresrc`, which Linux capture feeds into.
  `libpipewire-0.3-dev` alone is not enough at runtime

For hardware encoding, both `vah264enc` and `nvh264enc` come from
`gstreamer1.0-plugins-bad`; VA-API also needs a working `libva` driver
(`intel-media-va-driver` or `mesa-va-drivers`) and NVENC needs the NVIDIA
driver.

### Fedora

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

Two Fedora-specific things:

**The `nice` plugin is `libnice-gstreamer1`**, from the `libnice` source
package. It is **not** part of `gstreamer1-plugins-bad-free`, so installing the
bad-plugins package does not get you `webrtcbin`'s ICE backend.

**`avdec_h264` is not in Fedora proper.** It comes from `gstreamer1-libav`,
which lives in RPM Fusion (free). That matters on the receive side only, and
only where hardware decode is unavailable: `build_decoder_element()` tries
`vah264dec` then `nvh264dec`, and its single software fallback is `avdec_h264`
— there is no openh264 path. A Fedora receiver with a working VA-API driver
never notices; one without it fails to build a decode chain at all. Install
`gstreamer1-libav` from RPM Fusion if you need the fallback.

### Arch

```bash
sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad \
  gst-plugins-ugly gst-libav gst-plugin-pipewire libnice pipewire \
  xdg-desktop-portal
```

On Arch the plugin is inside the base `libnice` package
(`/usr/lib/gstreamer-1.0/libgstnice.so`) rather than a separate one.

### macOS build packages

```bash
brew install gstreamer
```

Homebrew folded `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad`,
`gst-plugins-ugly`, `gst-libav` and the rest into the single `gstreamer`
formula, so those names now just resolve back to it — installing `gstreamer` is
the whole list. That formula depends on `libnice`, but confirm with
`gst-inspect-1.0 nice` rather than assuming, and confirm `x264enc` the same way.

### AirPlay receiving (UxPlay)

Optional. Only needed to build the vendored UxPlay with `scripts/build-uxplay`
(see `third_party/README.md`). The receiver offers "Receive from iPhone or
Mac (AirPlay)", under **More**, on Linux only and only when it finds the binary:
the path in `OPENPLAY_UXPLAY`, next to the receiver, `/usr/lib/openplay/uxplay`, or
`target/uxplay/uxplay`. The published files do not contain it. See
[uxplay-wiring.md](uxplay-wiring.md). Package names are from UxPlay's own README
(`third_party/uxplay/README.md`), plus the GStreamer plugins listed above.

```bash
# Debian / Ubuntu
sudo apt install cmake pkg-config libssl-dev libplist-dev \
  libavahi-compat-libdnssd-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-libav

# Fedora
sudo dnf install cmake openssl-devel libplist-devel avahi-compat-libdns_sd-devel \
  gstreamer1-devel gstreamer1-plugins-base-devel

# Arch
sudo pacman -S cmake openssl libplist avahi gst-plugins-base

# macOS (dns_sd is part of the system)
brew install cmake libplist openssl@3
```

Built on macOS on 13 December 2026 (`UxPlay version 1.73.7`). On Linux,
`.github/workflows/uxplay.yml` builds it in CI when the vendored code, the
patches or the build script change.

### Sound

Sound is optional. It goes to OpenPlay receivers, and to AirPlay ones as Sound
Only. It is captured on Linux, and on Windows by code nobody has run on a Windows
computer yet; not on macOS. On Linux OpenPlay needs these elements:

| Element | Needed on | Ubuntu package |
|---|---|---|
| `pulsesrc` | Sender | `gstreamer1.0-plugins-good` |
| `opusenc` | Sender | `gstreamer1.0-plugins-base` |
| `rtpopuspay` | Sender | `gstreamer1.0-plugins-good` |
| `rtpopusdepay` | Receiver | `gstreamer1.0-plugins-good` |
| `opusdec` | Receiver | `gstreamer1.0-plugins-base` |
| `autoaudiosink` | Receiver | `gstreamer1.0-plugins-good` |

Check any one with `gst-inspect-1.0 <element>`.

## Building

```bash
git clone https://github.com/Developer1010x/open-play.git
cd open-play
cargo build --release
```

The programs are then `target/release/openplay` (the PC app),
`target/release/openplay-receiver` and `target/release/openplay-sender`. Start one
of them:

```bash
./target/release/openplay
```

On Windows, CI builds every crate and runs all the tests; its job "Windows build
and test" in `.github/workflows/ci.yml` shows the set-up. The Android apps have
their own steps in [android/README.md](../android/README.md).

### Build options

Live captions are off in a normal build. They need one feature, and CMake and
libclang to compile the speech engine:

```bash
cargo build --release -p openplay-app -p openplay-receiver \
  --features openplay-app/captions-whisper,openplay-receiver/captions-whisper
```

See [live-captions-design.md](live-captions-design.md).

### Check the encoder without a receiver

The encoder is chosen when a cast starts, so something must be in the list. Press
**Not listed?**, open **More**, choose Miracast and add any reachable address.
Then share to it from a program started like this:

```bash
RUST_LOG=openplay_pipeline=debug ./target/release/openplay-sender
```

The log names the encoder at the first try:

```
INFO openplay_pipeline::encoder: Selected encoder encoder=vah264enc label=... hw=true
```

`hw=false` means the software encoder; see
[troubleshooting.md](troubleshooting.md#no-hardware-encoder-is-selected).

### Build the packages

```bash
cargo build --release
packaging/build-deb.sh          # writes dist/openplay_<version>_<arch>.deb
```

The `.deb` lists the GStreamer plugin packages and the GUI libraries by hand,
because they are loaded at run time and `dpkg-shlibdeps` does not see them. **That
list and the packages above must stay in step.** If you change one, change the
other:

```bash
grep -n 'gst_deps=\|gui_deps=' packaging/build-deb.sh
```

The `.dmg` (`packaging/build-dmg.sh`), the Windows installer
(`packaging/windows/build-installer.ps1`) and the Flatpak
(`flatpak/org.openplay.OpenPlay.yml`) are described in
[packaging.md](packaging.md).
