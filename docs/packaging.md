# Packaging and system integration

How each package is built, what is in it, what was tried, and the files under `data/`
that go into it. Nothing here is installed by `cargo build`.

| Package | Built by | Workflow | Tried |
|---|---|---|---|
| `openplay_<version>_amd64.deb` | `packaging/build-deb.sh` | `ci.yml`, `nightly.yml`, `release.yml` | Installed and used by hand on Linux |
| `openplay-<version>-linux-x86_64.tar.gz` | `release.yml` | `release.yml` | The three programs, the README and the licence; it brings no libraries |
| `OpenPlay-<version>.flatpak` | `flatpak/org.openplay.OpenPlay.yml` | `flatpak.yml` | Installed by the workflow; no cast from it on record |
| `OpenPlay-<version>-macos-arm64.dmg` | `packaging/build-dmg.sh` | `macos-dmg.yml` | Its `--help` is run by the workflow; no install on a clean Mac on record |
| `OpenPlay-<version>-windows-x64-setup.exe` | `packaging/windows/build-installer.ps1` | `windows-installer.yml` | Installed on one Windows 10 PC |
| `OpenPlay-<version>-android-phone.apk`, `-board.apk` | Gradle, in `android/` | `android-app.yml` | See [android/README.md](../android/README.md) |

The Flatpak, the `.dmg` and the Windows installer were built in the release dry runs
of 31 December 2026. Built is not the same as tried. How they are published is in [releasing.md](releasing.md).

## `data/`

| File | Installs to | Purpose |
|---|---|---|
| `org.openplay.OpenPlay.desktop` | `/usr/share/applications/` | Desktop entry for `openplay`, the PC app |
| `org.openplay.OpenPlay.Receiver.desktop` | `/usr/share/applications/` | Desktop entry for `openplay-receiver`, the receive-only app |
| `org.openplay.OpenPlay.metainfo.xml` | `/usr/share/metainfo/` | AppStream metadata for software centres |
| `icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg` | `/usr/share/icons/hicolor/scalable/apps/` | Application icon |
| `dbus/org.openplay.wpa.conf` | `/usr/share/dbus-1/system.d/` (`.deb`), or `/etc/dbus-1/system.d/` by hand | D-Bus policy for wpa_supplicant access |
| `autostart/org.openplay.OpenPlay.Receiver.desktop` | `/usr/share/doc/openplay/examples/autostart/` (`.deb`) | An example for meeting-room screens: an administrator copies it to `/etc/xdg/autostart` |

The first desktop entry launches `openplay`, the PC app, which can share and
receive. The second launches `openplay-receiver`, which only receives. It is
for a receive-only device such as a smart board, where nobody has a terminal to
start the receiver from. Both use the same icon. The `.deb` and the Flatpak manifest install both.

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

## Debian package

```bash
cargo build --release
packaging/build-deb.sh dist
```

The script takes the version from `[workspace.package]` in `Cargo.toml`. Library
dependencies come from `dpkg-shlibdeps`; the GStreamer plugins and the GUI libraries
are listed by hand, because they are loaded at run time and that tool cannot see them.
If `scripts/build-uxplay` was run first, UxPlay goes into the package with its licence
and a source offer. The release and CI jobs do not run it, so their `.deb` has no
UxPlay.

The `.deb` is built on Ubuntu 24.04 and is for that release and newer.

## Flatpak

`flatpak/org.openplay.OpenPlay.yml` targets the GNOME 47 runtime with the
`rust-stable` SDK extension. It installs the three programs, both desktop entries, the
metainfo and the icon.

**Status:** `flatpak.yml` builds the bundle, installs it, and fails if `webrtcbin`,
`nice`, `x264enc`, `rtph264pay`, `opusenc` or `pipewiresrc` is missing inside the
sandbox. It passed in the release dry runs of 31 December 2026. No cast to or from the
Flatpak is on record.

- The build is offline. `scripts/flatpak-sources` writes `cargo-sources.json` from
  `Cargo.lock`; the file is ignored by git and made again before every build.
- The manifest builds x264 and the x264 element of gst-plugins-ugly 1.24.10, because
  the GNOME runtime ships no H.264 encoder.
- Not checked: whether anything in the sandbox decodes H.264 on a computer with no
  hardware decoder. `avdec_h264` lives in the `org.freedesktop.Platform.ffmpeg-full`
  extension, which the manifest does not declare.
- GNOME 47 is an old runtime. A newer one brings another GStreamer, and the ugly
  plugin built here must match it.

To build the bundle on GitHub: Actions, *Flatpak*, *Run workflow*, or
`gh workflow run flatpak.yml --ref <branch>`. A release tag runs it too, through
`workflow_call` from `release.yml`.

Locally:

```bash
scripts/flatpak-sources
flatpak-builder --user --install --force-clean --install-deps-from=flathub build flatpak/org.openplay.OpenPlay.yml
```

