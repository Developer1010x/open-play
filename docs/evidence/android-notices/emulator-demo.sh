#!/bin/bash
# On the laptop emulator: install the phone debug APK from ~/w-notify, grant notification access,
# show that nothing reaches the in-memory transport until com.android.shell is allowed in the
# Notice Sync settings (tapped through the UI), then that exactly the shell's notices arrive.
# Logs counts only. Evidence goes to ~/w-notify-evidence on the laptop; pulled to the Mac after.
~/scripts/openplay-linux.sh <<'R'
set -u
# adb reads stdin, which here is this very script: give it /dev/null.
adb_() { ~/Android/Sdk/platform-tools/adb "$@" </dev/null; }
A=adb_
OUT=~/w-notify-evidence; rm -rf $OUT; mkdir -p $OUT
APK=~/w-notify/android/app/build/outputs/apk/phone/debug/app-phone-debug.apk
COMP=org.openplay/org.openplay.app.notices.NoticeListenerService
RCV=org.openplay/org.openplay.app.notices.NoticeDebugReceiver
log() { echo "$*" | tee -a $OUT/run.txt; }
br() { $A shell am broadcast -n $RCV -a org.openplay.debug.NOTICES_$1 ${2:-} >/dev/null; sleep 1; }
report() { br REPORT "--es expect com.android.shell"; $A logcat -d -s OpenPlayNotices:I | grep 'report:' | tail -1 | sed 's/.*report:/report:/' | tee -a $OUT/run.txt; }
post() { $A shell cmd notification post -S bigtext -t "Demo title $1" "demo$1" "Demo body $1" >/dev/null; }
tap_text() { # tap the centre of the first node whose text contains $1
  rm -f $OUT/ui.xml
  for t in 1 2 3 4 5 6 7 8 9 10; do $A shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 && $A pull /sdcard/ui.xml $OUT/ui.xml >/dev/null 2>&1 && break; sleep 2; done
  [ -s $OUT/ui.xml ] || { log "UI: no dump"; return 1; }
  B=$(python3 - "$1" "$OUT/ui.xml" <<'P'
import sys,re,xml.etree.ElementTree as ET
for n in ET.parse(sys.argv[2]).iter('node'):
    if sys.argv[1] in (n.get('text') or '') or sys.argv[1] in (n.get('content-desc') or ''):
        x1,y1,x2,y2=map(int,re.findall(r'\d+',n.get('bounds'))); print((x1+x2)//2,(y1+y2)//2); break
P
)
  [ -n "$B" ] || { log "UI: '$1' not found"; return 1; }; $A shell input tap $B; sleep 2; }

open_settings() { # dismiss a "not responding" dialog of the slow emulator, then the overflow menu
  tap_text "Wait" 2>/dev/null; tap_text "More options" && tap_text "Notice Sync"; }
log "device: $($A shell getprop ro.product.model | tr -d '\r'), Android $($A shell getprop ro.build.version.release | tr -d '\r') (API $($A shell getprop ro.build.version.sdk | tr -d '\r'))"
# A debug APK signed by another machine's key cannot update in place: uninstall first.
$A install -r $APK 2>&1 | grep -q INSTALL_FAILED_UPDATE_INCOMPATIBLE && $A uninstall org.openplay >/dev/null && log "uninstalled an org.openplay signed with another debug key"
$A install -r $APK | tail -1
[ "$($A shell dumpsys package org.openplay | grep -c NoticeListenerService)" -gt 0 ] || { log "installed org.openplay has no NoticeListenerService: abort"; exit 1; }
$A logcat -c
$A shell am start -W -n org.openplay/org.openplay.app.MainActivity >/dev/null; sleep 2
log "== 1. access not granted yet: open Notice Sync settings"
tap_text "Wait" 2>/dev/null; sleep 3; open_settings; sleep 4
$A exec-out screencap -p > $OUT/1-settings-no-access.png
log "== 2. grant notification access: cmd notification allow_listener"
$A shell cmd notification allow_listener $COMP; sleep 3
log "listener enabled: $($A shell dumpsys notification | grep -c 'org.openplay/org.openplay.app.notices.NoticeListenerService')"
log "== 3. no computer attached, shell not allowed: post 2"
post 1; post 2; sleep 2; report
log "== 4. computer attached (in-memory transport), shell still not allowed: post 3"
br ATTACH; post 3; post 4; post 5; sleep 2; report
log "== 5. allow com.android.shell in the settings screen (UI tap)"
$A shell input keyevent KEYCODE_BACK; sleep 2   # leave step 1's settings page (stale)
$A shell am start -W -n org.openplay/org.openplay.app.MainActivity >/dev/null; sleep 2
open_settings
sleep 4; tap_text "com.android.shell"; sleep 2
$A exec-out screencap -p > $OUT/2-settings-shell-allowed.png
log "== 6. post 3 from the shell"
post 6; post 7; post 8; sleep 2; report
log "== 7. detach (session ends): post 2"
br DETACH; post 9; post 10; sleep 2; report
$A logcat -d -s OpenPlayNotices:I > $OUT/logcat-OpenPlayNotices.txt
log "== 8. the app's own log lines that hold the notification text (want 0)"
P=$($A shell pidof org.openplay | tr -d '\r')
log "app pid $P: $($A logcat -d --pid=$P | grep -cE 'Demo (title|body)')"
$A shell cmd notification disallow_listener $COMP
R
