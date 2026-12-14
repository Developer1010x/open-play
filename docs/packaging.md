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

**It does not build.** The manifest says so itself, at length, in the comment
above its `sources:` list — read that before spending time on it. In short: the
build commands run `cargo --offline`, flatpak-builder gives the build no
network, and nothing in the manifest supplies the crate sources offline, so the
first dependency fetch fails, and in a clean sandbox that is every dependency.
Fixing it means either generating `cargo-sources.json` with
`flatpak-cargo-generator.py` from flatpak-builder-tools and regenerating it
whenever `Cargo.lock` changes, or committing a `cargo vendor` tree with the
matching source replacement. Both are decisions rather than edits, which is why
neither has been guessed at.

So this is the command that *would* build it, not a command that works today:

```bash
flatpak-builder --user --install --force-clean build flatpak/org.openplay.OpenPlay.yml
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

The `Build Release` job uploads `openplay-sender` and `openplay-receiver` as a
GitHub Actions artifact named `openplay-binaries`. These are unsigned Linux
build outputs for convenience, not a release channel.

## macOS `.dmg` (UNTESTED)

`packaging/build-dmg.sh` builds `OpenPlay.app` and
`dist/OpenPlay-<version>-macos-<arch>.dmg`. `.github/workflows/macos-dmg.yml` runs
it on `macos-15`, by hand only (`workflow_dispatch`), and uploads the `.dmg` and
a log as a workflow artifact. It publishes nothing and `release.yml` does not
build it.

**Nothing here has been run.** It was written on Linux with no Mac. It is not
known to work until (1) that workflow has run green and (2) a person has
installed the `.dmg` on a clean Mac and seen a cast. The script's own smoke
check only proves that no library still points at `/opt/homebrew` or
`/usr/local` and that `openplay --help` starts; it is not a cast.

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
- Plugin file names (`libgst<name>.dylib`) and the Homebrew paths are assumed
  from the formulae, not observed; the first run may fail on one of them.
- Local-network and Bonjour permission prompts are untried.
- Only the runner's architecture (arm64 on `macos-15`) is built.

## Not yet packaged

Homebrew, Winget and AUR are listed as areas where help is useful in
[contributing.md](contributing.md). Windows packaging is premature while
capture is untested — see [install.md](install.md).

Whatever the format, a package must pull in the **`nice` GStreamer plugin**
alongside the other plugins, or every OpenPlay cast fails on a machine that
installed only the package. Sound also needs the PulseAudio and Opus elements
(see [install.md](install.md#sound)). `packaging/build-deb.sh` is the reference for what
that set is: it lists the GStreamer plugin packages and the GUI libraries by
hand, because both are dlopen'd and `dpkg-shlibdeps` sees neither, and its
comments record why each entry is there. Keep any new packaging in step with
that list and with [install.md](install.md#prerequisites).
