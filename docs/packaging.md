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
`rtph264pay`, `opusenc` or `pipewiresrc` is missing inside the sandbox. A release
tag also runs it, through `workflow_call` from `release.yml`.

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

## macOS `.dmg` (UNTESTED)

`packaging/build-dmg.sh` builds `OpenPlay.app` and
`dist/OpenPlay-<version>-macos-<arch>.dmg`. `.github/workflows/macos-dmg.yml` runs
it on `macos-15`, by hand or from `release.yml` for a tag, and uploads the `.dmg`
and a log as a workflow artifact. It publishes nothing itself; a tag's release
attaches the `.dmg` (docs/releasing.md).

**Status, plainly:** the workflow has run green on `macos-15`: the Rust build,
the bundling, the ad-hoc signing and a smoke check that `openplay --help` starts
with a scrubbed environment all passed. It is not known to work until a person
has installed the `.dmg` on a clean Mac and seen a cast. The smoke check only
proves that no library still points at `/opt/homebrew` or `/usr/local`; it is
not a cast.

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

Open risks, none of them answered yet:

- `cargo build --release` of `openplay-pipeline`, `-sender`, `-receiver` and
  `-app` on macOS has never run; CI only runs `cargo check` there.
- Screen capture on macOS is untested (CLAUDE.md), and the app needs the Screen
  Recording permission, which macOS asks for on first capture.
- Homebrew paths are per formula: the `nice` plugin comes from the separate
  `libnice-gstreamer` formula, and the script resolves every plugin from the
  keg it lives in.
- Local-network and Bonjour permission prompts are untried.
- Only the runner's architecture (arm64 on `macos-15`) is built.

## Windows installer (UNTESTED)

**Status, plainly:** this installer has never been built, never been run, and
never been installed on a clean Windows 11 machine by a person. It is unsigned.
Nothing here says a cast works on Windows. The card is only done when it
installs on a clean Windows 11 machine and shows a cast.

Files: `packaging/windows/openplay.iss` (Inno Setup script),
`packaging/windows/build-installer.ps1` (stage, compile, smoke test, checksum)
and `.github/workflows/windows-installer.yml` (manual dry run only, publishes
nothing). Run the dry run with:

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
helpers. Whether the official installer ships `gstnice.dll` is checked by the
build, not assumed. Every DLL is copied rather than a traced subset, so the
installer is large; pruning it is a later step.

### What the installer does

Installs to `C:\Program Files\OpenPlay` (or per user if chosen), adds Start menu
entries for **OpenPlay** and **OpenPlay Receiver**, an uninstaller, an optional
desktop shortcut, and (admin installs, ticked by default) program-based inbound
Windows Firewall rules for the two executables on the **Private** profile only,
removed on uninstall. Receiving needs inbound TCP 7290 and mDNS; without the
rule Windows asks the first time the receiver starts.

### Open risks (decided by the first dry runs)

- **Settled: the GStreamer-dependent crates compile on Windows.** The installer
  dry run built them in release mode (#134), and CI's `Windows build and test`
  job builds every crate and runs all the tests. `aws-lc-sys` may want NASM and
  `gstreamer-rs` needs `pkg-config`; this workflow installs both if missing.
- **Screen capture on Windows is untested** (`d3d11screencapturesrc`). The
  installer can succeed and a cast still show nothing.
- **Linux-only parts are absent**: Miracast Wi-Fi Direct, PipeWire capture, and
  computer-sound capture. AirPlay and Miracast are video only anyway.
- **No icon, and a console window for a moment.** There is no `.ico` in `data/`.
  The binaries are console programs, so that `openplay cast` can ask for the code
  in a terminal; started from the Start menu they close their console window as
  they start, so it may be seen briefly.
- **Unsigned.** SmartScreen warns on download and run; see the README.
- **Licensing of the bundle.** OpenPlay is GPL-3.0-or-later; the bundle adds
  GStreamer (LGPL) and GPL plugins (x264). `THIRD-PARTY.txt` and the GStreamer
  licence texts are included; whether that satisfies the source-offer duty is for
  the owner to confirm.
- **Size and time.** The installer carries the whole GStreamer DLL set.

## Not yet packaged

Homebrew, Winget and AUR are listed as areas where help is useful in
[contributing.md](contributing.md). The macOS `.dmg` and the Windows installer above are dry runs that have
been built in CI but not installed on a clean machine or shown a cast, see
[install.md](install.md).

Whatever the format, a package must pull in the **`nice` GStreamer plugin**
alongside the other plugins, or every OpenPlay cast fails on a machine that
installed only the package. Sound also needs the PulseAudio and Opus elements
(see [install.md](install.md#sound)). `packaging/build-deb.sh` is the reference for what
that set is: it lists the GStreamer plugin packages and the GUI libraries by
hand, because both are dlopen'd and `dpkg-shlibdeps` sees neither, and its
comments record why each entry is there. Keep any new packaging in step with
that list and with [install.md](install.md#prerequisites).
