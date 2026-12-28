# docs/evidence/android-phone-abilities

Records of an emulator run in which the Android phone build shares its screen to a Rust receiver probe (`crates/apps/openplay-receiver/examples/receiver_probe.rs`) and then uses Notice Sync, touch control and Camera Link over that share. `README.txt` in this folder is the run's own account: the setup, which parts were fakes, what each log line means, and what the run does not show.

| File | What it is |
|---|---|
| `README.txt` | The run's own notes, written with the run. Read this first. |
| `emulator-run.sh` | The bash script that drove the run. |
| `run.txt` | Text output of the script: each tap, each screen's text, and the probe's counters. |
| `probe.log` | Text output of the receiver probe: counts and test markers. |
| `phone-logcat.txt` | Android logcat text: the app's own log lines. |
| `camera-discoverer.txt` | Output of `gst-discoverer-1.0` on the camera stream the computer received. |
| `camera-first-frame.png` | Image: per `README.txt`, the first decoded frame of that stream. |
| `1-share-page.png`, `2-notices-on.png`, `3-control-on.png`, `4-webcam-on.png`, `5-webcam-stopped-by-computer.png` | Screenshots, numbered in order and named by step. |

See [../README.md](../README.md) for the other evidence folders.
