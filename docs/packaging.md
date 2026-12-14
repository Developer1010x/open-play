# Packaging and system integration

What lives under `data/` and `flatpak/`, what each file is for, and where to
install it. Nothing here is installed by `cargo build` — these are for
distribution packages and for making Wi-Fi Direct work on a developer machine.

## `data/`

| File | Installs to | Purpose |
|---|---|---|
| `org.openplay.OpenPlay.desktop` | `/usr/share/applications/` | Desktop entry for `openplay`, the PC app |
| `org.openplay.OpenPlay.Receiver.desktop` | `/usr/share/applications/` | Desktop entry for `openplay-receiver`, the receive-only app |
| `org.openplay.OpenPlay.metainfo.xml` | `/usr/share/metainfo/` | AppStream metadata for software centres |
| `icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg` | `/usr/share/icons/hicolor/scalable/apps/` | Application icon |
| `dbus/org.openplay.wpa.conf` | `/etc/dbus-1/system.d/` | D-Bus policy for wpa_supplicant access |


The first desktop entry launches `openplay`, the PC app, which can share and
receive. The second launches `openplay-receiver`, which only receives. It is
for a receive-only device such as a smart board, where nobody has a terminal to
start the receiver from. Both use the same icon. The `.deb` installs both; the
Flatpak manifest installs only the first.

Validate the first three after editing:

```bash
desktop-file-validate data/org.openplay.OpenPlay.desktop
desktop-file-validate data/org.openplay.OpenPlay.Receiver.desktop
appstreamcli validate data/org.openplay.OpenPlay.metainfo.xml
```

## Wi-Fi Direct needs D-Bus permission

This is the part most likely to bite you, and it is a prerequisite rather than a
packaging nicety.

Miracast Wi-Fi Direct talks to **wpa_supplicant over the system D-Bus**, not
through NetworkManager. An unprivileged user cannot do that by default, so
`MiracastSession::start_wifi_direct` fails to start the P2P manager and no peers
are ever found.

The shipped policy file grants access to the **`netdev`** group:

```bash
sudo install -Dm644 data/dbus/org.openplay.wpa.conf \
  /etc/dbus-1/system.d/org.openplay.wpa.conf

sudo usermod -aG netdev "$USER"      # log out and back in for this to take effect
sudo systemctl reload dbus
```

Confirm it worked:

```bash
groups | grep netdev
busctl --system tree fi.w1.wpa_supplicant1     # should not be empty
```

There is deliberately no `<policy context="default">` fallback in the file, and
there is no polkit rule. The `.deb` installs the policy to
`/usr/share/dbus-1/system.d/`.

MICE (both devices on the same network) needs none of this. It is only Wi-Fi
Direct that requires D-Bus access.

## Flatpak

`flatpak/org.openplay.OpenPlay.yml` targets the GNOME 47 runtime with the
`rust-stable` SDK extension and would install both binaries plus the desktop
entry, metainfo and icon.

**It has never been built.** `flatpak-builder` is not installed on the machine
this was written on, so nothing below has run. What changed: the old blocker
(`cargo --offline` with no crate sources) is addressed. The manifest now lists
`cargo-sources.json`, which `scripts/flatpak-sources` generates from
`Cargo.lock` with `flatpak-cargo-generator.py` (pinned to a commit and a SHA-256).
The generator was run against the real `Cargo.lock` and produced 580 crate
archives (~320 KB); it is gitignored and regenerated before every build, so it
cannot drift. The manifest also builds x264 and the x264 element of
gst-plugins-ugly 1.24.10, because the GNOME runtime ships no H.264 encoder.

Not known, and the CI step below checks it: whether the GNOME 47 runtime ships
`webrtcbin` and the `nice` plugin, whether the runtime's GStreamer is 1.24.10-
compatible with the ugly plugin built here, whether the SDK has `nasm` for x264,
and whether anything decodes H.264 (`avdec_h264` lives in the separate
`org.freedesktop.Platform.ffmpeg-full` extension, which is not declared yet; the
receiver may fall back to VA-API only). GNOME 47 is also past its support
window; moving to a newer runtime is a one-line change once a build is green.

