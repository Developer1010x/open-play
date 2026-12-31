# Standards

What every change has to meet.

## Machines and software we support

| Item | Baseline |
|---|---|
| RAM | 4 GB and above |
| CPU / GPU | Hardware H.264 where present, x264 and `avdec_h264` otherwise |
| Old or weak machine, slow Wi-Fi | Use the **Save data** preset (720p, 20 fps, 2 Mbps) |
| GStreamer | 1.22 or newer |
| Rust | 1.88 or newer |
| Linux desktop | XDG Desktop Portal and PipeWire. Old portals can share only full screens |
| macOS | 13 or newer, Apple Silicon. Tried by hand |
| Windows | 10 or 11, 64-bit. New: installed on one Windows 10 PC so far |
| Android | 8.0 or newer. Tried on one tablet and emulators, never on a phone |

The 4 GB figure is a target. It is not yet measured on such a machine.

Measured on a development machine, release build, window idle and not casting:
sender about 82 MB RAM and 23 MB on disk, receiver about 80 MB RAM and 18 MB.
GStreamer and its plugins are extra. Memory during a cast is not measured.

## Resources

- Do not queue video without a limit.
- Do not redraw the UI continuously when a timer is enough.
- Heavy or optional work (sound, crop, scaling) stays off until asked for.
- A new dependency needs a reason, and must pass `cargo deny check` (`deny.toml`).

## Security and safety

- Nothing is shown before **Allow**, and no timeout may accept.
- The approval code gets one guess per Allow. Remembered devices skip the code, never the prompt.
- The sender sends no media until the receiver has proved itself.
- Discovered receivers are always certificate pinned.
- Never log codes or secrets. Secret files are owner-only.
- Bound and validate everything which comes from the network.
- Sharing of sound is off by default.
- Each ability (files, clipboard, links, touch control, camera, notices) has its own
  question. A cast never grants one, and no timeout accepts.

## Before merging

```bash
scripts/check
```

It runs the format check, clippy, the repository checks, the tests and a release
build. The branch, pull request and review rules are in
[CONTRIBUTING.md](../CONTRIBUTING.md).

Say "verified" only for what was seen working on real machines.
