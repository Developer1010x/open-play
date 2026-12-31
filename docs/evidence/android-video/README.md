# docs/evidence/android-video

Records of a Rust sender casting video to the Android receiver app. This folder has no notes file of its own; `docs/android-development.md` refers to it as the evidence of a cast on the emulator, from a Rust sender on the same laptop through `adb forward`. What follows says only what each file is.

| File | What it is |
|---|---|
| `sender-AB.txt`, `sender-ABCD.txt` | Text output of the Rust sender. Each line starts with a label (`full`, `endtap`, and in the longer file `killed` and `tablet`) followed by the sender's own line, such as `CONNECTED`, `OFFER_SENT`, `MEDIA_CONNECTED` or `RESULT`. |
| `board-sender-A.txt` | The same kind of output, with the `full` label only. |
| `logcat-openplay-AB.txt`, `logcat-openplay-ABCD.txt` | Android logcat text of the app under the `OpenPlay` tag. |
| `board-logcat-openplay-A.txt` | The same kind of logcat text, with the `board-` prefix. |
| `01-prompt.png`, `02-casting-portrait.png`, `03-casting-landscape.png`, `04-end-tap-before.png`, `05-tablet-waiting.png`, `06-tablet-casting.png` | Screenshots, numbered in order and named by step. |
| `board-01-prompt.png`, `board-02-casting-portrait.png`, `board-03-casting-landscape.png` | Screenshots with the `board-` prefix, named by step. |

See [../README.md](../README.md) for the other evidence folders.
