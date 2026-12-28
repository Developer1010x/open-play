#!/usr/bin/env bash
#
# Build OpenPlay.app (GStreamer bundled inside) and an unsigned .dmg from an
# already-compiled release tree. macOS only.
#
# UNTESTED: this was written on Linux, with no Mac, hdiutil, codesign or
# install_name_tool to run it against. Its first run on a macOS runner
# (.github/workflows/macos-dmg.yml) is the first test, and a person installing
# the result on a clean Mac is the second. See docs/packaging.md.
#
# Approach (and why): the Homebrew GStreamer that CI already installs is copied
# into the bundle, and every dylib is found by walking `otool -L` recursively
# and rewritten to @rpath with install_name_tool. Chosen over the official
# GStreamer .pkg because a runner can `brew install` unattended, and over
# dylibbundler because dylibbundler follows linked libraries only, while
# GStreamer plugins are dlopen'd: they must be copied by name and walked by
# hand anyway, so one small loop does both. A launcher points the plugin,
# scanner and GIO-module paths at the bundle. Nothing is Developer-ID signed;
# Apple Silicon kills a Mach-O whose signature install_name_tool invalidated,
# so every file gets an *ad-hoc* signature at the end.
#
# Usage: packaging/build-dmg.sh [output-dir]
#
# Expects `cargo build --locked --release` to have run first, and
# `brew install gstreamer libnice glib-networking opus x264 srtp librsvg` (the workflow does this).

set -euo pipefail

if [ "$(uname -s)" != "Darwin" ]; then
  echo "error: build-dmg.sh builds a macOS app and only runs on macOS (this is $(uname -s))" >&2
  exit 1
fi
for tool in otool install_name_tool codesign hdiutil brew file; do
  command -v "$tool" >/dev/null || { echo "error: '$tool' not found" >&2; exit 1; }
done

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out_dir="${1:-$repo_root/dist}"
mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd)"
cd "$repo_root"

# Same single source of truth as build-deb.sh.
version="$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -1)"
if [ -z "$version" ]; then
  echo "error: could not read version from [workspace.package] in Cargo.toml" >&2
  exit 1
fi
arch="$(uname -m)"
dmg="$out_dir/OpenPlay-${version}-macos-${arch}.dmg"

for bin in openplay openplay-sender openplay-receiver; do
  if [ ! -x "target/release/$bin" ]; then
    echo "error: target/release/$bin is missing; run 'cargo build --locked --release' first" >&2
    exit 1
  fi
done

prefix="$(brew --prefix)"

# Homebrew only links some of a formula's files into the global prefix: libexec
# is never linked, and a formula's plugins may or may not be. So every lookup
# below searches each formula's own keg AND the global prefix, and when nothing
# is found it prints what brew and find know before failing.
formulas="gstreamer libnice libnice-gstreamer glib-networking opus x264 srtp libusrsctp"
keg_dirs=""
for fm in $formulas; do
  kp="$(brew --prefix "$fm" 2>/dev/null || true)"
  echo "brew --prefix $fm = ${kp:-<not installed>}"
  if [ -n "$kp" ] && [ -d "$kp" ]; then keg_dirs="$keg_dirs $kp"; fi
done

diagnose() {  # pattern
  echo "---- diagnostics for '$1' ----" >&2
  for d in "$prefix" $keg_dirs; do
    find -L "$d" -maxdepth 6 -name "$1" 2>/dev/null | head -20 >&2 || true
  done
  echo "---- plugin dirs ----" >&2
  for d in "$prefix/lib/gstreamer-1.0" $(for k in $keg_dirs; do echo "$k/lib/gstreamer-1.0"; done); do
    echo "$d:" >&2
    ls "$d" 2>&1 | head -80 >&2 || true
  done
  echo "---- brew list gstreamer (libexec) ----" >&2
  brew list gstreamer 2>&1 | grep -E 'libexec|libgst(nice|webrtc|x264|applemedia)' | head -20 >&2 || true
}

# find_file <path or glob relative to a prefix>: echoes the first hit.
find_file() {
  local rel="$1" d f
  for d in $keg_dirs "$prefix"; do
    for f in "$d"/$rel; do
      if [ -e "$f" ]; then echo "$f"; return 0; fi
    done
  done
  return 1
}

scanner_src="$(find_file 'libexec/gstreamer-1.0/gst-plugin-scanner' || true)"
if [ -z "$scanner_src" ]; then
  echo "error: gst-plugin-scanner not found" >&2
  diagnose 'gst-plugin-scanner'
  exit 1
