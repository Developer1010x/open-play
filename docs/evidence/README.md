# docs/evidence

Records kept from real test runs: logs, screenshots and the scripts that drove them. Each folder is one run or a set of related runs. The files are kept as they were captured; read the folder's own notes for what the run was.

| Folder | What it holds |
|---|---|
| [`android-a3/`](android-a3/README.md) | Rust probes against the Android receiver app, phone and board builds: fingerprint pinning, Allow and the code. |
| [`android-airplay/`](android-airplay/README.md) | An Apple device mirroring to the Android board build through OpenPlay's own AirPlay receiver. |
| [`android-links/`](android-links/README.md) | Quick Send, Shared Clipboard and Pick Up from a Rust sender to the Android app on an emulator. |
| [`android-notices/`](android-notices/README.md) | Notice Sync's notification listener on an emulator. |
| [`android-phone-abilities/`](android-phone-abilities/README.md) | Notice Sync, touch control and Camera Link from the phone build on an emulator to a Rust receiver probe. |
| [`android-share/`](android-share/README.md) | The Android app sharing its screen and sound to a Rust receiver probe. |
| [`android-video/`](android-video/README.md) | A Rust sender casting video to the Android receiver app. |
| [`quick-send-files-only/`](quick-send-files-only/README.md) | Quick Send without a cast between running apps: one Mac, and a Mac and a Linux laptop. |

See [../README.md](../README.md) for the documentation index, and [`../testing.md`](../testing.md) for the test tiers.
