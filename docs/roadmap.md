# Roadmap

Planned, **not built**.

## Sound Only

Cast just the audio, with no screen capture. The sender pipeline needs a mode
without a video track, and the receiver a page without video.

## Second Screen

Use another computer as an extra display, not a mirror. It needs a virtual
monitor from the desktop (compositor specific), which is the hard part.
Remote input must wait till it has its own permission.

## Also pending

- Test between two real machines.
- AirPlay video over the encrypted channel.
- Region selection by mouse (today it is by pixel values).
- Dependency vulnerability scan in CI.