fi
echo "gst-plugin-scanner: $scanner_src"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/OpenPlay.app"
C="$app/Contents"
FW="$C/Frameworks"
PLUG="$C/Resources/gstreamer-1.0"
mkdir -p "$C/MacOS/bin" "$FW" "$PLUG" "$C/Resources/libexec" "$C/Resources/gio/modules"

# -- Plugins -----------------------------------------------------------------
# Required: the build fails if one is missing, because the app would look fine
# and fail at cast time. `nice` above all: without it webrtcbin builds and then
# refuses every pad request (CLAUDE.md). Names are the plugin file names
# (libgst<name>.dylib), which are not always the element names.
required_plugins="nice webrtc opus x264 applemedia videoconvertscale audioconvert audioresample playback app rtp rtpmanager dtls srtp sctp tcp udp autodetect osxaudio coreelements videoparsersbad videorate videotestsrc audiotestsrc volume typefindfunctions opusparse"
# Optional: software H.264 decode fallback.
optional_plugins="libav"

# Plugins come from the gstreamer keg first (Homebrew 1.28 ships every gst-*
# plugin, including nice and webrtc, in that one formula; libnice only provides
# the library), then the global prefix, then any keg as a last resort. A
# dangling symlink counts as "present" here on purpose, so that the failure is a
# loud cp error with `ls -l` above it rather than a misleading "not found".
plugin_dirs=""
# libnice-gstreamer is its own formula: the gstreamer keg's libgstnice.dylib is
# a symlink into its libexec, and dangles when it is not installed.
nice_kp="$(brew --prefix libnice-gstreamer 2>/dev/null || true)"
if [ -n "$nice_kp" ] && [ -d "$nice_kp/libexec/gstreamer-1.0" ]; then
  echo "libnice-gstreamer libexec:"
  ls -l "$nice_kp/libexec/gstreamer-1.0" || true
fi
for d in "$(brew --prefix gstreamer)/lib/gstreamer-1.0" "$nice_kp/libexec/gstreamer-1.0" "$nice_kp/lib/gstreamer-1.0" "$prefix/lib/gstreamer-1.0" $(for k in $keg_dirs; do echo "$k/lib/gstreamer-1.0"; done); do
  if [ -d "$d" ]; then plugin_dirs="$plugin_dirs $d"; fi
done
echo "plugin dirs searched:$plugin_dirs"

missing_list=""
for p in $required_plugins $optional_plugins; do
  found=""
  dangling=""
  for d in $plugin_dirs; do
    f="$d/libgst$p.dylib"
    if [ -f "$f" ]; then found="$f"; break; fi
    if [ -L "$f" ] && [ -z "$dangling" ]; then dangling="$f"; fi
  done
  if [ -z "$found" ] && [ -n "$dangling" ]; then
    echo "plugin $p: only a dangling symlink found: $dangling -> $(readlink "$dangling")" >&2
  fi
  if [ -n "$found" ]; then
    echo "plugin $p -> $found"
    ls -l "$found" || true
    cp -L "$found" "$PLUG/" || { echo "error: could not copy $found (dangling link?)" >&2; missing_list="$missing_list $p"; }
  else
    case " $required_plugins " in
      *" $p "*) echo "plugin $p -> MISSING (required)" >&2; missing_list="$missing_list $p" ;;
      *) echo "plugin $p -> missing (optional, skipped)" >&2 ;;
    esac
  fi
done
if [ -n "$missing_list" ]; then
  echo "error: required GStreamer plugins not found or not copyable:$missing_list" >&2
  for p in $missing_list; do diagnose "libgst$p.dylib"; done
  exit 1
fi

cp -L "$scanner_src" "$C/Resources/libexec/gst-plugin-scanner"

# GIO TLS backend: wss:// signaling needs glib-networking's module.
gio_first="$(find_file 'lib/gio/modules/libgio*.so' || true)"
if [ -n "$gio_first" ]; then
  cp -L "$(dirname "$gio_first")"/libgio*.so "$C/Resources/gio/modules/"
else
  echo "error: glib-networking GIO modules not found" >&2
  diagnose 'libgiognutls.so'
  exit 1
fi

# Real executables live in MacOS/bin. MacOS/openplay, openplay-sender and
# openplay-receiver are compiled launcher stubs (below).
for bin in openplay openplay-sender openplay-receiver; do
  cp "target/release/$bin" "$C/MacOS/bin/$bin"
done

