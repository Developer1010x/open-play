#!/bin/bash
# Runs ON THE LINUX LAPTOP, under `flock ~/openplay-emu.lock`:
# the phone build on the emulator shares its screen to the real Rust receiver
# (receiver_probe built with `--features probe`: openplay_receiver's own session
# loop, gate and ability hubs, with a fake input injector, virtual camera and
# desktop in place of the portal, v4l2loopback and D-Bus) on the laptop, reached
# from the emulator at 10.0.2.2. Then, over that share, Notice Sync, touch
# control and Camera Link. The probe presses Allow for the cast and for each
# ability, and the computer's Stop for the camera after 15 s. The code goes to the
# phone through a 0600 file and `input text`; it is never printed.
#   flock ~/openplay-emu.lock bash ~/w-apk-phone-abilities/docs/evidence/android-phone-abilities/emulator-run.sh
set -u
A=~/Android/Sdk/platform-tools/adb
ad() { "$A" -s emulator-5554 "$@" </dev/null; }
W=~/w-apk-phone-abilities
OUT=$W/run-$(date +%H%M%S); mkdir -p "$OUT/rx"; chmod 700 "$OUT" "$OUT/rx"
PORT=7300
PROBE=~/target-apk-phone-abilities/debug/examples/receiver_probe
PKG=org.openplay

