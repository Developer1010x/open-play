# Roadmap

Planned, **not built**.

## Sound Only

Cast just the audio, with no screen capture. The sender pipeline needs a mode
without a video track, and the receiver a page without video.

## Second Screen

Use another computer as an extra display, not a mirror. It needs a virtual
monitor from the desktop (compositor specific), which is the hard part.
Remote input must wait till it has its own permission.

## Smart boards, phones and tablets

Boards which cannot install an app can use the browser receiver already: press
**Start browser sharing** on the sender and open the address in the board's
browser. It has been tried only with Chrome on one machine.

Computers get the PC app (`openplay`). Smart boards get only the receiver.

| Target | State |
|---|---|
| Linux computer | Built and tested in-process |
| Windows computer, smart board (`.exe`) | Not built or tested. Needs GStreamer bundled in an installer; the sender's screen capture is untried |
| macOS computer | Not built or tested. Same, with a `.app` and screen recording permission |
| Android smart board, receiver `.apk` | Not started. Needs the Android GStreamer SDK, an Android entry point for eframe, mDNS multicast permission and hardware decode |
| Android phone and tablet, `.apk` | Not started. As above, and sharing the screen needs a MediaProjection capture source written in Java/Kotlin |

Do the Android receiver first: it has no screen capture to write.

## Also pending

- Test between two real machines.
- AirPlay video over the encrypted channel.
- Region selection by mouse (today it is by pixel values).
- Dependency vulnerability scan in CI.
