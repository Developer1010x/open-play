# Installing and running

v0.2.0 has a Linux x86_64 tarball and `.deb` on
[GitHub Releases](https://github.com/Developer1010x/open-play/releases). The
rest of this page is about building from source. CI also publishes Linux release
binaries as build artifacts, but they are not signed and not a distribution
channel.

## What works on which platform

Worth knowing before you spend time on the build:

| Platform | Sender | Receiver |
|---|---|---|
| Linux | All three protocols wired, none complete (see the README Status section) | Advertises, asks Allow and a code, shows video and plays sound — no cross-machine run on record |
| macOS | Capture untested; compile-checked by CI | Compile-checked by CI; untested |
| Windows | Built and tested by CI; no cast between two machines on record | Built and tested by CI; no cast between two machines on record |

"Wired" means the call path exists. It does **not** mean anyone has reported a
successful cast between two machines, or against a real receiver. If you run one,
say so in an issue either way. [two-machine-test.md](two-machine-test.md) is the
checklist for the Linux-to-Linux OpenPlay cast, and `scripts/two-machine-test`
collects the report.

CI's `cross-platform-check` job checks the crates that need neither GStreamer nor
PipeWire on macOS and Windows. On macOS it also installs GStreamer and runs
`cargo check` on `openplay-pipeline`, `-sender`, `-receiver` and `-app`. On Windows the
`Windows build and test` job builds every crate and runs all the tests. See
[contributing.md](contributing.md#ci-jobs).

On macOS and Windows capture is left to GStreamer's own elements
(`screencapturesrc`/`avfvideosrc` and `d3d11screencapturesrc`), and that path has
never been verified. The display size is read with CoreGraphics on macOS and
`GetSystemMetrics` on Windows, falling back to 1920x1080.

See the README Status section for the current picture, and its Security model
section before exposing a receiver to a network you do not control.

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
  see [packaging.md](packaging.md#wi-fi-direct-needs-d-bus-permission). Without
  this, Wi-Fi Direct silently finds no peers
- Linux, only for "Share computer sound": PulseAudio, or PipeWire with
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

### macOS

```bash
brew install gstreamer
```

Homebrew folded `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad`,
`gst-plugins-ugly`, `gst-libav` and the rest into the single `gstreamer`
formula, so those names now just resolve back to it — installing `gstreamer` is
the whole list. That formula depends on `libnice`, but confirm with
`gst-inspect-1.0 nice` rather than assuming, and confirm `x264enc` the same way.
CI compile-checks this; capture is untested — see the table above.

### AirPlay receiving (UxPlay)

Optional. Only needed to build the vendored UxPlay with `scripts/build-uxplay`
(see `third_party/README.md`). The receiver offers "Receive from iPhone or Mac", under **More**, when it finds the binary (path in `OPENPLAY_UXPLAY`, next to the receiver, or `target/uxplay/uxplay`); see `docs/uxplay-wiring.md`. Package names
are from UxPlay's own README (`third_party/uxplay/README.md`), plus the
GStreamer plugins listed above.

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

Sound is optional, works with OpenPlay, and with AirPlay as Sound Only, and is
captured only on Linux. OpenPlay needs these elements:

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

Binaries land at `target/release/openplay-sender` and
`target/release/openplay-receiver`, with the PC app at `target/release/openplay`.

## Running

On a computer, run the PC app, which shares and receives:

```bash
./target/release/openplay
```

A smart board needs only the receiver:

```bash
./target/release/openplay-receiver
```

On first launch the receiver makes a TLS certificate in the data directory (see
[configuration.md](configuration.md#data-directory)), advertises itself over
mDNS, listens on the configured port and shows the waiting page.

```bash
./target/release/openplay-sender
```

The sender looks for receivers on the local network. Pick one from the list, or
press **+ Add by address**. The badge (OpenPlay, AirPlay or Miracast) shows how
it will be cast to. Then press **Start casting**.

On Linux the first cast opens the XDG Desktop Portal dialog, where you choose a
screen or a single window (screens only on old portals). The choice is
remembered. Press **Choose another screen or window** in the sender, or start it
with `--pick-screen`, to choose again.

For an OpenPlay receiver, somebody has to press **Allow** on it. Then type the
6-digit code shown there into the sender. A remembered device does not need the
code, but Allow is always needed. See the README's
[Security model](../README.md#security-model).

If mDNS registration fails, the receiver says so on screen and keeps listening.
Add it on the sender by IP address and port.

### Verifying your setup without a receiver

The encoder is only probed once a cast starts, so you need something in the list
first. Use **+ Add by address**, choose Miracast, add any reachable address, then:

```bash
RUST_LOG=openplay_pipeline=debug ./target/release/openplay-sender
```

The log reports the selected encoder on the first cast attempt:

```
INFO openplay_pipeline::encoder: Selected encoder encoder=vah264enc label=... hw=true
```

`hw=false` means it fell back to x264 — see
[troubleshooting.md](troubleshooting.md#no-hardware-encoder-is-selected).

## Debian package

```bash
cargo build --release
packaging/build-deb.sh          # writes dist/openplay_<version>_<arch>.deb
sudo apt install ./dist/openplay_0.2.0_amd64.deb
```

The script stages the three binaries (`openplay`, `openplay-sender` and
`openplay-receiver`) plus everything under `data/` (desktop entry,
AppStream metainfo, icon, and the D-Bus policy file Wi-Fi Direct needs), and
computes the library `Depends` with `dpkg-shlibdeps` against the binaries it is
about to ship, so that list cannot drift.

Two sets of dependencies are listed by hand instead, because everything in them
is dlopen'd and leaves no ELF `NEEDED` entry for shlibdeps to find: the
**GStreamer plugin packages** (element factories, including `gstreamer1.0-nice`)
and the **GUI libraries** eframe/winit/glutin open through `libloading`. Omitting
either produces the same nasty shape of failure — a package that installs
cleanly and then fails at runtime.

**These lists and the ones above must stay in step.** If you change the plugin
requirements here, change `packaging/build-deb.sh` to match, and vice versa:

```bash
grep -n 'gst_deps=\|gui_deps=' packaging/build-deb.sh
```

CI builds this on every run in the `Build Release` job and attaches it as the
`openplay-deb` artifact. It is not published to any apt repository.

There is a manual, untested macOS `.dmg` workflow (`macos-dmg.yml`); see
[packaging.md](packaging.md#macos-dmg-untested).

## Flatpak

A manifest exists at `flatpak/org.openplay.OpenPlay.yml`, along with a desktop
entry, AppStream metainfo, D-Bus policy file under `data/`. CI builds a bundle
from it (`.github/workflows/flatpak.yml`, with the crate sources made by
`scripts/flatpak-sources`). **EXPERIMENTAL:** nobody has installed it on a clean
machine, and it is not published to a remote. See
[packaging.md](packaging.md#flatpak).