To build the bundle: `.github/workflows/flatpak.yml` (Actions, *Flatpak*, *Run
workflow*, or `gh workflow run flatpak.yml --ref <branch>`). It generates the
sources, runs `flatpak-builder`, writes `OpenPlay-<version>.flatpak` and its
`.sha256`, installs it, and fails if `webrtcbin`, `nice`, `x264enc`,
`rtph264pay`, `opusenc` or `pipewiresrc` is missing inside the sandbox. It can
also be called from `release.yml` with `workflow_call`; that is not wired yet.

Locally:

```bash
scripts/flatpak-sources
flatpak-builder --user --install --force-clean --install-deps-from=flathub build flatpak/org.openplay.OpenPlay.yml
```

It is not published to any remote.

### Known limitations, once it does build

**Wi-Fi Direct will not work under Flatpak.** Nothing grants access to
`fi.w1.wpa_supplicant1` on the system bus. `--system-talk-name=fi.w1.wpa_supplicant1`
would be required, and it is a broad permission worth thinking about before
granting. MICE and AirPlay are unaffected.

**GStreamer plugins come from the runtime.** The manifest builds no GStreamer
modules of its own, so the available elements are whatever
`org.gnome.Platform//47` ships. Hardware encoders needing a plugin outside the
runtime, or driver access beyond `--device=dri`, may not be found — expect the
x264 fallback more often than on a host build.

That caveat bites hardest on WebRTC. `webrtcbin` needs the `nice` plugin from
libnice, which is a separate package from `gst-plugins-bad` on every
distribution and should not be assumed present in the runtime. Absent it,
`webrtcbin` constructs and then refuses every pad request, so casts fail with no
useful error. Check inside the sandbox before concluding the app is broken:

```bash
flatpak run --command=gst-inspect-1.0 org.openplay.OpenPlay nice
```

If that finds nothing, the manifest needs a libnice module built with its
GStreamer plugin enabled. See
[install.md](install.md#the-nice-plugin-specifically).

Screen capture should work: `--socket=wayland` plus the portal access every
sandbox has by default lets `ashpd` reach the XDG Desktop Portal, the same path
used outside the sandbox. The manifest asks for no
`--talk-name=org.freedesktop.portal.*`, because those names are already
reachable by default.

The manifest requests `--socket=pulseaudio`, for sharing and playing computer
sound. The Flatpak build has not been run with sound.

## CI artifacts

`.github/workflows/nightly.yml` builds `master` daily (only when it has a new
commit) and keeps the `.deb`, tarball and `SHA256SUMS` as a workflow artifact for
14 days. It is not a release. See [releasing.md](releasing.md).

The `Build Release` job uploads `openplay-sender` and `openplay-receiver` as a
GitHub Actions artifact named `openplay-binaries`. These are unsigned Linux
build outputs for convenience, not a release channel.

## Not yet packaged

Homebrew, Winget and AUR are listed as areas where help is useful in
[contributing.md](contributing.md). Note that macOS and Windows packaging is
premature while capture on both platforms is untested — see
[install.md](install.md).

Whatever the format, a package must pull in the **`nice` GStreamer plugin**
alongside the other plugins, or every OpenPlay cast fails on a machine that
installed only the package. Sound also needs the PulseAudio and Opus elements
(see [install.md](install.md#sound)). `packaging/build-deb.sh` is the reference for what
that set is: it lists the GStreamer plugin packages and the GUI libraries by
hand, because both are dlopen'd and `dpkg-shlibdeps` sees neither, and its
comments record why each entry is there. Keep any new packaging in step with
that list and with [install.md](install.md#prerequisites).
