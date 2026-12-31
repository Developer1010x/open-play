# OpenPlay for Android

Two apps that show a computer's screen on an Android device. One of them can also share
the device's own screen.

- **Phone app** ("OpenPlay", id `org.openplay`), for phones and tablets: it receives, and
  it shares its screen to a computer running OpenPlay.
- **Board app** (also shown as "OpenPlay", id `org.openplay.board`), for smart boards and
  other screens on a wall: it only receives. It has no permission and no code to capture
  its own screen, sound or camera.

> **Status: beta.** Tried on emulators and, by hand, on one tablet (Lenovo TB-X304L,
> Android 8.1). **Never tried on a phone.** The [table below](#what-works-and-how-it-was-seen)
> says how each feature was seen.

## Install it

**You need** Android 8.0 or newer and a 64-bit ARM, 32-bit ARM or x86_64 processor
(nearly every phone and tablet). The 32-bit ARM version has never been tried on such a
device.

1. On the Android device, open the
   [release page](https://github.com/Developer1010x/open-play/releases/latest) and download
   one file, with the version in place of `<version>`:
   - `OpenPlay-<version>-android-phone.apk` for a phone or tablet;
   - `OpenPlay-<version>-android-board.apk` for a board.
2. Open the downloaded file. Android asks you to allow installing apps from the browser or
   file manager you used. Allow it, go back, and press Install.
3. Open **OpenPlay**.

If a release has no Android file, there is none for that version: build it, as
[below](#build-it).

A name that ends in `-debug.apk` is a test build, not signed with the project's own key.
Android does not install a build over one with another key: remove the old app first. That
also removes the devices it remembers. The phone app and the board app can be installed side by side.

## Show a computer's screen on this device

1. Put both on the same network. Open OpenPlay on the Android device and leave it open. Its
   main screen says "Ready to receive", with its name and address.
2. On the computer, open OpenPlay, go to **Share**, and pick this device in the list. If it
   is not there, press **Not listed?** and type the address shown on the device.
3. On the device, press **Allow**. The name on the question is chosen by the sender, so
   allow only a device you know.
4. Type the 6-digit code shown on the device into the computer.

If you tick "Remember this device (no code next time)" before Allow, that computer skips
the code next time, but never Allow. To stop, press **End** on the device; tap the picture
if the bar is hidden. The app shows one computer at a time.

**From an iPhone, iPad or Mac:** press **Receive from Apple devices** and keep that page
open. On the Apple device choose Screen Mirroring, then this device's name. Press Allow
here, and type the 4-digit code on the Apple device. It shows the picture only, with no
sound.

## Share this device's screen (phone app)

1. On the computer, open OpenPlay, go to **Receive** and press **Start receiving**.
2. On the phone, press **Share screen**. Under "Options" you can turn on "Share phone
   sound" (Android 10 or newer) or set "Stop after".
3. Pick the computer, or type its address and press **Share to this address**.
4. Android asks whether OpenPlay may capture the screen. Agree. It asks every time.
5. At the computer, press Allow. Then type the code the computer shows into the phone and
   press **Send code**.

While sharing, the same page has "Control the computer", "Use as webcam", "Send
notifications to the computer" and "Pick Up". The computer asks for each one first. **Stop
sharing** is on the page, and Stop is in the notification.

## What each permission is for

Android grants the first four without asking. No permission is needed to save received
files.

| Permission | App | What it is for | When Android asks |
|---|---|---|---|
| Network access (`INTERNET`, `ACCESS_NETWORK_STATE`) | both | The connection to the computer, and the address on the main screen | never |
| Wi-Fi multicast (`CHANGE_WIFI_MULTICAST_STATE`) | both | Finding devices, and being found, on the network | never |
| Wake lock (`WAKE_LOCK`) | both | Keeping Wi-Fi awake during a cast | never |
| Foreground service (`FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PROJECTION`) | phone | Going on sharing the screen while you use other apps | never; the capture question comes at every share |
| Notifications (`POST_NOTIFICATIONS`) | phone | The "sharing" notification with its Stop button | when you share, on Android 13 or newer |
| Record audio (`RECORD_AUDIO`) | phone | "Share phone sound". Android wants it for capturing what apps play. The microphone is never used | when "Share phone sound" is on |
| Camera (`CAMERA`) | phone | "Use as webcam", only while that page is open | when you press Start there |
| Notification access (a switch in Android's settings) | phone | Notice Sync: reading notifications of the apps you choose. None are chosen at first | you turn it on yourself, from the Notice Sync page |

## What works, and how it was seen

- **Tablet**: used by hand on the one tablet named above. No full log or photo was kept,
  except a log of Apple mirroring. Most records do not say which of the two apps it was.
- **Emulator**: run on an Android emulator against OpenPlay's Rust code. Screenshots and
  logs are in [`docs/evidence/`](../docs/evidence/README.md).
- **Unit tests**: never run on a device.

"No" means that the app does not have it.

| Feature | Phone app | Board app | How it was seen |
|---|---|---|---|
| Receive a cast, with Allow and the code | yes | yes | Tablet, from a Linux laptop (25 December 2026) and from a Mac (25 and 31 December); emulator, both apps |
| Be found by the computer's list | yes | yes | Emulator: the device announces itself, and no computer could see that; no record from a real network |
| Sound of a received cast | yes | yes | Emulator: sound was sent to both apps; no record that anybody heard it |
| Be an extra screen ("Second Screen") | yes | yes | Tablet, from Linux with GNOME (25 December) and from a Mac, experimental (31 December). Delay never measured |
| Receive from Apple devices, picture only | yes | yes | Tablet, board app, one Apple device ([record](../docs/evidence/android-airplay/README.md)). Never with the phone app |
| Quick Send: files from the computer during a cast | yes | yes | Emulator, phone app. On the tablet a file was offered; no record that one arrived |
| Quick Send with no cast running | no | no | The app refuses such a request |
| Shared Clipboard during a received cast | yes | yes | Tablet, with a Mac (29 December); emulator, phone app |
| Pick Up: a web link from the computer | yes | yes | Emulator, phone app; never with the desktop apps |
| Pick Up: a web link to the computer | yes | no | Unit tests |
| Live captions (Android 13 or newer) | yes | yes | Unit tests; never with a speech recogniser |
| Share screen | yes | no | Tablet, to a Linux laptop and to a Mac (25 December); emulator |
| Share phone sound (Android 10 or newer) | yes | no | Emulator; one report by hand (28 December, [#192](https://github.com/Developer1010x/open-play/issues/192)) with no log and no device named |
| Control the computer while sharing | yes | no | Tablet, briefly: on GNOME, and on a Mac, where swipes moved the pointer and nothing else was tried; emulator |
| Camera Link ("Use as webcam") while sharing | yes | no | Tablet, to a computer with GNOME; emulator |
| Notice Sync while sharing | yes | no | Emulator only |
| Reach, through a relay (experimental) | yes | no | One computer and an emulator, with no picture sent; never between two networks |
| Drawing over a received cast | no | no | Only the rules exist (`core-drawing`), with unit tests |

Sharing the phone's screen asks for the code every time: remembering a computer is not
built. What is still open is in
[the developer page](../docs/android-development.md#what-is-missing).

---

# For developers

The rest of this page is about building the apps. The rules of each module, the tests and
how each part matches the Rust code are in
[`docs/android-development.md`](../docs/android-development.md). The design is in
[`docs/android-receiver-design.md`](../docs/android-receiver-design.md).

## What is here

One Gradle project. The `core-*` modules are plain Kotlin and need no Android SDK, except
`core-media`.

| Module | What it holds |
|---|---|
| [`app`](app/README.md) | The Android app, in two flavours, `phone` and `board` |
| [`core-protocol`](core-protocol/README.md) | The messages, their checks, and the gate: Allow, then the code |
| [`core-net`](core-net/README.md) | The receiver's certificate, its TLS signaling server and the session loop |
| [`core-crypto`](core-crypto/README.md) | Pairing, through the Rust library `openplay-crypto-jni` |
| [`core-media`](core-media/README.md) | The picture and sound of a received cast, over libwebrtc (needs the SDK) |
| [`core-airplay`](core-airplay/README.md) | Receiving from Apple devices, through the Rust library `openplay-airplay-rx-jni` |
| [`core-sender`](core-sender/README.md) | Sharing the phone's screen: target, handshake, abilities |
| [`core-abilities`](core-abilities/README.md) | The rules for asking and granting an ability |
| [`core-links`](core-links/README.md) | Quick Send, Shared Clipboard and Pick Up |
| [`core-input`](core-input/README.md) | Touch control of the computer |
| [`core-camera`](core-camera/README.md) | Camera Link |
| [`core-notices`](core-notices/README.md) | Notice Sync |
| [`core-captions`](core-captions/README.md) | Live captions |
| [`core-reach`](core-reach/README.md) | Reach (experimental) |
| [`core-drawing`](core-drawing/README.md) | Drawing over the video; no app uses it yet |

Pairing and the Apple receiver's protocol are written in Rust only, never again in Kotlin.
A change to a wire message or to `fixtures/` in the Rust code must be mirrored here.

## Build it

You need Java 17, the Android SDK with platform 36, the Android NDK, and Rust. Gradle comes
from the wrapper. Run everything from the root of the repository.

```sh
export ANDROID_HOME=$HOME/Android/Sdk      # on a Mac: $HOME/Library/Android/sdk

# 1. The two Rust libraries, for every processor the APK supports
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
scripts/android-jni-build                  # one only: scripts/android-jni-build x86_64

# 2. Both apps
./android/gradlew -p android :app:assemblePhoneDebug :app:assembleBoardDebug
```

The files are `android/app/build/outputs/apk/phone/debug/app-phone-debug.apk` and
`android/app/build/outputs/apk/board/debug/app-board-debug.apk`.

- **Do not skip step 1.** The app still builds without the libraries, but it cannot pair and
  says that the library is missing. They are never committed.
- `scripts/android-jni-build` takes the NDK from `ANDROID_NDK_HOME` or `ANDROID_NDK_ROOT`,
  else the newest one under `$ANDROID_HOME/ndk/`.
- The SDK can also be named by `ANDROID_SDK_ROOT` or by `sdk.dir` in
  `android/local.properties`. Without one, `:app` and `:core-media` are not part of the
  build, and Gradle says "project 'app' not found".
- On a small machine add `--max-workers=2`.

### Signing a release build

`:app:assemblePhoneRelease` and `:app:assembleBoardRelease` sign the APK only when these
environment variables are set. Without the first one the release APK is unsigned.

| Variable | What it names |
|---|---|
| `OPENPLAY_ANDROID_KEYSTORE` | the path of the keystore file |
| `OPENPLAY_ANDROID_KEYSTORE_PASSWORD` | the keystore's password |
| `OPENPLAY_ANDROID_KEY_ALIAS` | the key's alias |
| `OPENPLAY_ANDROID_KEY_PASSWORD` | the key's password |

Never put a keystore or a password in the repository. How a release gets them is in
[`docs/releasing.md`](../docs/releasing.md).

## Test it

```sh
# The plain modules: Java 17 only, no SDK. With an SDK this also tests the app.
./android/gradlew -p android test

# The app: unit tests and lint of both flavours, and the board check
./android/gradlew -p android :app:testPhoneDebugUnitTest :app:testBoardDebugUnitTest
./android/gradlew -p android :app:lintPhoneDebug :app:lintBoardDebug
./android/gradlew -p android :app:verifyBoardDebugNoCapture
```

`verifyBoardDebugNoCapture` fails if the board app could capture the screen, sound or a
camera. It reads the finished APK, so a library cannot bring such code in unseen.
`:app:check` runs it too, but lints one flavour only.

**Interop tests** run the Kotlin code against the real Rust code on one computer. Each needs
cargo and Java 17:

| Script | What runs against what |
|---|---|
| `scripts/android-net-interop` | the Rust client against the Kotlin signaling server |
| `scripts/android-pairing-interop` | a Rust sender against the Kotlin gate, with the real pairing library |
| `scripts/android-share-interop` | the phone's sender code against the real Rust receiver; also needs GStreamer |
| `scripts/android-reach-interop` | the Kotlin Reach code against the real relay and Rust client |

**Tests on a device or an emulator** are `:app:connectedPhoneDebugAndroidTest` and
`:core-media:connectedDebugAndroidTest`. They install on every device that is attached, and
CI does not run them.

`scripts/android-api-check` finds Java calls in the plain modules that Android 8.0 does not
have. CI runs it in `.github/workflows/android-app.yml`; the plain modules and three of the
interop scripts run in `.github/workflows/android-core.yml`.

## Where the details went

- [What each module does, and what its tests prove](../docs/android-development.md#what-is-here)
- [Limits of the signaling server](../docs/android-development.md#signaling-server-limits-core-net)
- [How the board check works](../docs/android-development.md#the-board-check)
- [Known differences from Rust](../docs/android-development.md#known-differences-from-rust)
- [Live captions](../docs/android-development.md#live-captions)
- [What is missing](../docs/android-development.md#what-is-missing)
