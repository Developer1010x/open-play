# Roadmap

What 1.0.0 has, and what is open after it. There are no dates here, and a line in
the open list is not a promise. What was tried on real devices is in the
[README](../README.md); where each
feature's code lives is in [features-map.md](features-map.md).

## Done

*Built* means the code is in 1.0.0 and tested in one process. It does not mean that
somebody has seen it work between two devices.

| Feature | What it does | In 1.0.0 |
|---|---|---|
| Screen casting | Shows a screen on another device with OpenPlay, after Allow and the code | From Linux, macOS, Windows and the Android phone app |
| Computer sound ("Share sound too") | Sound with the picture | From Linux and Windows |
| "Sound Only" | The computer's sound without the screen | From Linux, to OpenPlay receivers and AirPlay speakers |
| "Second Screen" | The other device becomes an extra screen | From Linux with GNOME; from a Mac, experimental |
| "Quick Send" | Files and folders, during a cast or without one | All systems. Without a cast: between computers only |
| "Shared Clipboard" | Sends copied text when a person presses the button | During a cast |
| "Pick Up" | Sends one web link, which opens only when a person presses Open | During a cast |
| Touch control | The Android phone app moves the pointer of a computer | To Linux, macOS and Windows |
| "Camera Link" | A phone's camera as the computer's webcam | From the Android phone app to Linux |
| "Notice Sync" | A phone's notifications on the computer | From the Android phone app |
| "Remote view" | Shows another computer's screen over VNC, view only | In the PC app |
| Android apps | The phone app shares and receives, the board app receives | Yes |
| Receiving from an iPhone or a Mac | Screen mirroring over AirPlay | Off until turned on |
| "Reach" | A cast between two networks through a relay you run | Experimental, off until turned on |
| Installers | `.deb`, tarball, Flatpak, `.dmg`, Windows installer, `.apk` | Built by the release workflow, see [releasing.md](releasing.md) |

## Open: asked for and not built

These were requested by the project owner.

- **"Second Screen" on Windows.** Windows makes an extra screen only through a
  display driver, and OpenPlay has none.
- **Computer sound from a Mac.** "Share sound too" is not offered there, because
  nothing in OpenPlay captures a Mac's own sound yet.
- **"Sound Only" from Windows, a Mac and Android.** The sender refuses it on every
  system but Linux. Windows already captures sound for a cast. A Mac needs the point
  above first.

## Open: built, and waiting for real devices

- A fully recorded cast between two computers, with the logs of both ends
  ([two-machine-test.md](two-machine-test.md)).
- A long cast between two networks, over a VPN and through the relay
  ([reach.md](reach.md)).
- Miracast to a real screen, AirPlay sound to a real speaker, a file to a real DLNA
  TV, and Remote view of a real VNC server.
- The Android app on a phone.
- Receiving from Apple devices with OpenPlay's own receiver on a computer.
- Touch and drawing on a real smart board.

## Open: not finished

- AirPlay video to a receiver that asks for pairing
  ([#66](https://github.com/Developer1010x/open-play/issues/66)). Receivers that
  need FairPlay stay out of reach: OpenPlay does not send FairPlay
  ([crypto.md](crypto.md)).
- Sound with AirPlay and Miracast screen casts.
- Receiving Miracast.
- **Shared Keyboard and Mouse**, one keyboard and mouse for two computers. The rules
  and the state machine are built, and touch control uses them. Reading the keyboard
  and mouse of a computer is not built. It lets one computer type on another, so
  these rules stand: its own permission on the receiving computer, with Allow and
  then the 6-digit code; a screen cast never turns it on; off until a person turns it
  on, and one clear switch to stop it on both sides; keys and clicks are never
  recorded or logged.
- Control in Remote view. Today it is view only.
- Quick Send without a cast to the Android app, which refuses it today.
- "Print Inbox" (`openplay-ipp`) and receiving over AirDrop (`openplay-airdrop`) are
  libraries that no app uses yet.
- Live captions in a release build ([live-captions-design.md](live-captions-design.md)).
- Presenting from a web browser ([browser-sender.md](browser-sender.md)).
- Choosing a part of the screen with the mouse. Today it is typed as pixel values.
- Signed installers for macOS and Windows, and packages for Homebrew, Winget and AUR.

## Left out on purpose

- Unlocking a computer because a device is near.
- Sharing a phone's mobile connection.
- Anything that accepts a request without a person.

## Rules for every feature

- **One trust step.** Devices are paired once, with Allow and the 6-digit code. The
  pairing may be remembered, the permission is not.
- **A separate permission for each ability.** Allowing a cast never turns on typing,
  the clipboard or files. Each has its own question and its own way to stop it.
- **Private by default.** What is typed, copied or sent is never logged. Nothing
  leaves the local network unless a person turns Reach on or uses a VPN.
- **Honest labels.** Each feature says on which systems it was tried.
- **Our own names.** Apple's product names are trademarks and are not names of
  OpenPlay's features.
