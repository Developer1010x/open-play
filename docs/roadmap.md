# Roadmap

Planned, **not built**.

## Sound Only

Cast just the audio, with no screen capture. The sender pipeline needs a mode
without a video track, and the receiver a page without video.

## Second Screen

Use another computer as an extra display, not a mirror. It needs a virtual
monitor from the desktop (compositor specific), which is the hard part.
Remote input must wait till it has its own permission.

## Shared Keyboard and Mouse

Two computers running OpenPlay share one mouse and keyboard: move the pointer
off the edge of one screen and it appears on the other, and typing goes to the
computer the pointer is on. This is what Synergy and Input Leap do.

Rules it must follow, because it lets one computer type on another:

- Its own permission, asked on the receiving computer with Allow and then the
  6-digit code. Allowing a screen cast must never turn it on.
- Off until the user turns it on, and one clear switch to stop it, on both sides.
- Keys and clicks are never recorded or logged.
- Linux needs a way to inject input (the portal's RemoteDesktop, or `uinput`),
  which depends on the desktop. macOS and Windows each need their own.

It pairs with Second Screen: the extra screen is where the pointer goes.

## Smart boards, phones and tablets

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
