#!/bin/bash
# #195-#197 emulator test, run from the Mac: on the Linux laptop, under the shared
# emulator lock, installs the phone debug APK from ~/w-apklinks, forwards the
# signaling port, and casts with cast_to_android plus abilities: Allow and the code,
# then the files prompt (Allow), the offer (Accept), the clipboard prompt (Allow),
# the link prompt (Allow) and the link itself (Open). Checks the file's SHA-256 in
# Downloads/OpenPlay, pastes the clipboard into Settings search to read it back,
# and copies new text there for "Send clipboard" (phone to computer).
# Evidence to ~/w-apklinks/docs/evidence/android-links/ on the laptop.
# Usage: openplay-links-emu.sh [seconds of media, default 20]
set -euo pipefail
SECS=${1:-20}
~/scripts/openplay-linux.sh "$SECS" <<'EOF'
set -uo pipefail
SECS=$1
exec 9>~/openplay-emu.lock; flock 9
PKG=org.openplay
adb_() { "$HOME/Android/Sdk/platform-tools/adb" -s emulator-5554 "$@" < /dev/null; }
ADB=adb_
W=~/w-apklinks; EV=$W/docs/evidence/android-links; RUN=$W/run
CAST=~/target-w-apklinks/debug/examples/cast_to_android
mkdir -p "$EV" "$RUN"; rm -f "$RUN"/*.fifo "$RUN"/codes.txt "$RUN"/*.out
$ADB wait-for-device
until [ "$($ADB shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 3; done
$ADB shell input keyevent KEYCODE_WAKEUP; $ADB shell wm dismiss-keyguard || true
$ADB shell settings put system accelerometer_rotation 0; $ADB shell settings put system user_rotation 0
$ADB shell wm size reset; $ADB shell wm density reset
$ADB shell settings put global hide_error_dialogs 1
$ADB uninstall org.openplay >/dev/null 2>&1 || true
$ADB uninstall org.openplay.board >/dev/null 2>&1 || true
$ADB install -r -g $W/app-phone-debug.apk | tail -1
$ADB shell settings put secure immersive_mode_confirmations confirmed
# Earlier test files in Downloads/OpenPlay would only get " (1)" names; start clean.
$ADB shell rm -rf /sdcard/Download/OpenPlay || true
$ADB logcat -c
$ADB shell am start -n $PKG/org.openplay.app.MainActivity >/dev/null

dump() { $ADB exec-out uiautomator dump /dev/tty 2>/dev/null | sed 's/UI hierchary dumped to.*//'; }
center() { python3 -c '
import re,sys
x=sys.stdin.read(); t=sys.argv[1]
for m in re.finditer(r"<node [^>]*>", x):
    n=m.group(0)
    if re.search(r" text=\"%s\"" % re.escape(t), n):
        a,b,c,d=map(int,re.search(r"bounds=\"\[(\d+),(\d+)\]\[(\d+),(\d+)\]\"",n).groups()); print((a+c)//2,(b+d)//2); break
' "$1"; }
logn() { $ADB logcat -d -s OpenPlay:I | grep -c "$1"; }
wait_log() { local n0=$1 pat=$2; for i in $(seq 1 ${3:-60}); do [ "$(logn "$pat")" -gt "$n0" ] && return 0; sleep 1; done; echo "TIMEOUT waiting for log '$pat'" >&2; return 1; }
wait_out() { for i in $(seq 1 ${2:-120}); do grep -q "$1" $RUN/links.out && return 0; sleep 1; done; echo "TIMEOUT waiting for sender '$1'" >&2; return 1; }
clear_dialogs() { local d="$1" xy
  for t in Wait "Got it"; do if echo "$d" | grep -q "text=\"$t\""; then xy=$(echo "$d" | center "$t"); [ -n "$xy" ] && $ADB shell input tap $xy && echo "(dismissed a system dialog: $t)" >&2; fi; done; }
wait_text() { for i in $(seq 1 ${2:-60}); do d=$(dump); clear_dialogs "$d"; if echo "$d" | grep -q "text=\"$1"; then echo "$d"; return 0; fi; sleep 1; done; echo "TIMEOUT waiting for '$1'" >&2; return 1; }
# Taps $2 on the page that shows $1, after the 800 ms arming delay; screenshot to $3 if given.
answer() { local xml; xml=$(wait_text "$1" ${4:-90}) || return 1
  [ -n "${3:-}" ] && $ADB exec-out screencap -p > "$EV/$3"
  sleep 1.2; $ADB shell input tap $(echo "$xml" | center "$2"); echo "tapped $2 on: $1"; }

wait_text "Ready to receive" > $RUN/waiting.xml
FP=$($ADB exec-out run-as $PKG cat files/openplay/openplay.crt.pem | openssl x509 -outform der | sha256sum | cut -d' ' -f1 | tr a-f A-F | sed 's/../&:/g; s/:$//')
$ADB forward tcp:17290 tcp:7290 >/dev/null

# The test data: a file of random bytes, and two made-up clipboard texts (no real content).
head -c 300123 /dev/urandom > $RUN/quick-send-test.bin
SRC_SHA=$(sha256sum $RUN/quick-send-test.bin | cut -d' ' -f1)
CLIP="openplay clipboard test $(date +%s)"
BACK="phone to computer $(date +%s)"
fifo=$RUN/links.fifo; mkfifo $fifo
( GST_DEBUG=0 $CAST 127.0.0.1:17290 "$FP" $SECS --name "Linux laptop" \
    --send-file $RUN/quick-send-test.bin --clip "$CLIP" --expect-clip "$BACK-never-copied" \
    --link "https://example.org/openplay-pickup-test" --hostile-link < $fifo > $RUN/links.out 2>&1; echo "exit $?" >> $RUN/links.out ) &
CASTPID=$!
exec 7>$fifo
answer "Allow this device to cast?" Allow 01-cast-prompt.png || exit 1
code=$(wait_text "Cancel" | grep -o 'text="[0-9]\{3\} [0-9]\{3\}"' | head -1 | tr -cd 0-9)
[ ${#code} = 6 ] || { echo "no code on screen"; exit 1; }
echo "$code" >> $RUN/codes.txt   # laptop scratch only, for the log check; never in evidence
n0=$(logn "cast first frame")
echo "$code" >&7; exec 7>&-
wait_log $n0 "cast first frame" 60 || exit 1
echo "== cast is up"

echo "== Quick Send"
answer "Allow files from this device?" Allow 02-files-prompt.png || exit 1
answer "Accept these files?" Accept 03-files-offer.png || exit 1
wait_out FILE_DONE 120 || exit 1
sleep 3
$ADB exec-out screencap -p > $EV/04-files-saved-over-cast.png
PHONE_SHA=$($ADB shell sha256sum /sdcard/Download/OpenPlay/quick-send-test.bin | cut -d' ' -f1)
echo "source sha256 $SRC_SHA"
echo "phone  sha256 $PHONE_SHA"
[ "$SRC_SHA" = "$PHONE_SHA" ] && echo "QUICK_SEND_CHECKSUM_MATCH" || echo "QUICK_SEND_CHECKSUM_MISMATCH"
echo "staging left behind: $($ADB shell run-as $PKG find no_backup -type f | wc -l) file(s)"
$ADB shell ls -la /sdcard/Download/OpenPlay/ | sed 's/^/  /'

echo "== Shared Clipboard"
answer "Share clipboards with this device?" Allow 05-clipboard-prompt.png || exit 1
wait_out CLIPBOARD_SENT 60 || exit 1
wait_log 0 "put on the clipboard" 30 || exit 1
sleep 2
# The text that arrived is marked sensitive: sending it straight back is refused.
send_clip() { local xy; for i in $(seq 1 15); do
    xy=$($ADB shell dumpsys activity top | python3 ~/w-apklinks/run/view-by-id.py c11b0a1 $PKG) && break; sleep 1; done
  [ -n "$xy" ] || { echo "SEND_CLIPBOARD_NOT_FOUND"; return 1; }
  $ADB shell input tap $xy; echo "tapped Send clipboard at $xy"; }
send_clip; sleep 2
$ADB exec-out screencap -p > $EV/06-sensitive-copy-refused.png
grep -q CLIPBOARD_RECEIVED $RUN/links.out && echo "UNEXPECTED: sensitive text was sent" || echo "sensitive copy not sent: ok"
echo "== clipboard read back by pasting into Settings search (keys only if its search field was found)"
$ADB shell am start -a android.settings.APP_SEARCH_SETTINGS >/dev/null 2>&1; sleep 2
d=$(dump); xy=$(echo "$d" | python3 -c '
import re,sys
x=sys.stdin.read()
if "com.android.settings" not in x: sys.exit()
for m in re.finditer(r"<node [^>]*>", x):
    n=m.group(0)
    if "EditText" in n:
        a,b,c,e=map(int,re.search(r"bounds=\"\[(\d+),(\d+)\]\[(\d+),(\d+)\]\"",n).groups()); print((a+c)//2,(b+e)//2); break')
if [ -n "$xy" ]; then
  $ADB shell input tap $xy; sleep 0.5
  $ADB shell input keyevent 279; sleep 1   # KEYCODE_PASTE
  if dump | grep -qF "text=\"$CLIP\""; then echo "CLIPBOARD_HOLDS_SENT_TEXT"; else echo "CLIPBOARD_PASTE_NOT_SEEN"; fi
else
  echo "SETTINGS_SEARCH_NOT_FOUND (no keys sent)"
fi
$ADB shell am start -n $PKG/org.openplay.app.MainActivity >/dev/null; sleep 2
# The phone's clipboard now holds the computer's text, marked sensitive: Send must refuse it.
send_clip; sleep 2
$ADB exec-out screencap -p > $EV/07-sensitive-copy-refused-again.png
wait_out "CLIPBOARD_NOTHING_BACK\|CLIPBOARD_RECEIVED" 200 || true
grep "CLIPBOARD_RECEIVED\|CLIPBOARD_NOTHING_BACK" $RUN/links.out

echo "== Pick Up"
answer "Allow this device to send links?" Allow 08-link-ability-prompt.png || exit 1
wait_out LINK_SENT 60 || exit 1
answer "Open this link?" Open 09-link-prompt.png || exit 1
sleep 3
$ADB logcat -d | grep -E "START u0 \{act=android.intent.action.VIEW cat=\[android.intent.category.BROWSABLE\] dat=https://example.org" | sed 's/^.*\(START u0\)/\1/; s/ flg=.*cmp=/ cmp=/' | head -2 > $RUN/link-intent.txt
cat $RUN/link-intent.txt
echo "hostile link intents: $($ADB logcat -d | grep -c 'dat=javascript')"
# Back to the receiver before the system freezes it in the background.
$ADB shell am start -n $PKG/org.openplay.app.MainActivity >/dev/null
wait $CASTPID
grep -v "$CLIP\|$BACK" $RUN/links.out > $EV/sender.txt
cat $EV/sender.txt
wait_text "Ready to receive" 30 > /dev/null && echo "back on the waiting page after the sender ended"
$ADB shell run-as $PKG find no_backup -type f | wc -l | sed 's/^/staging files after the cast: /'

$ADB logcat -d > $RUN/logcat-full.txt
$ADB logcat -d -s OpenPlay:I > $EV/logcat-openplay.txt || true
while read -r c; do if grep -q "$c" $RUN/logcat-full.txt; then echo "CODE FOUND IN LOG"; else echo "shown code not in logcat: ok"; fi; done < $RUN/codes.txt
for t in "$CLIP" "$BACK"; do if grep -qF "$t" $RUN/logcat-full.txt; then echo "CLIPBOARD TEXT FOUND IN LOG"; else echo "clipboard text not in logcat: ok"; fi; done
if grep -q "openplay-pickup-test" $EV/logcat-openplay.txt; then echo "LINK FOUND IN APP LOG"; else echo "link not in the app's log: ok"; fi
$ADB shell settings put global hide_error_dialogs 0
$ADB forward --remove tcp:17290 || true
EOF
