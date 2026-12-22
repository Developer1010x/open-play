#!/bin/bash
# Runs ON THE LINUX LAPTOP, under `flock ~/openplay-emu.lock`:
# the phone build on the emulator shares its screen to the real Rust receiver
# (receiver_probe = openplay_receiver::start, the probe pressing Allow) on the
# laptop, reached from the emulator at 10.0.2.2. The code goes from the probe to
# the emulator's code field through a 0600 file and `input text`; it is never
# printed. Copy with scp, then:
#   flock ~/openplay-emu.lock bash ~/w-apk-share/share-emu.sh <seconds> [sound|optout|explore] [stop-after-min]
set -u
SECS=${1:-60}; MODE=${2:-video}; STOPMIN=${3:-}
A=~/Android/Sdk/platform-tools/adb
ad() { "$A" -s emulator-5554 "$@" </dev/null; }
OUT=~/w-apk-share/run-$MODE-$(date +%H%M%S); mkdir -p "$OUT/rx"; chmod 700 "$OUT" "$OUT/rx"
PORT=7300
PROBE=~/target-apk-share/debug/examples/receiver_probe

# Visible UI as "text|desc|class|x|y" lines.
ui() {
  ad shell uiautomator dump /sdcard/share-ui.xml >/dev/null 2>&1
  ad exec-out cat /sdcard/share-ui.xml > "$OUT/ui.xml" 2>/dev/null
  python3 - "$OUT/ui.xml" <<'PY'
import re, sys, xml.etree.ElementTree as ET
try: root = ET.parse(sys.argv[1]).getroot()
except Exception as e: print("noui|", e); sys.exit()
for n in root.iter("node"):
    t, d, c = n.get("text",""), n.get("content-desc",""), n.get("class","")
    m = re.match(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", n.get("bounds",""))
    if (t or d) and m:
        x1,y1,x2,y2 = map(int, m.groups())
        print(f"{t}|{d}|{c.split('.')[-1]}|{(x1+x2)//2}|{(y1+y2)//2}")
PY
}
# A loaded emulator shows "isn't responding" dialogs: answer Wait.
clear_anr() {
  local i; for i in 1 2 3; do
    local w; w=$(ui | grep -E "^Wait\|" | head -1)
    [ -n "$w" ] || return 0
    ad shell input tap "$(echo "$w" | cut -d'|' -f4)" "$(echo "$w" | cut -d'|' -f5)"; echo "ANR_WAIT"; sleep 3
  done
}
# Tap the first visible element whose text or description matches the regex.
tap() {
  local line="" try
  for try in 1 2 3 4 5 6; do
    clear_anr
    line=$(ui | grep -iE "^($1)\||^[^|]*\|($1)\|" | head -1)
    [ -n "$line" ] && break
    sleep 3
  done
  [ -n "$line" ] || { echo "TAP_MISS $1"; return 1; }
  local x y; x=$(echo "$line" | cut -d'|' -f4); y=$(echo "$line" | cut -d'|' -f5)
  ad shell input tap "$x" "$y"; echo "TAP $(echo "$line" | cut -d'|' -f1-3)"
}

pkill -f examples/receiver_probe 2>/dev/null
XDG_DATA_HOME="$OUT/rx/data" XDG_CONFIG_HOME="$OUT/rx/config" RUST_LOG=info GST_DEBUG=1 \
  "$PROBE" --port $PORT --seconds $((SECS + 200)) --code-file "$OUT/rx/code" --min-frames 30 --snapshot "$OUT/frame.ppm" \
  > "$OUT/probe.log" 2>&1 &
PROBE_PID=$!
for i in $(seq 1 20); do grep -q '^LISTENING' "$OUT/probe.log" && break; sleep 1; done
ss -ltn "sport = :$PORT" | tail -n +2 | sed 's/^/SOCKET /'

ad uninstall org.openplay >/dev/null 2>&1; ad uninstall org.openplay.board >/dev/null 2>&1
ad install -r -t ~/w-apk-share/share.apk | tail -1
ad shell pm grant org.openplay android.permission.POST_NOTIFICATIONS
EXTRA=()
if [ "$MODE" = sound ] || [ "$MODE" = optout ]; then
  ad shell pm grant org.openplay android.permission.RECORD_AUDIO
  EXTRA=(--ez sound true --ez test_tone true)
  [ "$MODE" = optout ] && EXTRA+=(--es test_tone_policy none)
fi
ad logcat -c
ad shell input keyevent KEYCODE_WAKEUP; ad shell wm dismiss-keyguard
ad shell am start -n org.openplay/org.openplay.app.share.ShareActivity --es address "10.0.2.2:$PORT" "${EXTRA[@]}" | tail -1
sleep 4
[ -n "$STOPMIN" ] && { tap "Stop after.*"; ad shell input text "$STOPMIN"; }
tap "Share to this address"
sleep 3
ui > "$OUT/dialog.txt"; cat "$OUT/dialog.txt"
[ "$MODE" = explore ] && { kill $PROBE_PID; exit 0; }
# Android 14+: choose the whole screen, then start.
if grep -qiE "single app|one app" "$OUT/dialog.txt"; then
  tap "A single app|Share one app|One app" && sleep 2 && tap "Entire screen|Share entire screen|Whole screen" && sleep 2
fi
tap "Share screen|Start now|Start|Next" ; sleep 2
ui | grep -iE "share|start" | head -5

# Wait for the receiver's code, then type it into the share page.
for i in $(seq 1 60); do [ -s "$OUT/rx/code" ] && break; sleep 1; done
if [ -s "$OUT/rx/code" ]; then
  sleep 1; tap "6-digit code"; ad shell input text "$(cat "$OUT/rx/code")"; ad shell input keyevent KEYCODE_ENTER; echo "CODE_TYPED"
  rm -f "$OUT/rx/code"
else
  echo "NO_CODE"
fi
sleep 8
ad shell input keyevent KEYCODE_HOME   # show the home screen while sharing
sleep 2
ad exec-out screencap -p > "$OUT/phone-sharing.png"
# Something that moves, so the screen sends frames (a still screen sends few):
# Settings, scrolled up and down, then back to the home screen.
ad shell am start -a android.settings.SETTINGS >/dev/null; sleep 3
T0=$(date +%s)
while [ $(( $(date +%s) - T0 )) -lt $((SECS - 20)) ]; do
  ad shell input swipe 540 1800 540 600 400; ad shell input swipe 540 600 540 1800 400
done
ad shell input keyevent KEYCODE_HOME; sleep 4
ad exec-out screencap -p > "$OUT/phone-home.png"
ad shell am start -n org.openplay/org.openplay.app.share.ShareActivity >/dev/null
sleep 2
ad exec-out screencap -p > "$OUT/phone-share-page.png"
tap "Stop sharing"; sleep 4
ui | head -4
kill $PROBE_PID 2>/dev/null; wait $PROBE_PID 2>/dev/null
ad logcat -d -s OpenPlayShare:I > "$OUT/share-logcat.txt"
ad logcat -d | grep -E "AndroidRuntime|FATAL|org\.openplay|OpenPlayShare|MediaProjection|ForegroundService" | grep -vE "^\s*$" | tail -80 > "$OUT/errors-logcat.txt"
ad uninstall org.openplay >/dev/null 2>&1
[ -f "$OUT/frame.ppm" ] && python3 -c "from PIL import Image; Image.open('$OUT/frame.ppm').save('$OUT/receiver-frame.png')" && rm "$OUT/frame.ppm"
echo "--- probe"; grep -vE "^\s*$" "$OUT/probe.log" | grep -E "^[A-Z_]+( |$)" | awk '!/^MEDIA/ || NR%5==0' | tail -40
echo "--- logcat"; tail -40 "$OUT/share-logcat.txt"
echo "--- errors"; grep -E "FATAL|Exception|at org\.openplay|Caused by" "$OUT/errors-logcat.txt" | head -30
echo "OUT=$OUT"