ui() {
  ad shell uiautomator dump /sdcard/pa-ui.xml >/dev/null 2>&1
  ad exec-out cat /sdcard/pa-ui.xml > "$OUT/ui.xml" 2>/dev/null
  python3 - "$OUT/ui.xml" <<'PY'
import re, sys, xml.etree.ElementTree as ET
try: root = ET.parse(sys.argv[1]).getroot()
except Exception as e: print("noui|", e); sys.exit()
for n in root.iter("node"):
    t, d, c = n.get("text",""), n.get("content-desc",""), n.get("class","")
    m = re.match(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", n.get("bounds",""))
    if (t or d) and m:
        x1,y1,x2,y2 = map(int, m.groups())
        print(f"{t}|{d}|{c.split('.')[-1]}|{(x1+x2)//2}|{(y1+y2)//2}|{n.get('enabled','')}|{n.get('checked','')}")
PY
}
clear_anr() {
  local i; for i in 1 2 3; do
    local w; w=$(ui | grep -E "^Wait\|" | head -1)
    [ -n "$w" ] || return 0
    ad shell input tap "$(echo "$w" | cut -d'|' -f4)" "$(echo "$w" | cut -d'|' -f5)"; echo "ANR_WAIT"; sleep 3
  done
}
find_el() { ui | grep -iE "^($1)\||^[^|]*\|($1)\|" | head -1; }
tap() {
  local line="" try
  for try in 1 2 3 4 5 6; do
    clear_anr
    line=$(find_el "$1")
    [ -n "$line" ] && break
    sleep 3
  done
  [ -n "$line" ] || { echo "TAP_MISS $1"; return 1; }
  ad shell input tap "$(echo "$line" | cut -d'|' -f4)" "$(echo "$line" | cut -d'|' -f5)"; echo "TAP $(echo "$line" | cut -d'|' -f1-3)"
}
shot() { ad exec-out screencap -p > "$OUT/$1.png"; echo "SHOT $1"; }
status() { echo "UI[$1]: $(ui | grep -vE '^\|' | cut -d'|' -f1,6,7 | tr '\n' ';' | cut -c1-600)"; }

pkill -f examples/receiver_probe 2>/dev/null
XDG_DATA_HOME="$OUT/rx/data" XDG_CONFIG_HOME="$OUT/rx/config" RUST_LOG=info GST_DEBUG=1 \
  "$PROBE" --port $PORT --seconds 400 --code-file "$OUT/rx/code" \
  --allow-abilities input,camera,notices --stop-ability camera --stop-after 15 \
  --expect-keys 35,23 --notice-markers PLAINNOTE,PUBVER,PRIVTEXT,SECRETTEXT \
  --camera-out "$OUT/rx/camera.h264" > "$OUT/probe.log" 2>&1 &
PROBE_PID=$!
for i in $(seq 1 20); do grep -q '^LISTENING' "$OUT/probe.log" && break; sleep 1; done

ad uninstall $PKG >/dev/null 2>&1; ad uninstall $PKG.board >/dev/null 2>&1
ad install -r -t $W/phone.apk | tail -1
ad shell pm grant $PKG android.permission.POST_NOTIFICATIONS
# Notification access (the system setting) and one app on the allow list: this app's test notifications.
ad shell cmd notification allow_listener $PKG/org.openplay.app.notices.NoticeListenerService
ad logcat -c
ad shell input keyevent KEYCODE_WAKEUP; ad shell wm dismiss-keyguard
ad shell am start -n $PKG/org.openplay.app.share.ShareActivity --es address "10.0.2.2:$PORT" | tail -1
sleep 3
ad shell am broadcast -a org.openplay.debug.NOTICES_ALLOW --es app $PKG -n $PKG/org.openplay.app.notices.NoticeDebugReceiver | tail -1
tap "Share to this address"; sleep 3
if ui | grep -qiE "single app|one app"; then
  tap "A single app|Share one app|One app" && sleep 2 && tap "Entire screen|Share entire screen|Whole screen" && sleep 2
fi
tap "Share screen|Start now|Start|Next"; sleep 2
for i in $(seq 1 60); do [ -s "$OUT/rx/code" ] && break; sleep 1; done
if [ -s "$OUT/rx/code" ]; then
  sleep 1; tap "6-digit code"; ad shell input text "$(cat "$OUT/rx/code")"; ad shell input keyevent KEYCODE_ENTER; echo "CODE_TYPED"; rm -f "$OUT/rx/code"
else echo "NO_CODE"; fi
for i in $(seq 1 30); do find_el "Control the computer" | grep -q . && break; sleep 2; done
status sharing; shot 1-share-page

echo "=== Notice Sync"
tap "Send notifications to the computer"; sleep 5
status notices; shot 2-notices-on
ad shell am broadcast -a org.openplay.debug.NOTICES_POST_TEST -n $PKG/org.openplay.app.notices.NoticeDebugReceiver | tail -1
sleep 5
ad shell am broadcast -a org.openplay.debug.NOTICES_CANCEL_TEST -n $PKG/org.openplay.app.notices.NoticeDebugReceiver | tail -1
sleep 4
tap "Send notifications to the computer"; sleep 3
status notices-off

echo "=== Touch control"
tap "Control the computer"; sleep 2
tap "Ask to control"; sleep 6
status control; shot 3-control-on
PAD=$(find_el "Touchpad"); PX=$(echo "$PAD" | cut -d'|' -f4); PY=$(echo "$PAD" | cut -d'|' -f5)
ad shell input swipe $((PX-200)) $PY $((PX+200)) $PY 600; sleep 1   # move right
ad shell input tap $PX $PY; sleep 1                                  # click
tap "Type here to type on the computer"; sleep 1
ad shell input text hi; sleep 2
ad shell input keyevent KEYCODE_BACK; sleep 1                        # hide the keyboard
ad shell input keyevent KEYCODE_BACK; sleep 3                        # leave the page: control stops
status after-control

echo "=== Camera Link"
tap "Use as webcam"; sleep 2
tap "Start"; sleep 3
tap "While using the app|Only this time|Allow"; sleep 6
shot 4-webcam-on; status webcam
sleep 15
status webcam-after-computer-stop; shot 5-webcam-stopped-by-computer
ad shell input keyevent KEYCODE_BACK; sleep 2

tap "Stop sharing"; sleep 4
status ended
sleep 2
kill $PROBE_PID 2>/dev/null; wait $PROBE_PID 2>/dev/null
ad logcat -d -s OpenPlayShare:I OpenPlayNotices:I > "$OUT/phone-logcat.txt"
ad logcat -d | grep -E "AndroidRuntime|FATAL" | tail -40 > "$OUT/errors-logcat.txt"
ad uninstall $PKG >/dev/null 2>&1
if [ -s "$OUT/rx/camera.h264" ]; then
  gst-discoverer-1.0 "$OUT/rx/camera.h264" > "$OUT/camera-discoverer.txt" 2>&1
  gst-launch-1.0 -q filesrc location="$OUT/rx/camera.h264" ! h264parse ! avdec_h264 ! videoconvert ! pngenc snapshot=true ! filesink location="$OUT/camera-first-frame.png" > /dev/null 2>&1
  gst-launch-1.0 filesrc location="$OUT/rx/camera.h264" ! h264parse ! avdec_h264 ! fakesink sync=false 2>&1 | tail -2 > "$OUT/camera-decode.txt"
fi
echo "--- probe"; grep -E "^[A-Z_]+( |$)" "$OUT/probe.log" | grep -vE "^MEDIA" | tail -60
echo "--- errors"; cat "$OUT/errors-logcat.txt" | head -20
echo "OUT=$OUT"