# -- Recursive dylib bundling --------------------------------------------------
# Where a dependency given as @rpath/<name> may live on the build machine.
find_rpath_dep() {
  local name="$1" d
  for d in "$prefix/lib" "$prefix"/opt/*/lib $(for k in $keg_dirs; do echo "$k/lib"; done); do
    if [ -f "$d/$name" ]; then echo "$d/$name"; return 0; fi
  done
  return 1
}

# The @loader_path-relative route from a file up to Contents/Frameworks.
rpath_for() {
  local rel="${1#"$C"/}" up="" dir
  dir="$(dirname "$rel")"
  while [ "$dir" != "." ]; do up="../$up"; dir="$(dirname "$dir")"; done
  echo "@loader_path/${up}Frameworks"
}

is_macho() { file -b "$1" | grep -q 'Mach-O'; }

bundle_deps() {
  local target="$1" dep base src
  chmod u+w "$target"
  install_name_tool -add_rpath "$(rpath_for "$target")" "$target" 2>/dev/null || true
  # tail skips line 1, the file's own name. Libraries the OS ships stay as they are.
  for dep in $(otool -L "$target" | tail -n +2 | awk '{print $1}'); do
    case "$dep" in
      /usr/lib/*|/System/*|@loader_path/*|@executable_path/*) continue ;;
    esac
    base="$(basename "$dep")"
    # A library's own install name is listed by otool -L too; it is not a
    # dependency (and for a plugin it would be searched for in Frameworks).
    if [ "$dep" = "@rpath/$(basename "$target")" ]; then continue; fi
    if [ ! -f "$FW/$base" ]; then
      case "$dep" in
        @rpath/*) src="$(find_rpath_dep "$base" || true)" ;;
        *) src="$dep" ;;
      esac
      if [ -z "$src" ] || [ ! -f "$src" ]; then
        echo "error: cannot find $dep (needed by $target)" >&2
        exit 1
      fi
      cp -L "$src" "$FW/$base"
      chmod u+w "$FW/$base"
      install_name_tool -id "@rpath/$base" "$FW/$base"
      bundle_deps "$FW/$base"
    fi
    install_name_tool -change "$dep" "@rpath/$base" "$target"
  done
}

# Plugins and GIO modules are libraries too: their own install name (LC_ID_DYLIB)
# still names the build machine until it is reset here, before signing.
for f in "$PLUG"/*.dylib "$C"/Resources/gio/modules/*.so; do
  if is_macho "$f"; then
    chmod u+w "$f"
    install_name_tool -id "@rpath/$(basename "$f")" "$f"
  fi
done
for f in "$C"/MacOS/bin/* "$PLUG"/*.dylib "$C/Resources/libexec/gst-plugin-scanner" "$C"/Resources/gio/modules/*.so; do
  if is_macho "$f"; then bundle_deps "$f"; fi
done

# -- Launchers and environment -------------------------------------------------
# The launchers are a tiny compiled stub, not shell scripts. codesign treats
# every file in Contents/MacOS as nested code; a script there is not signed by
# the Mach-O pass below, and the final bundle signature failed with "code object
# is not signed at all" on MacOS/openplay-receiver (dry run 4).
# The bundle is the ONLY place GStreamer is read from, so a Homebrew install on
# the same Mac cannot mix versions in.
command -v cc >/dev/null || { echo "error: no C compiler (xcode-select --install)" >&2; exit 1; }
cat > "$work/launcher.c" <<'CEOF'
#include <mach-o/dyld.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

/* Runs Contents/MacOS/bin/<own name> with GStreamer pointed at the bundle. */
int main(int argc, char **argv) {
  char raw[PATH_MAX], exe[PATH_MAX], path[PATH_MAX * 2];
  uint32_t n = sizeof raw;
  if (_NSGetExecutablePath(raw, &n) != 0 || !realpath(raw, exe)) {
    fprintf(stderr, "openplay: cannot locate itself\n");
    return 127;
  }
  char *slash = strrchr(exe, '/');
  if (!slash) return 127;
  *slash = 0;                         /* exe = .../Contents/MacOS */
  const char *name = slash + 1;
  char up[PATH_MAX * 2], contents[PATH_MAX];
  snprintf(up, sizeof up, "%s/..", exe);
  if (!realpath(up, contents)) return 127;

  const char *home = getenv("HOME");
  char cache[PATH_MAX], reg[PATH_MAX * 2];
  snprintf(cache, sizeof cache, "%s/Library/Caches/OpenPlay", home ? home : "/tmp");
  mkdir(cache, 0755);
  snprintf(reg, sizeof reg, "%s/gst-registry.bin", cache);

  char plug[PATH_MAX * 2], scan[PATH_MAX * 2], gio[PATH_MAX * 2], fw[PATH_MAX * 2];
  snprintf(plug, sizeof plug, "%s/Resources/gstreamer-1.0", contents);
  snprintf(scan, sizeof scan, "%s/Resources/libexec/gst-plugin-scanner", contents);
  snprintf(gio, sizeof gio, "%s/Resources/gio/modules", contents);
  snprintf(fw, sizeof fw, "%s/Frameworks", contents);
  setenv("GST_PLUGIN_SYSTEM_PATH_1_0", plug, 1);
  setenv("GST_PLUGIN_PATH_1_0", plug, 1);
  setenv("GST_PLUGIN_SCANNER_1_0", scan, 1);
  setenv("GST_REGISTRY_1_0", reg, 1);
  setenv("GIO_MODULE_DIR", gio, 1);
  setenv("GIO_EXTRA_MODULES", gio, 1);
  setenv("DYLD_FALLBACK_LIBRARY_PATH", fw, 1);

  snprintf(path, sizeof path, "%s/bin/%s", exe, name);
  argv[0] = path;
  execv(path, argv);
  perror(path);
  return 127;
}
CEOF
cc -O2 -o "$C/MacOS/openplay" "$work/launcher.c"
cp "$C/MacOS/openplay" "$C/MacOS/openplay-sender"
cp "$C/MacOS/openplay" "$C/MacOS/openplay-receiver"

cat > "$C/Info.plist" <<PEOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>OpenPlay</string>
  <key>CFBundleDisplayName</key><string>OpenPlay</string>
  <key>CFBundleIdentifier</key><string>org.openplay.OpenPlay</string>
  <key>CFBundleExecutable</key><string>openplay</string>
  <key>CFBundleIconFile</key><string>OpenPlay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version%%-*}</string>
  <key>CFBundleVersion</key><string>${version%%-*}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>OpenPlay finds screens on your network and sends them your picture.</string>
  <key>NSBonjourServices</key><array><string>_openplay._tcp</string><string>_airplay._tcp</string></array>
