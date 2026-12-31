# Roadmap

Mostly planned, **not built**. "Second Screen" is partly built: capture of a
virtual monitor and a sender option exist on Linux (GNOME) and, EXPERIMENTAL,
on a Mac, for OpenPlay receivers. From Linux one hand run to an Android tablet
is on record; from a Mac no cast has been made.

## Sound Only

Cast just the audio, with no screen capture. The sender pipeline needs a mode
without a video track, and the receiver a page without video.

## Second Screen

Use another computer as an extra display, not a mirror. It needs a virtual
monitor from the desktop (compositor specific), which is the hard part. A Mac
has one only through classes Apple does not document (`CGVirtualDisplay`,
used by `openplay-capture/src/virtual_display.rs`); Windows would need a
display driver and has none.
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

## Bigger plan: what Mac users get, for everyone else

Apple's devices work together out of the box. The plan is to give Linux users
the same abilities, and Windows and Android users too, under OpenPlay's own
names. **Do not use Apple's product names** (Sidecar, Handoff, AirDrop, Universal
Control, Continuity); they are trademarks.

| OpenPlay name | Does what | Mac name it matches | State |
|---|---|---|---|
| Second Screen | Use another device as an extra monitor | Sidecar | Capture and sender option built (Linux with GNOME; a Mac, experimental, through private Apple classes); from a Mac never cast to a receiver |
| Shared Keyboard and Mouse | One mouse and keyboard across two computers | Universal Control | Planned (section above) |
| Shared Clipboard | Copy on one device, paste on the other | Universal Clipboard | Planned |
| Quick Send | Send files and folders to a nearby device | AirDrop | Planned |
| Camera Link | Use a phone as the computer's webcam | Continuity Camera | Planned, needs the Android app |
| Pick Up | Open the same link or page on the other device | Handoff | Built for a cast between the desktop apps, tested in one process; not tried between two devices |
| Sound Only | Cast just the audio | AirPlay audio | Built for OpenPlay and AirPlay (Linux sender); never tried on two machines or real AirPlay hardware |
| Notice Sync | Show phone notifications and calls on the computer | iPhone notifications and calls | Planned, needs the Android app |
| Remote View | Look at and control another computer from afar | Screen Sharing | Later |

Left out on purpose: automatic unlock by a nearby device (too risky to get
wrong) and sharing a phone's mobile connection.

### Rules for all of them

- **One trust step.** Devices are paired once (Allow, then the 6-digit code, the
  same as a cast), and the pairing is remembered, never the permission.
- **A separate permission for each ability.** Allowing a screen cast never
  turns on typing, the clipboard or files. Each is off until someone turns it on,
  and each has one switch to stop it, on both devices.
- **Private by default.** Nothing is recorded, logged or sent off the local
  network. The clipboard can hold passwords, so it sends text only at first and
  never sends a copy by itself without the switch being on.
- **Linux first, honestly labelled.** Each feature says which desktops and
  systems it has been tried on.

### Be aware: KDE Connect already does some of this

KDE Connect (and GSConnect on GNOME) already offers clipboard sharing, file
sending, notifications and a shared keyboard and mouse between Linux and Android.
OpenPlay should not copy all of it badly. Cast-related abilities (Second Screen,
Sound Only, Shared Keyboard and Mouse with a screen) are where OpenPlay adds
the most. For the rest, decide first whether to build, or to work alongside it.

### Suggested order

1. Finish Second Screen and prove it between two real machines.
2. Shared Keyboard and Mouse, which goes with it.
3. The common pairing and per-ability permission layer, used by everything after.
4. Quick Send and Shared Clipboard (they share the same layer).
5. Sound Only.
6. Android app (needed for Camera Link and Notice Sync), then those two.
7. Pick Up, then Remote View.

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
