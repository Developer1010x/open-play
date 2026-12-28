# docs/evidence/android-notices

Records of an emulator run of Notice Sync's notification listener in the Android phone build. `run.txt` lists the steps: open the Notice Sync settings before access is granted, grant notification access, post notifications with no computer attached, attach an in-memory transport, allow one app (`com.android.shell`) in the settings screen, post again, detach, and count the app's own log lines that hold notification text.

| File | What it is |
|---|---|
| `emulator-demo.sh` | The bash script that drove the run. Its header says it logs counts only. |
| `run.txt` | Text output of the script: each step and the counters reported after it. |
| `logcat-OpenPlayNotices.txt` | Android logcat text under the `OpenPlayNotices` tag. |
| `1-settings-no-access.png` | Screenshot, named for the settings screen before access. |
| `2-settings-shell-allowed.png` | Screenshot, named for the settings screen with the shell app allowed. |

See [../README.md](../README.md) for the other evidence folders.