It is not on Flathub or any other remote; the file is attached to a release.

### Known limitations

**Wi-Fi Direct will not work under Flatpak.** Nothing grants access to
`fi.w1.wpa_supplicant1` on the system bus. `--system-talk-name=fi.w1.wpa_supplicant1`
would be required, and it is a broad permission worth thinking about before
granting. MICE and AirPlay are unaffected.

**Most GStreamer plugins come from the runtime.** Only `x264enc` is built by the
manifest. A hardware encoder that needs a plugin outside the runtime, or a driver
beyond `--device=dri`, may not be found, so expect x264 more often than on a normal
install. To see what is there:

```bash
flatpak run --command=gst-inspect-1.0 org.openplay.OpenPlay nice
```

Screen capture should work: `--socket=wayland` plus the portal access every
sandbox has by default lets `ashpd` reach the XDG Desktop Portal, the same path
used outside the sandbox. The manifest asks for no
`--talk-name=org.freedesktop.portal.*`, because those names are already
reachable by default.

The manifest requests `--filesystem=xdg-download`, the one folder of the user it
may write to, because "Quick Send" saves received files there (`downloads_dir`
in `openplay-common`). Not yet tried with an installed bundle.

The manifest requests `--socket=pulseaudio`, for sharing and playing computer
sound. No run of the Flatpak with sound is on record.

## CI artifacts

`.github/workflows/nightly.yml` builds `master` daily (only when it has a new
commit) and keeps the `.deb`, tarball and `SHA256SUMS` as a workflow artifact for
14 days. It is not a release. See [releasing.md](releasing.md).

The `Build Release` job of `ci.yml` uploads `openplay`, `openplay-sender` and
`openplay-receiver` as `openplay-binaries`, and the package as `openplay-deb`. These
are unsigned Linux build outputs, not a release channel.

<a id="macos-dmg-untested"></a>

## macOS `.dmg`

`packaging/build-dmg.sh` builds `OpenPlay.app` and
`dist/OpenPlay-<version>-macos-<arch>.dmg`. `macos-dmg.yml` runs it on `macos-15`, by
hand or from `release.yml`, and uploads the `.dmg` and a log as a workflow artifact.
The app needs macOS 13 or newer, and the published file is for Apple Silicon only.

**Status:** the workflow builds it, signs it ad hoc and runs `openplay --help` with an
emptied environment. That proves that no library still points at `/opt/homebrew` or
`/usr/local`. It is not a cast, and no install on a clean Mac is on record.

How it works, and why this way:

- **Homebrew GStreamer, copied into the bundle**, rather than the official
  GStreamer `.pkg` (needs a runtime installer and a different layout) or
  `dylibbundler` (follows linked libraries only; plugins are dlopen'd and must be
  copied by name anyway). The script copies a fixed plugin list, walks `otool -L`
  recursively into `Contents/Frameworks` and rewrites install names to `@rpath`
  with `install_name_tool`. A missing required plugin fails the build; `nice` is
  on the list because WebRTC needs it.
- **Layout:** real executables in `Contents/MacOS/bin/`; `Contents/MacOS/openplay`
  (and `-sender`, `-receiver`) are small compiled launcher stubs (not scripts:
  codesign rejects an unsigned script in `Contents/MacOS`) that set `GST_PLUGIN_SYSTEM_PATH_1_0`,
  `GST_PLUGIN_SCANNER_1_0`, `GST_REGISTRY_1_0` (under `~/Library/Caches/OpenPlay`)
  and the GIO module path at the bundle. The GIO module (glib-networking) is for
  `wss://` signaling.
- **Ad-hoc signed only** (`codesign --sign -`), because Apple Silicon kills a
  binary whose signature `install_name_tool` broke. It is not Developer ID signed
  and not notarised, so Gatekeeper blocks it; the user steps are in the README.

Open points:

- The app needs the Screen Recording permission, which macOS asks for at the first
  capture, and the local network permission.
- Homebrew paths are per formula: the `nice` plugin comes from the separate
  `libnice-gstreamer` formula, and the script takes every plugin from the keg it
  lives in.
- The script builds for the machine it runs on, and the workflow has Apple Silicon
  runners only.

<a id="windows-installer-untested"></a>

## Windows installer

**Status:** the workflow builds the installer, installs it silently, starts
`openplay.exe --help` from it and removes it. A person has installed it on one Windows
10 PC. It is not signed.

Files: `packaging/windows/openplay.iss` (Inno Setup script),
`packaging/windows/build-installer.ps1` (stage, compile, smoke test, checksum)
and `.github/workflows/windows-installer.yml` (by hand, or called by `release.yml`;
publishes nothing itself). Run it alone with:

```bash
gh workflow run windows-installer.yml
```

It uploads `openplay-windows-installer-UNTESTED` (the `.exe` and a `.sha256`) and
`openplay-windows-installer-logs`.

### Choice of installer tool: Inno Setup 6

