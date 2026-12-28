# docs/evidence/android-share

Records of emulator runs in which the Android phone build shares its screen, and optionally its sound, to a Rust receiver probe (`crates/apps/openplay-receiver/examples/receiver_probe.rs`). `run.txt` is the runs' own account: the setup, the flow every run followed, what each sub-folder's logs contain, and what the runs do not show.

| Name | What it is |
|---|---|
| `run.txt` | The runs' own notes. Read this first. |
| `emulator-run.sh` | A copy of the bash script that drove the runs. |
| [`video/`](video/README.md) | The run with sound off: logs, the capture dialog's text and screenshots. |
| [`sound/`](sound/README.md) | The run with "Share phone sound" on and a test tone playing: logs. |
| [`sound-opted-out/`](sound-opted-out/README.md) | The run with the same tone played by an app that does not allow capture: logs. |
| [`final-build/`](final-build/README.md) | The run of the branch's last build, with sound on: logs. |

See [../README.md](../README.md) for the other evidence folders.