</dict>
</plist>
PEOF

# -- Icon (optional) -------------------------------------------------------------
svg="data/icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg"
if command -v rsvg-convert >/dev/null && command -v iconutil >/dev/null; then
  mkdir -p "$work/OpenPlay.iconset"
  for s in 16 32 128 256 512; do
    rsvg-convert -w "$s" -h "$s" "$svg" -o "$work/OpenPlay.iconset/icon_${s}x${s}.png"
    rsvg-convert -w "$((s * 2))" -h "$((s * 2))" "$svg" -o "$work/OpenPlay.iconset/icon_${s}x${s}@2x.png"
  done
  iconutil -c icns "$work/OpenPlay.iconset" -o "$C/Resources/OpenPlay.icns"
else
  echo "warning: rsvg-convert or iconutil missing; building WITHOUT an icon (brew install librsvg)" >&2
  /usr/libexec/PlistBuddy -c "Delete :CFBundleIconFile" "$C/Info.plist"
fi

# -- Ad-hoc sign (not Developer ID; see header) ----------------------------------
while IFS= read -r f; do
  if is_macho "$f"; then codesign --force --sign - "$f"; fi
done < <(find "$C" -type f)
codesign --force --sign - "$app"
# Loud on purpose: a bundle that fails this is killed or refused on a Mac.
codesign --verify --deep --strict --verbose=2 "$app"

# -- Smoke checks ----------------------------------------------------------------
fail=0
while IFS= read -r f; do
  is_macho "$f" || continue
  # `otool -L` prints the file name, then (for a library) its own install name as
  # the first entry. That entry is not a dependency, so drop it when `otool -D`
  # says there is one.
  skip=2
  if [ -n "$(otool -D "$f" | tail -n +2)" ]; then skip=3; fi
  deps="$(otool -L "$f" | tail -n +"$skip" | awk '{print $1}')"
  if printf '%s\n' "$deps" | grep -E '^(/opt/homebrew|/usr/local)' >&2; then
    echo "error: $f still links to the build machine (above)" >&2
    fail=1
  fi
  for dep in $(printf '%s\n' "$deps" | grep '^@rpath/' || true); do
    if [ ! -f "$FW/${dep#@rpath/}" ]; then
      echo "error: $f needs $dep, which is not in Frameworks" >&2
      fail=1
    fi
  done
done < <(find "$C" -type f)
[ "$fail" = 0 ] || exit 1
echo "otool check passed"

echo "otool -L openplay:"
otool -L "$C/MacOS/bin/openplay"
# Scrubbed environment so a Homebrew GStreamer on this machine cannot satisfy it.
env -i HOME="$HOME" PATH=/usr/bin:/bin "$C/MacOS/openplay" --help
echo "smoke checks passed (this is NOT a cast; see docs/packaging.md)"

# -- DMG ---------------------------------------------------------------------------
stage="$work/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$dmg"
hdiutil create -volname "OpenPlay $version" -srcfolder "$stage" -ov -format UDZO "$dmg"
echo "built $dmg"
