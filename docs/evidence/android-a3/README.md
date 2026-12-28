# docs/evidence/android-a3

Records of Rust probes run against the Android receiver app, once for the phone build (`org.openplay`) and once for the board build (`org.openplay.board`). The two `run-*.txt` files list the steps: `pinned_probe` with the right fingerprint, `pinned_probe` with a wrong fingerprint, `pairing_probe` with Allow tapped and the code read off the screen, `pairing_probe` with a wrong code, and a search of logcat for the shown code.

| File | What it is |
|---|---|
| `run-phone.txt` | Text output of the run against the phone build: the fingerprint and address read from the app, then each step's probe output and exit code. |
| `run-board.txt` | The same for the board build. |
| `logcat-org.openplay.txt` | Android logcat text of the phone build's process. |
| `logcat-org.openplay.board.txt` | Android logcat text of the board build's process. |
| `01-waiting.png`, `02-prompt.png`, `03-code.png`, `04-connected.png` | Screenshots, named by step. |
| `board-01-waiting.png`, `board-02-prompt.png`, `board-03-code.png`, `board-04-connected.png` | Screenshots with the `board-` prefix, named by step. |

See [../README.md](../README.md) for the other evidence folders.