| Tool | Verdict |
|---|---|
| **Inno Setup 6** | **Chosen.** One text script, one `ISCC.exe`, already on or one `choco install` away from the runner, no signing needed, silent flags (`/VERYSILENT`) for the CI install smoke test, a simple uninstaller and firewall hooks. GStreamer's own 1.28+ installer is also Inno Setup, so the silent switches are the same ones. |
| WiX Toolset v4+ | Produces a proper MSI, but needs the .NET tool, XML authoring and component GUID/harvesting for a tree of hundreds of DLLs. More moving parts for the same result at this stage. Worth revisiting only if someone needs MSI for managed deployment. |
| NSIS | Works and is similar, but its scripting is older and less checked; no advantage over Inno Setup here. |
| MSIX | Needs a code-signing certificate to install at all, which this project does not have. Rejected. |
| cargo-wix | WiX with Cargo glue; inherits WiX's cost and cannot bundle the GStreamer tree on its own. Rejected. |

### How GStreamer is included

The official GStreamer MSVC x86_64 installer (pinned version, sha256 verified in
the workflow) is run on the build machine. `build-installer.ps1` then copies, from
it, **every DLL in `bin\`**, the plugins on an allowlist from `lib\gstreamer-1.0\`
and `gst-plugin-scanner.exe`, into the same relative layout GStreamer itself uses
(`bin\`, `lib\gstreamer-1.0\`, `libexec\gstreamer-1.0\`), with the three
OpenPlay executables placed in `bin\`.

Why this and not a launcher or `SetDllDirectory`: Windows searches the
executable's own directory first for DLLs, and GStreamer on Windows is
relocatable, computing its plugin and scanner paths from the location of its own
DLL. Mirroring the layout therefore needs no launcher, no environment variables
and no code change. The build runs `openplay.exe --help` and
`gst-inspect-1.0.exe nice` from the staged tree **with a clean `PATH` and no
`GST_*` variables**, and again from a silent install in a temp directory, so a
wrong guess about relocation fails the build instead of a user. The official
MSI merge modules and the system runtime were not used: they install
machine-wide and need the user to have the right version, which is exactly the
setup this installer exists to avoid.

Plugin allowlist: required (build fails without them) `coreelements app
videoconvertscale audioconvert audioresample playback typefindfunctions rtp
rtpmanager webrtc dtls srtp nice opus x264 videoparsersbad udp tcp sctp`
(`sctp` carries the data channels of protocol 3); optional
(warns) `libav d3d11 mediafoundation nvcodec wasapi wasapi2` and a few
helpers. Every DLL is copied rather than a traced subset, so the
installer is large; pruning it is a later step.

### What the installer does

Installs to `C:\Program Files\OpenPlay` (or per user if chosen), adds Start menu
entries for **OpenPlay** and **OpenPlay Receiver**, an uninstaller, an optional
desktop shortcut, and (admin installs, ticked by default) program-based inbound
Windows Firewall rules for the two executables on the **Private** profile only,
removed on uninstall. Receiving needs inbound TCP 7290 and mDNS; without the
rule Windows asks the first time the receiver starts.

### Open points

- **No cast from Windows is on record.** `d3d11screencapturesrc` captures the screen,
  and no test covers it. A Windows PC has shown a cast from Linux once (26 December
  2026).
- **Not on Windows**: Miracast over Wi-Fi Direct, "Sound Only" and "Second Screen".
  "Share sound too" is there and was never run on Windows by a person.
- **The NekoDrop plugin is not in the installer.** `pack-nekodrop-plugin.ps1` packs it,
  see [packaging/windows/README.md](../packaging/windows/README.md).
- **No icon, and a console window for a moment.** There is no `.ico` in `data/`.
  The binaries are console programs, so that `openplay cast` can ask for the code
  in a terminal; started from the Start menu they close their console window as
  they start, so it may be seen briefly.
- **Not signed.** SmartScreen warns on download and run.
- **Licensing of the bundle.** OpenPlay is GPL-3.0-or-later; the bundle adds
  GStreamer (LGPL) and GPL plugins (x264). `THIRD-PARTY.txt` and the GStreamer
  licence texts are included; whether that satisfies the source-offer duty is for
  the owner to confirm.
- **Size and time.** The installer carries the whole GStreamer DLL set.

## Not yet packaged

Homebrew, Winget and AUR. Help is welcome, see [contributing.md](contributing.md).

Whatever the format, a package must pull in the **`nice` GStreamer plugin**
alongside the other plugins, or every OpenPlay cast fails on a machine that
installed only the package. Sound also needs the PulseAudio and Opus elements
(see [install.md](install.md#sound)). `packaging/build-deb.sh` is the reference for what
that set is: it lists the GStreamer plugin packages and the GUI libraries by
hand, because both are dlopen'd and `dpkg-shlibdeps` sees neither, and its
comments record why each entry is there. Keep any new packaging in step with
that list and with [install.md](install.md#prerequisites).
