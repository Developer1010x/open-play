# docs/evidence/android-links

Records of an emulator run in which a Rust sender casts to the Android phone build with abilities. `run-steps.txt` lists the steps: Allow for the cast, then Quick Send (a file sent and its SHA-256 compared on both sides), Shared Clipboard, and Pick Up (a link opened on the phone).

| File | What it is |
|---|---|
| `emulator-run.sh` | The bash script that drove the run: installs the phone debug APK, forwards the signaling port, casts, and taps each prompt. Its header describes every step. |
| `run-steps.txt` | Text output of the script, step by step. |
| `sender.txt` | Text output of the Rust sender (lines such as `CONNECTED`, `CODE_WANTED`, `ACCEPTED`). |
| `logcat-openplay.txt` | Android logcat text of the app. |
| `01-cast-prompt.png`, `02-files-prompt.png`, `03-files-offer.png`, `04-files-saved-over-cast.png`, `05-clipboard-prompt.png`, `06-sensitive-copy-refused.png`, `07-sensitive-copy-refused-again.png`, `08-link-ability-prompt.png`, `09-link-prompt.png` | Screenshots, numbered in order and named by the prompt or step. |

See [../README.md](../README.md) for the other evidence folders.
