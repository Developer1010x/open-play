Phone abilities on the emulator against the real Rust receiver (#199, #191, #198)
Run 2026-12-23 03:15 IST on the laptop (Linux): AVD x86_64, API 36, phone debug
APK from branch feat/prajwall-apk-phone-abilities. Script: emulator-run.sh.

Receiver: crates/apps/openplay-receiver/examples/receiver_probe.rs, built with
--features probe. It runs openplay_receiver's own session loop, gate and
ability hubs. Fakes stand in only for three things:
- the input portal (FakeInputInjector);
- v4l2loopback (a camera that counts and parses what it is given);
- the desktop notification server.
The probe presses Allow and answers each ability the way a person would. It
presses the computer's Stop for the camera after 15 s. It prints counts and
test markers only, never key codes or text.

What the run shows (probe.log, run.txt):

- The share: PENDING, ALLOWED, CODE_SHOWN, then the code typed on the phone.

- Notice Sync (screenshot 2): ABILITY_ASKED and ABILITY_ALLOWED for notices
  when the switch is turned on. The debug-only NOTICES_POST_TEST posts three
  test notifications from org.openplay:
  - a public one (PLAINNOTE);
  - a private one, whose public version says PUBVER and whose private text
    says PRIVTEXT;
  - a secret one (SECRETTEXT).
  Result: NOTICES shown=2 withdrawn=2 markers_seen=[PLAINNOTE,PUBVER]. The
  private text and the secret notification never reached the computer. Both
  notifications that were shown were withdrawn when cancelled.

- Touch control (screenshot 3): ABILITY_ASKED and ABILITY_ALLOWED for input,
  then INPUT_INDICATOR_DRAWN. The run does a swipe and a tap on the pad and
  types "hi" in the keyboard field. Result:
  INPUT events=39 keys=4 buttons=2 motion=33 held_now=0 keys_match=true
  keys=4 is h and i, each down and up. Leaving the page released everything.

- Camera Link (screenshots 4 and 5):
  1. ABILITY_ASKED and ABILITY_ALLOWED for camera.
  2. The CAMERA permission is granted on Start.
  3. The red "Camera on" bar shows (screenshot 4).
  4. The computer presses Stop (ABILITY_STOPPED_HERE camera). Result:
     CAMERA opens=1 open=false closes=1 size=1280x720 frames=195 idr=7
     sps_profile=66 constrained=true
  5. The page says "Stopped by the computer" (screenshot 5).
  The emulator's encoder made the stream. camera-discoverer.txt is
  gst-discoverer-1.0 run on what the computer received: H.264 Constrained
  Baseline, 1280x720. camera-first-frame.png is its first decoded frame (the
  emulator's test pattern). The raw .h264 file is not committed.

- phone-logcat.txt: the app's own log lines only. They name steps, never
  content.

Not shown here; these need a real phone or desktop:
- two-finger scroll (adb cannot drive two fingers);
- a real camera and a hardware encoder;
- the real input portal, v4l2loopback and notification server;
- two separate machines.
