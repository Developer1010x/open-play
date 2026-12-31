# Changelog

All notable changes to OpenPlay. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

**How to read this:** an entry says what was *built*. It does not say a feature
works unless it says it was tried, and where. The README's Status table is the
current word on what has been confirmed on real hardware. A release's section is
copied into the GitHub Release by `.github/workflows/release.yml`, so write each
line as something a person who does not read the code can understand.

## [Unreleased]

Everything below is on `master` and is **not in any release yet**. When the
version is chosen, move these lines under `## [x.y.z] - date` (see
`docs/releasing.md`).

### Added

- **`openplay cast --second-screen`**: "Second Screen" from the command line, to an OpenPlay receiver, from a Linux computer or a Mac. The size of the extra screen is the automatic one. Tried from one Mac to one Android tablet on 31 December 2026; never from Linux.

- **"Second Screen" from a Mac (EXPERIMENTAL; cast from one Mac to one Android tablet, not from the sender window by a person, never to a desktop receiver).** On a Mac the "Second Screen" box under "More options" can now be ticked for an OpenPlay receiver. For the time of the cast, macOS gets an extra, empty display called "OpenPlay Second Screen" of the size picked under "Size of the extra screen" (1920 x 1080 for "Automatic"), 60 Hz, and only that display is sent, with the mouse pointer. The display is removed when the cast is stopped, ends or fails, and macOS removes it with the app if the app is closed or crashes (not tested by crashing it). It is made with a part of macOS that Apple does not document, so it may stop working after a macOS update; a Mac that cannot make it says "This Mac cannot make an extra screen." and nothing is cast. On 31 December 2026 one Mac (macOS 26.7.3) cast its extra display to one Android tablet (Lenovo TB-X304L), from the command line (`openplay cast --second-screen`) and from a test program with a window: the tablet's log counted 1280x720 pictures at 16 to 31 a second, and a screenshot of the tablet showed the extra desktop with a Finder window that had been moved onto it. The sender window itself was not used for it by a person after the fix, the delay was not measured and no log or photo is kept (the first try, from the sender window, showed nothing: see "Fixed"). On that Mac "Automatic" gave a display of 1280 x 720, not the 1920 x 1080 asked for; why is not known. With a size picked by hand the picture is sent at that size also in the "Save data" quality. Linux is as before; on Windows the box stays greyed out, and now says "Works from a Linux computer or a Mac so far."
- **"Print Inbox", as a library only (built and tested in one process; never tried with a real iPhone or Android phone, never built on Linux or Windows; no app uses it yet, so there is nothing to switch on).** A new crate, `openplay-ipp`, lets a computer appear as a printer on the local network, so that the Print menu of a phone can send it a page as a PDF or a JPEG. The page waits in a private folder and the program that uses the crate is handed one question with the sender's address, the kind, the size and "Name chosen by the sender: ..."; only an answer of accept saves the file, never over another one, and no timer answers. One job at a time, 64 MiB at most, 16 connections and 4 from one sender, and a sender that is refused has to wait before it can ask again. The connection is plain HTTP on the local network, not encrypted. It is not known yet whether an iPhone lists the printer at all: the example `ipp_probe` is there to find that out.
- **A simpler window for sharing (built; pictures looked at on one Mac, no cast made with it; never opened on Linux or Windows, nor tried by a beginner).** The PC app first asks "What do you want to do?" and later opens on the page used last. The Share page is a list and one button; "+ Add by address" and "Reach ID..." are now "Not listed?", and quality, Sound Only, Second Screen, the time limit, crop and sending files without a cast are under "More options", each with a line that says what it does or why it cannot be used. Nothing was taken away. A program's question (Quick Send from other programs) is still over every page, and its switch is in Settings. The qualities are now called Automatic, Smooth, Balanced, Sharp and Save data (before: My config, Low latency, Balanced, Sharp, Light); their figures, the config file and the command line did not change.
- **Every problem says what happened and what to do next.** The technical text is under "Details" (without whole fingerprints or the home folder's name) and in the log. A device that answers with another certificate than the screen that was found is now told as one that could not prove itself, and no longer as one that did not answer.
- **Text size (Normal, Large, Extra large) in Settings, a Help page, and a window that grows on a large screen.** Tab now passes greyed out buttons, which used to send it back to the top, and the page scrolls to what it reached.
- **"Pick Up" between the desktop apps (built and tested in one process; never between two running apps, and no link opened by a real browser yet).** During an OpenPlay cast, press "Pick Up" on the cast's card. The person at the receiver is asked "Send web links to and from this device?". After Allow, either side can type or paste one web link and send it. The other side shows the full host and the whole link, and nothing opens until somebody there presses **Open**; the buttons do nothing for the first moment. Only `http` and `https` links are taken, one waits at a time, and links with a user name, hidden characters or line breaks are refused before anything is shown. Pick Up is for one cast, is not offered when only files are sent, and is refused by a receiver in room mode. Three links dismissed in a row stop it for that cast. In the PC app, a link cannot be opened or sent while another device controls the computer.
- **Android: sending a web link from the phone with "Pick Up" (built and unit tested; never run on an emulator or a phone, and never with the desktop apps).** While a computer casts to the phone and you have allowed links, type or paste one and press "Send link". While the phone shares its screen, press "Pick Up", wait for Allow on the computer, then send links and receive them the same way. Nothing is read from the clipboard unless you paste, and nothing is sent without the press. Links the phone receives now follow the computer's rules: a host name over 253 characters is refused, three links dismissed in a row stop Pick Up, and the question also warns for one-word names and more kinds of local addresses. The board app receives links and does not send them.
- **Live captions on the Android receiver (built, never run with speech recognition; needs Android 13 or newer).** A "Turn captions on" button on the cast puts what the cast's sound says over the picture, using only Android's on-device speech recogniser, never the microphone. Off at every start and for every cast, nothing is kept. Greyed out with the reason on an older Android, on a device without on-device recognition, and while OpenPlay has the microphone permission (the phone app gets it for "Share phone sound"). On an Android 8.1 emulator the sound could be tapped and the button showed greyed out; no captions have been seen on any device.

- **A library for receiving files from Apple devices over AirDrop (built; tested in one process only, never tried with an Apple device, and no OpenPlay app uses it yet).** The new crate `openplay-airdrop` is the receiving side in the open "Everyone" mode only. Nothing is saved until a person accepts the offer, no timer accepts, and every size and count a sender controls has a limit. An iPhone looks for receivers only over Apple's own radio link, which OpenPlay does not provide off macOS, so whether an iPhone lists it at all is unknown. A probe to try by hand: `cargo run -p openplay-airdrop --example airdrop_probe`.

- **"Quick Send" without a cast (built; tried by hand on one Mac and between a Mac and a Linux laptop, never on Windows).** For an OpenPlay receiver you are not casting to, the sender now has "Send files..." and "Send a folder..." under "Quick Send". You choose the files first; then the receiver asks "Allow this device to connect to send files?", followed by the same code as for a cast (a remembered device skips the code, never Allow), and then the two file questions it already asked during a cast. Nothing from the screen and no sound is sent, and the receiver ends such a connection if it tries to send either. The connection is shown on the receiver as a card with Disconnect, and the sender closes it when the files are sent or are not going to be. An older receiver, and the Android app for now, answers that it cannot take files without a cast and shows no prompt. Not through a relay (Reach).

- **"Quick Send" from other programs on the same computer (built; tested in one process only, never with a real helper program, never run on Windows).** The PC app has a new switch in Settings, off by default: "Let programs on this computer ask to send files". A program you give the token to can then see the names of the OpenPlay receivers on your network and ask to send files to one. OpenPlay shows who gets which files and sends nothing until you press Send; there is no "always", no key that says yes, and no timer. The receiver asks its own user as before. The program never learns an address, and OpenPlay never opens a file the program names: it takes the bytes, and deletes its copies when the send is over. A program that runs as you, or an administrator, cannot be kept out this way. See `docs/local-send.md`.

- **A plugin for the Windows app NekoDrop (built; tested in one process only, never run under NekoDrop, never run on Windows by a person, not published).** `tools/openplay-nekodrop-plugin` is the first program for "Quick Send from other programs": NekoDrop runs it, the OpenPlay receivers on your network show up there as devices, and a file you have in NekoDrop can be passed on to one. OpenPlay still asks you before each send, and the receiver asks its own user. The token is a secret setting of the plugin in NekoDrop. It uses none of NekoDrop's code. See `tools/openplay-nekodrop-plugin/README.md`.

- **Quick Send can send files compressed (built; tested in one process only, never between two machines).** Off by default: turn on "Compress files while sending" in the sender. It is used only when the receiver can unpack it; with an older app on either end the files go as before. Nothing about its speed has been measured, and the Android app does not have it.

- **"Share computer sound" from a Windows computer (built, never run on Windows).** The sender captures what the default output plays through WASAPI loopback (`wasapi2src`, else `wasapisrc`), not the microphone. A test in the Windows CI job checks that the element exists and takes the setting; no cast with sound from Windows has been made.

- **The sender keeps a Mac or a Windows computer awake while it casts**, as it already did on Linux. On macOS it runs the system's `caffeinate` for as long as a cast runs: seen on one Mac during a cast to a tablet, where the display and idle-sleep holds were listed by `pmset` and were gone after the cast and after the app was killed. On Windows it uses `SetThreadExecutionState`: a test in the Windows CI job makes the call, nobody has watched a Windows screen stay on.

- **An OpenPlay icon in the macOS menu bar and the Windows task bar (built; tried by script on one Mac, never run on Windows).** It has the same menu as the Linux tray icon: the screens found, Stop casting, Receive on or off, Disconnect, Mute, quality, Settings and Quit. Closing the window now hides it while the icon is there; **Quit** in the menu ends the app. The icon never accepts a cast for you: a request only opens the window with the prompt.

- **macOS: "Send files..." and "Send a folder..." during a cast**, as on Linux
  and Windows. Until now files could only be dropped on the window there. The
  buttons open the Mac's own "choose" window. Built and unit tested; the window
  itself has not been opened by hand yet.

- **Touch control of a Mac and of a Windows computer** (#199; on one Mac on 29 December
  2026 a tablet's swipes moved the pointer; a click, a key, a drag and
  scrolling were not tried; nothing has been played on Windows). A phone
  that shares its screen to a computer running macOS or Windows is no longer
  answered "The computer cannot do this" when it asks to control it. The same
  question, "Let this device control this computer?", is asked first, nothing
  is granted until a person answers, and the "being controlled" bar with Stop
  and every limit of the Linux version apply: which keys and buttons, how
  fast, everything let go at Stop or at the end of the cast. The pointer is
  kept on the main screen. On a Mac, OpenPlay must first be allowed by hand
  in System Settings, Privacy & Security, Accessibility; OpenPlay never opens
  that dialog itself and changes no setting, and until it is allowed the
  request is still refused, with a note in the window and one line in the log
  saying where to allow it. Three more key combinations are never played on
  a Mac: lock the screen, log out and Force Quit. On Windows, a window of a
  program run as administrator cannot be controlled. The Windows part has
  never been run on a Windows computer: it is compiled and its pointer and
  key tables are tested by CI only. On the Mac only moving the pointer has
  been tried.

- **Notice Sync on a Mac and on Windows** (#198; built, never tried with a
  phone): a computer running macOS or Windows no longer refuses to show a
  phone's notifications during a cast. The same question is asked first and the
  "Show this phone's notices" switch still starts off. On a Mac a notice is
  listed under "Script Editor" and cannot be taken down again from OpenPlay:
  turning the switch off or ending the cast stops new ones only. On Windows a
  notice is taken down as on Linux. The Mac part was run once on one Mac with
  test texts (the system took them without an error; nobody looked at the
  banners). The Windows part has never been run on Windows by a person.

### Changed

- **After a Deny or a wrong code, the sender now says how long to wait (built and unit tested; not yet tried between two machines).** A screen that refused a device makes it wait before it may ask again: 10 seconds at first, up to 2 minutes. A try during the wait used to get only "That screen is busy, or it makes you wait after a refused try." Now the screen tells the waiting device how many seconds are left, and the sender shows, for example, "Living Room asks you to wait 40 seconds after a refused try. Then share again." The number is from the moment of the try and does not count down in the window. The command line, Quick Send and the Android app say the same. The wait itself did not change, a try during it still brings up no question on the screen, and the screen's log now has a line for each such try. With an older OpenPlay on either side the older words are shown.
- **For contributors: pull requests now go straight into `master`.** There is one long-lived branch. The `dev` and `testing` branches, the promotion scripts and the "Promotion path" check are no longer used. Releases are still cut from `master`.

### Fixed

- **Plainer messages, found in two test runs on 31 December 2026 (a Mac with a Linux laptop, and a Mac with an Android tablet). Each has a test; none was tried again between two machines.**
  - Quick Send: a file whose name cannot be sent is now named, with the reason for that name (for example "it has a backslash (\\) in it" or "it has a line break in it"), and the message says that nothing was sent. One such name still stops the whole send. A choice that holds only links says "(links and special files are skipped)".
  - A receiver that closes the connection at once (it does so when it has too many connections from one computer) is no longer told as "Could not reach the receiver on any advertised address". The sender says "The receiver closed the connection before it began. It may be handling too many connections from this computer; wait a few seconds and try again." The limit itself did not change.
  - A receiver added by address that does not answer: "Could not reach 192.168.1.20:7290. Check the address and port, that OpenPlay is open on the other computer, and that its firewall lets this port in."
  - "Waiting for Allow to be pressed on the receiver..." is shown only once the receiver has been quiet for a moment (0.2 s), so a refusal that needs no person is no longer printed after it.
  - When somebody ends the cast at the receiver, the sender says "The receiver ended the cast" (in the window: "It was closed on that screen") in place of "Casting ended". The log line about the data connection that follows such an end is no longer an error.
  - A receiver that cannot take files without a cast: "Cast to it first and send them during the cast, or update OpenPlay there if it is a computer".
  - `openplay cast`: a cast that does not start says why once, on stderr (it was printed three times); log lines have colour codes only in a terminal and never with `NO_COLOR` set (this also holds for the windows' logs); `--to 192.168.1.11:99999` says that the port is not valid (1 to 65535).
  - Logs: a refused request for files is no longer logged as a refused cast, a cast that reached its time limit is no longer logged as stopped by the user, and the receiver logs a file transfer that was declined, cancelled or interrupted (never a file name).
  - A second receiver started on a port that is in use no longer shows up on the network for a moment: the port is taken before the receiver is advertised.

- **Second Screen from a Mac showed nothing when started from the window.** The sender stayed at "Connecting" for ever with no message, and the other screen stayed empty. Cause: GStreamer's screen source for macOS gets no picture of a display that was added after a program with a window started, and reports no error; from the command line it did get pictures, which is why the tests of the first version passed. The extra display's pictures are now taken another way (`CGDisplayStream`), the same from the window and from the command line. Seen on one Mac with one Android tablet on 31 December 2026: before, no picture and no offer in a program with a window; after, 1280 x 720 pictures at 16 to 31 a second on the tablet. Not tried again from the sender window by a person.
- **A cast whose screen gives no picture now says so.** After 10 seconds without a first picture the card says "This computer gives no picture of its screen yet. You can wait, or stop and try again." and the log has a warning. Before, such a cast waited in silence. Nothing is given up: the cast goes on waiting, and Stop ends it (a test now holds that).
- **A green picture on a computer that receives a cast from a Mac (tried between one Mac and one Linux laptop on 31 December 2026; see the limits below).** Three things were wrong together. A desktop receiver does not say how big its screen is, so the Mac sent its whole Retina screen, 3420 x 2224, four times the pixels of a 1080p picture; packets of it were lost on the Wi-Fi in every cast. And when a packet was lost for good, the receiver went on decoding pictures built on the missing one, which a hardware decoder paints green or smeared. Now a receiver that does not say its screen gets a picture of at most 1920 x 1080 (the shape is kept, nothing is enlarged, and a smaller "Light" quality still applies), and after a lost packet the receiver keeps the last good picture on the screen and asks for a new full picture every half second until one arrives whole. Nothing to set. Not done: the size is not yet made smaller again when packets keep getting lost at the lowest bitrate, and a desktop receiver still does not tell its real screen size. A new switch for testers, `OPENPLAY_DUMP_FRAME=<file>` on the receiver, logs and writes what was really decoded.
- **A warning in the log of every cast** ("candidate must start with ...") is gone. It was the empty line that ends the list of network addresses, never a real address.

- **Live captions lost the start of a long sentence** (part of #117; captions
  are still in no release build). When five seconds of speech filled more than
  the two lines of the caption band, only the last two lines were ever shown.
  The first two lines now go up at once and the rest follows up to two seconds
  later. Tried on one Mac with two clips of a synthetic voice: no real cast and
  no person speaking.

- **Security: a device that says it is an AirPlay screen could use up the computer's memory when you chose it.** The first thing the sender asks such a device for is a description of itself, before any pairing. A description of a few hundred bytes could be written so that reading it built gigabytes of data (the same small part named again and again, some levels deep). The sender now checks the description before reading it: at most 64 KiB, no part used twice, at most 8 levels and 4096 parts; one in the text (XML) format may hold at most 256 lists. A description that fails the check is treated like an empty one, as an unreadable one already was. Unit tested with such a description; not tried against a real AirPlay device, whose own description is far below these limits (the one on record was 1157 bytes).

- **Ending a cast could crash or hang OpenPlay while an ability was in use** (#228; found and tested in one process on one Mac and one Linux laptop, not yet run on Windows, where the crash was first seen). Three faults in GStreamer 1.28 are avoided: a rare crash when a cast with open channels (Quick Send, Shared Clipboard, touch control) ends; a rarer one when one cast ends as another starts; and, seen only on the Mac, a stop in the middle of a file that never finished and filled the memory.
- **"Send clipboard" pressed while the window is hidden (macOS)** (#240): the
  text was asked for in a way that needs two more drawn frames, and macOS draws
  a hidden window only every few seconds, so OpenPlay gave up first. A press
  through a screen reader or switch control often meets this. On macOS and
  Windows the clipboard is now read at the moment of the press. Found with a
  small test program on one Mac (the text came after 4.9 s, the limit is 2 s);
  the fix has unit tests and was not tried on Windows.

- **The receiver now says when it turned a sender away for having a different OpenPlay version** (#229; unit tested, the note itself has not been looked at on a screen). Until now only the sender's window said why, and the receiver stayed on "Ready to cast". For one minute its waiting page now shows "A device with a different OpenPlay version tried to connect. Update OpenPlay on both devices." The text is fixed: nothing the sender chose is shown, since this happens before Allow.

- **macOS: the "choose files" window of Quick Send no longer opens behind OpenPlay.** "Send files..." and "Send a folder..." showed it through a helper program, which is not the app in front: on one Mac on 29 December 2026 it did not come forward and could be hidden by the OpenPlay window. OpenPlay now shows the window itself (`NSOpenPanel`), so it is in front when OpenPlay is. Tried on one Mac on 29 December 2026: "Send files..." opened the window in front of OpenPlay, and a file chosen in it was offered to an Android tablet. "Send a folder..." was not tried. Linux and Windows are unchanged.

- **Shared Clipboard on a Mac: text from the other device no longer waits for the OpenPlay window (#239).** On macOS the text is put on the clipboard as soon as it arrives, also while another app is in front or the window is on another desktop. Before, it waited until the OpenPlay window had focus and was dropped after 60 seconds. Tried between a Mac and an Android tablet on 29 December 2026. Linux and Windows still wait for focus: Wayland ignores a write from a window without focus, and Windows is not tried.

- **A Mac no longer offers two options that could not work.** "Share computer sound" was offered on macOS and the cast then failed, because nothing there can capture the computer's sound yet: the box is greyed out and says so, and the keyboard shortcut and the status icon cannot switch it on. "Choose another screen or window" is shown on Linux only, where the desktop asks what to share; on macOS and Windows it did nothing. Seen in the window on one Mac.

- **A cast by name no longer fails now and then for a receiver that is there.** A receiver's link-local addresses and its usable address can arrive in separate packets; when the second was lost, the record was dropped as "invalid" and never completed. The browser now asks for the address itself (at most 16 lookups at a time), logs an incomplete record at debug level only, and `openplay cast --to <name>` looks for up to 10 seconds. What is accepted did not change: a usable address and a valid fingerprint are both still needed. Seen from one Linux laptop with one Mac: listed in 14 of 14 runs with the fix, missed in 1 of 10 before.

## [0.3.0-beta] - 2026-12-27

### Added
- **Android: "Receive from Apple devices"** (both builds, off until the page is
  opened): an iPhone, iPad or Mac mirrors its screen to the phone, tablet or
  board with OpenPlay's own AirPlay receiver (Rust), behind Allow and a 4-digit
  code. Picture only, no sound. Tried once, on one tablet with one Apple device
  (25 December 2026): it connected and the picture was "a bit smooth".
- **`openplay cast --max-height <n>`**: scales the picture down to that height
  from the command line, as the "Light" quality does in the window (720).
- **The picture fits the receiver's screen.** An Android receiver now tells the
  computer how many pixels its screen has. A cast is scaled down to fit it (never
  up), and a Second Screen with the size on "Automatic" (it was "Desktop's
  choice") is made exactly that big, so one pixel sent is one pixel shown.
  Screens taller than 1200 lines get half their size, to keep up.
- **Android receiver: the bitrate follows the network**, as the desktop receiver
  already did: the app asks for less when packets are lost and for more when
  the network is clean again.

### Fixed
- **Windows: smaller faults found by installing the beta** (28 December 2026, one
  Windows 10 PC). Starting an app from the Start menu no longer leaves a black
  console window behind it. "Send files..." and "Send a folder..." are there
  during a cast, as on Linux. "Pause notifications while casting" is greyed out,
  as Windows has no support for it yet. On every system, the delete key of the
  code pad is no longer an empty box, and the receivers in the list can be picked
  with Tab and Enter and are named to screen readers.
- **Android, receiving from Apple devices:** the last picture of the iPhone, iPad
  or Mac no longer stays on screen after mirroring ends, and the picture gets the
  whole screen, without Android's bars.
- **The Android app on 32-bit ARM tablets and boards could not pair:** its APK
  had no pairing library for them. It has one now (built, not yet tried on such
  a device), and the APK no longer installs on x86-only devices, where it never
  could pair.
- **A phone or tablet sharing its screen lost its sharpness and never got it
  back.** On Wi-Fi that always loses a few packets the receiver asked for less
  and less, from 5100 to 854 kbit/s in two and a half minutes in one cast. Loss
  that cutting does not cure is now repaired instead, and the Android sender
  starts at a good quality and not near 300 kbit/s. Two bursts of loss while the
  screen is still no longer take the picture to a tenth of its quality.
- **"Use as webcam" lets you pick the front or the back camera**, also while it
  is on.
- **"Use as webcam" never appeared in camera apps on GNOME, and needed a kernel
  driver loaded as root.** OpenPlay now offers the camera to the desktop itself
  (PipeWire), only while the phone streams: no driver, no password, and nothing
  left behind for other programs to open. An app that reads only `/dev/video`
  devices does not see it.
- **Android devices never found a receiver on a Mac.** A Mac's name ends in
  ".local", and a dot in the name broke its announcement on the network; the
  desktop apps coped, Android and macOS ignored it. Any name with a dot had this.
- **An Android device offered itself in its own Share screen list.** Sharing to
  it made it ask itself for permission and refuse every other sender as busy.
- **The Android pages were slow and plain.** They share one dark look now, use
  the width of a tablet, change only what changed instead of being rebuilt on
  every update, and the notification app list loads in the background. During a
  cast the bars go away by themselves after 5 seconds; a tap brings them back.
- **Casts to a device on uneven Wi-Fi lost their sharpness for nothing.** The
  quality was cut again and again for delay that cutting did not cure, down to
  500 kbit/s in two minutes. After three cuts that change nothing it now goes
  back up, and only lost packets lower it. Large pictures are also sent spread
  over some milliseconds, not in one burst that weak Wi-Fi drops part of.
- **Casts from Linux to an Android device lagged when little moved on the
  screen.** GNOME sends a frame only when something changes, so about 6 frames a
  second went out, in bursts, and the device showed most of them late or not at
  all. OpenPlay now sends the latest picture at an even rate, changed or not.
- **Second Screen with "Desktop's choice" (the default size) made a screen of
  2 x 2 pixels on GNOME**, so the receiver stayed on "Connecting" and never
  showed a picture. OpenPlay now asks for 1280 x 720 when no size is picked.
- **Android receiver, a cast from a Mac:** the cast ended a second after the
  code was accepted. The Mac's encoder names its H.264 as plain Baseline, which
  the Android video library does not list, so it refused the picture; the app
  now reads plain Baseline as Constrained Baseline. Tried on 25 December 2026
  from one Mac to one tablet (Lenovo TB-X304L, Android 8.1): a picture at 14 to
  20 frames a second with the size limited to 720 lines, 2 Mbit/s and 20 frames
  a second. If the picture lags on weak Wi-Fi, use the "Light" quality, or
  `--max-height 720`.
- **Receiving from Apple devices (the Rust receiver):** the Allow prompt and the
  code no longer vanish the moment they appear. A real Apple device closes its
  first connection as soon as it has asked for a code; the receiver took that
  as the end of the attempt.
- **Data channels (Quick Send, Clipboard)**: a channel the other device opened and that was closed at once (refused, or "Stop files from this device" pressed as it arrived) could stay half-closed for the rest of the connection, so the next channel of that kind never arrived; OpenPlay now waits for GStreamer's acknowledgement of the channel before closing it. Tested on one computer only.
- **Quick Send** (#96): a transfer of several files no longer fails with "the
  sender went quiet" when the disk is slow to save one file (the time spent
  saving is not the sender's silence); "Stop files from this device" now stays
  stopped for the rest of the session instead of letting the sender ask again at
  once; a very long file name is cut short on the Accept page so the buttons stay
  on screen.
- **Quick Send** (#96, built and tested on one computer, never between two): the receiver removes half-received files that OpenPlay itself left when it was closed mid-transfer (only its own, only ones older than 10 minutes); the sender's Cancel now stops it reading the files; the sender refuses too many files, too many bytes or too deep a folder before reading any of them; and a file swapped for a link or another file after it was chosen is not sent.

### Added
- **Touch control, Camera Link and Notice Sync on the computer** (#199, #191, #198; the webcam was tried on GNOME with one tablet, a Lenovo TB-X304L with Android 8.1; touch control only briefly, and notices never, with a real device): the receiver asks a person before a phone may control it, be its webcam or show its notifications, for this cast only; touch control goes through the desktop's own remote-control permission and shows a "being controlled" bar with Stop; Camera Link offers the phone's camera to the desktop as "OpenPlay Camera" and shows "camera is on"; notices appear only after "Show this phone's notices" is turned on. Linux only.
- **Android app: Quick Send, Shared Clipboard and Pick Up from a computer** (#195, #196, #197; tried on the emulator with OpenPlay's Rust sender, never on a phone or between two machines): after Allow and the code, a computer casting to the phone can ask to send files (saved to Downloads/OpenPlay after Accept, each checked before it gets its name), share clipboards (text sent from the phone only when you press "Send clipboard") and send links (opened only when you press Open). One question at a time; a grant lasts for the cast, and a No stands for the rest of it.
- **Live captions, Android core and a clearer band (built, not in any release, nothing on a phone):** a new `android/core-captions` module holds the rules for captions on the Android receiver with the phone's own on-device speech recognition (Android 13 or newer, the cast's sound only, never the microphone or a server), checked against the same test vectors as the desktop; the recogniser itself and the screen are not built yet. On the desktop the caption band now empties after 8 seconds without new words. Captions stay out of release builds until someone has seen them work on a real screen (`docs/live-captions-design.md`, "Release decision"). Refs #117 #194
- **Reach on Android** (#200, EXPERIMENTAL): the phone's receiver can now take a sender through a relay, with the same rules as the computer: Allow and the code every time, nothing remembered, a warning that the request came over the internet, and a growing wait after each refusal. The app now has the screens (the board build does not offer receiving through a relay, and Reach goes off when the receiving page is left): a Reach page with a switch that is off at every start, the one-shot ID on the waiting page, and "Reach ID..." on the phone's "Share screen" for one cast with no reconnect. A STUN server is used only if you type one, and only for this. Tested in one computer only (the real relay, the Rust sender and receiver, and an Android 8.1 emulator, with no picture sent); never between two networks, never on a phone.
- **Touch control, Camera Link and Notice Sync now have their messages on the wire (built and unit tested in Rust and Kotlin on one Mac; no app opens these channels yet, nothing tried between a phone and a computer).** Each runs on its own data channel (`input`, `camera`, `notices`) after the permission is given, with strict size and rate limits, and `fixtures/{input,camera,notices}/wire.json` make the Rust and Kotlin bytes match. A phone notification marked private is now sent only as the short public version the app made for a locked screen, or not at all. No protocol version change. Refs #191 #198 #199
- **Receiving from iPhone, iPad and Mac with OpenPlay's own receiver (beta; tested over loopback with a test device, never with an Apple device).** A second switch on the receiver's waiting page, off by default, beside UxPlay (which stays the default): the device's request shows OpenPlay's Allow prompt, then a 4-digit code; the picture is decoded in OpenPlay's own window; remembered devices skip the code but never Allow, and can be forgotten. Refs #98
- **Android: the app shows a cast (tried on one tablet, a Lenovo TB-X304L with Android 8.1, from Linux and from a Mac).** After Allow and the code, the phone and board apps now answer the computer's video offer and show the picture full screen, at its own shape with black bars rather than cropped, with "Casting from …" and an End button; turning the device keeps the cast going, and the cast is cleaned up when the computer stops, when End is tapped or when the connection is lost. The waiting page says which Second Screen size to pick on the computer for this screen (#189). The board build still cannot capture: it is shrunk so the screen-capture part of the video library is not in it, and the existing check reads the shrunk build. Tried on the Android emulator with a Rust test sender through the app's real secure connection and approval steps (`docs/evidence/android-video/`); the emulator decodes only a few frames a second, so it says nothing about a phone's speed. Refs #188, #189
- **Android: control the computer, use the phone as its webcam, and send notifications to it, during a screen share (phone build only; the webcam was tried on one tablet, a Lenovo TB-X304L with Android 8.1, control only briefly, notifications only on an emulator).** Each is asked of the person at the computer first, and its connection opens only after they allow it. Leaving the page stops control or the camera. The camera permission is asked only when you tap Start, and a red bar shows while the camera is on. Notifications go only from apps you chose (none at first); a private one goes only as its public version, a secret one never. Evidence in `docs/evidence/android-phone-abilities/`. Refs #199 #191 #198
- **Android: share the phone's screen, and optionally its sound, to a computer (phone build only; the screen was tried from one tablet, a Lenovo TB-X304L with Android 8.1, to Linux and to a Mac; the sound only on an emulator).** "Share screen" finds receivers on the network or takes an address. After Android's own capture dialog, the person at the computer presses Allow, the code shown there is typed on the phone, and the phone checks the computer's proof before it captures a single frame. The picture goes as H.264 from the phone's own encoder, at most 1280 pixels on the long side. "Share phone sound" is off by default (Android 10 and later): it sends what apps play, never the microphone; apps that refuse capture, and calls, stay silent. Stop is on the page and in the notification. The new `android/core-sender` module holds the sender's handshake and is tested against the real Rust receiver by `scripts/android-share-interop`; evidence in `docs/evidence/android-share/`. Every share asks for the code: remembering a computer is not built yet. Refs #190, #192
- **Android: Camera Link rules on the phone (plain Kotlin, unit tested on a desktop JVM; no camera, no app screen, nothing on a device).** The new `android/core-camera` module checks the stream the phone offers (H.264, size, frame rate, bit rate) with the computer's limits, opens the phone's camera only after the person at the computer pressed Allow, drops frames the computer would refuse (empty, too large, faster than it accepts) before sending, keeps only the newest 8 frames when the network is slow, and closes the camera on every way out (Stop on either side, the permission taken away, the session gone, no frames for 3 seconds, the camera failing). A Rust test writes the computer's rules and scripted sessions to `fixtures/camera/`, and the Kotlin test replays every step, so a change on either side fails. How the camera's pictures travel to the computer is not decided yet, and the computer's virtual camera has never received a frame. Refs #191
- **Android: presenter drawing's rules in Kotlin (built and unit tested on a desktop JVM; no drawing screen, nothing run on a phone or a touch board).** The new `android/core-drawing` module keeps the lines drawn over a cast as the computer's receiver does: five pens, undo of the last line on any sender, clear, the same limits, a finished line snapped to a clean line, arrow, box or ellipse, and lines that stay on the same spot of the picture when the view is resized, letterboxed or turned. Two fingers make no ink, and Draw does nothing without a sender. Drawing stays on the screen it was drawn on; nothing is sent or saved. A new Rust test writes the computer's answers to `fixtures/drawing/` and the Kotlin test replays them, so a change on either side fails. Refs #193
- **Android: Reach's client side in Kotlin (EXPERIMENTAL; built and tested on a desktop JVM against the real relay; no screen, nothing run on a phone, never between two networks).** The new `android/core-reach` module reads a typed Reach ID exactly as the computer does, parks at a relay as a receiver and uses an ID as a sender, over the relay's TLS with nothing but the JDK. A Rust test writes the ID, message and address rules to `fixtures/reach/`, and the Kotlin test replays them. `scripts/android-reach-interop` runs the real `openplay-relay` on one Mac: a Kotlin receiver parks and a Rust sender's session request reaches it, and a Rust receiver parks and a Kotlin sender's request reaches it, each side seeing the other's own certificate through the relay. An ID works once; Allow and the code are still asked each time, and nothing is remembered. Refs #200
- **Android: Pick Up's link check and link prompt in Kotlin (built and unit tested on a desktop JVM; no screen, nothing opens a link yet, nothing run on a phone).** `android/core-links` refuses a dangerous link (javascript:, data:, file:, intent:, a user name in the address, hidden or direction-changing characters, and more) before any prompt, and asks once per link. It accepts a narrower set of links than the computer does, never a wider one: a Rust test writes 210 links and the computer's answer to `fixtures/links/pickup.json`, and the Kotlin test checks every link it accepts gives the identical address, and names each link it refuses that the computer accepts (international names among them). Refs #197
- **Android: the phone's half of touch control, in Kotlin (built and unit tested on a desktop JVM; no app screen, no transport, nothing run on a phone or a computer).** New module `android/core-input`: trackpad mode turns touches on the picture into pointer motion, a left click, a long-press drag and two-finger scrolling, within the computer's limits. Stop, the computer revoking, and the link dropping all let go of anything held; after a drop nothing more is sent and the computer lets go by itself. The rules are the computer's: a Rust test writes them to `fixtures/input/` and the Kotlin test replays them, so a change on one side fails the other. Input events have no wire format yet, and the computer side (the RemoteDesktop portal) is not built. Refs #199
- **Android receiver: Allow and the 6-digit code, run against a Rust sender on a desktop JVM (built; no app, no screen, never run on Android).** A new `android/core-crypto` module calls the real Rust pairing code through the JNI library and keeps remembered senders in the same `paired-senders.json` file format as the Linux receiver (mode 0600). `ReceiverSession` in `android/core-net` connects the signaling server to the gate on one thread. `scripts/android-pairing-interop` shows, on one machine over loopback: Allow and the shown code let a Rust sender in, and the sender checks the receiver's proof; a wrong code is refused, and so is a second guess after a wrong one on the same Allow; a second sender gets busy; a remembered sender skips the code but still needs Allow. The gate's on-screen status no longer prints the code when written to a log. Refs #187
- **Android: the ability rules in Kotlin (built and unit tested on a desktop JVM; no app, nothing run on a phone).** New module `android/core-abilities`, the shared base for Quick Send, Shared Clipboard, Pick Up, Notice Sync and touch control on Android: the ten abilities and their names on the wire, per-device permissions (this session by default, "always" only for links and files and only for a remembered device), and the one permission question at a time, where an answer counts only for the question it answers and a second request gets Busy. The rules are the Rust ones: a Rust test writes them to `fixtures/abilities/` and the Kotlin test replays them, so a change on one side fails the other. The phone's own clipboard, notifications and input are interfaces only. Refs #195 #196 #197 #198 #199
- **Android core: Shared Clipboard and Quick Send on the data channels, in Kotlin (built and unit tested on a desktop JVM; no WebRTC, no app, nothing run on a phone).** New Gradle module `android/core-links`: the frames of the `clipboard` and `files` data channels, both ends of each (the clipboard rules, the Quick Send sender and receiver with the transfer rules, file name sanitising, and a folder sink that never overwrites), with every Rust limit enforced on the receiving side, driven through a `DataChannel` interface the app will implement over its WebRTC library. Clipboard text, file names and file bytes are never in a `toString`, an exception message or a log. The shared vectors in `fixtures/links/` are written by a new Rust test (`cargo test -p openplay-abilities --test links_fixtures`) and replayed by the Kotlin tests, including whole transfers between a Rust sender and receiver, so a change on either side fails. No wire change. Refs #195, #196
- **Android: Notice Sync rules on the phone (plain Kotlin, unit tested on a desktop JVM; no app, nothing on a device).** The new `android/core-notices` module cleans a phone notification with the same rules and limits as the computer, sends nothing for an app the person has not allowed (the list starts empty), never sends a notice the app marked secret, keeps the computer's rate limits, and passes on updates and dismissals. Shared test vectors in `fixtures/notices/` make a change on either side fail. There is no notification listener, settings screen or transport yet. Refs #198
- **Android app: phone and board APKs.** `android/app` builds two debug APKs, `phone` (`org.openplay`) and `board` (`org.openplay.board`, receive only). A check run by `gradle check` and by the new `Android app` CI job fails if the board build ever gains a capture permission, a foreground service, or MediaProjection or Share code. The app is in the build only where an Android SDK is found, so the Kotlin core still builds without one. Also fixed in `core-net`: it read its certificate with `Files.readString`, which Android does not have, so loading a saved identity would have crashed on a device. Refs #184
- **Shared Clipboard: Stop is there from Allow, text with a line break is shown, and the internet is mentioned (built and unit tested, not tried on a real desktop).** The receiver shows the permission, with Stop, as soon as Allow is pressed and not only when the sender opens its channel. Text from the other device that contains a line break (what a terminal runs when pasted) now shows its first line and a warning; single-line text is still not shown, as it may be a password. When a cast comes through the relay, the receiver's question and the sender's clipboard line say that clipboard text crosses the internet. Refs #97
- **Shared Clipboard no longer loses text on Wayland or overwrites a newer copy (built and unit tested, not tried on a real desktop).** Text from the other device is put on the clipboard only while the window has focus, so the notice "was put on the clipboard" is true. Text that waited more than 60 seconds is dropped with a sentence instead, because it would replace something copied since. Refs #97
- **Reach through a relay (EXPERIMENTAL, off by default; built, never tried between two networks):** cast to a screen on another network without a VPN. You run a small server yourself, `openplay-relay`; the receiver shows a short Reach ID, and the sender types it under "Reach ID...". An ID works for one cast and 15 minutes. The relay passes on the usual encrypted connection and cannot read it. The Allow prompt says that the request came through a relay, and the 6-digit code is needed every time. The video does not go through the relay: if the two computers find no direct way, the cast ends and points to the VPN way. No relay and no STUN server is built in, and a cast on your own network never contacts one. Tested only inside one computer. Refs #99
- **iPhone and Mac receiving: the PIN now really stops a device that does not know it.** UxPlay 1.73.7 served `SETUP`, `RECORD`, `/fp-setup` and the other session requests to any connection, PIN or not, and crashed on pairing steps sent out of order. The new `patches/uxplay/0003-openplay-require-pairing.patch` refuses (470) everything but the PIN pairing steps on a connection which has not paired, never serves legacy `/pair-setup`, and fixes the crashes; patch 0002 now moves the event pipe to a close-on-exec descriptor. Shown with a crafted local client against the real UxPlay binary (11 session requests answered 200 and 4 crashes before; 21 of 21 checks passed after), not with an Apple device. Switching receiving off and on no longer resets the wrong-code count or its wait; the code file is removed once UxPlay confirms the code, and leftover code files are cleaned up at start; UxPlay is also looked for in `/usr/lib/openplay/uxplay`, where the .deb puts it. The .deb now says its UxPlay is modified and ships the patches. After a security review, 0003 also refuses to run without `-reg` and trusts at pair-verify only keys paired in the same run (a self-made key used to get through), and an unpaired client can no longer keep every other device out with a `409` by holding a connection open (shown with a crafted client: before, `SETUP` `200` after a fresh key's pair-verify, and `409` for a second device; after, `470` and `200`). Pair-setup-pin step 1 no longer fails about 1 time in 128 (UxPlay's random salt or verifier with a leading zero byte), which counted as a wrong code and broke a real pairing as often. Refs #98
- **iPhone and Mac receiving: OpenPlay picks the PIN, shows it large, limits guessing, and no longer trusts UxPlay's output.** UxPlay's own code, a new one for each try, was refused twice by an iPhone (AirPlay/1005.13.1) on 22 Dec 2026, while a fixed code was accepted. OpenPlay now picks a code (0001 to 9999) for each run of UxPlay, passes it in a startup file only this user can read, and shows it only after UxPlay confirmed that exact code; otherwise UxPlay is stopped. Events (wrong code, paired, mirroring started or ended) come from a new patch, `patches/uxplay/0002-openplay-event-channel.patch`, which writes fixed tokens to a pipe only OpenPlay reads: UxPlay's stdout carries text a device chooses (request headers, the pairing user string, the device name), and a device could print fake lines into it, so it is no longer read at all, and no device name is shown. After 3 wrong codes UxPlay is stopped at once and started with a new code after 2, 4, 8, 16, 32, then 60 s ("Too many wrong codes. A new code in N s."); a restart because a device left keeps the count, and the wait shortens only after 30 minutes with no wrong code: at most 3 guesses a minute in the steady state. The code is shown in the middle of the screen while a device asks for it (it was the last line of the waiting page and a laptop screen cut it off), and counting goes on while an OpenPlay cast plays and on the PC app's Share page. Rebuild UxPlay with `scripts/build-uxplay`: an unpatched build is stopped after 10 s. Built and unit tested with a fake UxPlay; the patched UxPlay was only smoke-tested with no Apple device. Refs #98
- **Keyboard shortcuts you can change, an opening animation, an app icon in seven colours and a bigger tray menu (built and unit tested; not tried on a real screen, the tray not on a real Linux desktop).** One table of actions for the PC app, the sender and the receiver, kept in `config.toml` under `[shortcuts]`, with a Settings page to change, reset or reset all of them; a key already in use is refused and named, and a bad entry falls back to its default with a warning. F11, F, Esc and S work as before. No shortcut can allow, accept, remember a device or enter a code; while such a question is on screen Esc says no, Tab reaches the no button and Enter and Space press only that, and a locked room screen keeps its own keys. The settings page writes only what was changed, in one step, and shows keys set by an administrator as read only. The opening animation lasts under a second, runs behind a window that already works, ends on any key, click or touch, never takes the tap meant for a prompt, and is off with "Less motion" (`reduce_motion`); the desktop's own reduced-motion setting is not read. The icon colour (`icon_colour`, default "Indigo and amber", now also the installed icon) is used in the window, the animation, the window icon and the tray, and on Linux for the launcher through a file in `~/.local/share/icons` that is only written for a non-default colour and never replaces a file that is not OpenPlay's. The Linux tray adds Stop casting to each receiver and Stop all, Disconnect each sender, Mute, quality and computer sound for the next cast, pausing notifications, Settings and the shortcut list. A selected receiver now also says "Selected", and a button that is on has a wide light edge.
- **Colours and buttons that work with colour blindness.** Allow and Deny were green and red, which look almost the same to many people. Yes is now cyan and no is orange red, with a tick and a cross; start and stop have a triangle and a square. Text on buttons, small text and the edges of checkboxes are easier to see. A test simulates the three kinds of colour blindness and fails if two status colours look alike. Checked by simulation, not yet by people with colour blindness.
- **Shared Clipboard during a cast, on demand (#97, built and tested in one process, not tried between two machines).** "Share clipboard" on a live OpenPlay cast asks the receiver, where a person presses Allow for that cast only. After that each side sends its text only when its own "Send clipboard" button is pressed, and either side can press Stop. Off by default, text only, control characters refused, nothing logged. "Text from X was put on the clipboard" stays until it was on screen in a focused window, and only one text is written to the clipboard per frame. The app and tray say "A device is waiting for an answer" only for a question the window would show. A board in room mode does not share its clipboard, because text would stay on it for the next guest. The question uses the same one slot as the other prompts: it never replaces one on screen, its buttons wait 0.8 seconds, and an answer names the question it was for. **Not built:** automatic sync on KDE, and seeing the mark a password manager puts on a copied password, so both "Send clipboard" buttons say that they send whatever is copied, passwords included. Refs #97
- **The Linux sender keeps the computer awake while it casts.** The desktop's idle lock stops screen capture, so a cast ended after a few minutes with nobody at the keyboard (seen on 18 Dec 2026 on Ubuntu 26.04 with GNOME, 5 minutes and 10 seconds into a cast to a Mac). The sender window and `openplay cast` now ask the desktop not to go idle from the first cast to the last, through `org.freedesktop.ScreenSaver`. Locking by hand still works and still stops the capture. Unit tested; a full cast with it has not been run yet, KDE has not been tried, and macOS and Windows are not covered. Refs #87
- **Receiver prompts can no longer be swapped under a tap (Quick Send fix, built and unit tested, not tried on two machines).** The cast prompt, the code, "send you files?" and "accept these files?" now share one place on screen: a visible question is never replaced by another, its buttons stay off for a moment when it appears, and an answer counts only for the question or offer it was given to. #96
- **Live captions, the speech provider (built behind the receiver feature `captions-whisper` and the app feature of the same name, off by default and in no release build; needs cmake and libclang to compile):** captions can now be switched on with a real engine (whisper tiny, on this computer only). Sound goes through a silence gate, 5 second windows every 4 seconds, repeated words are dropped, and captions switch off with "Captions need a faster computer" if the computer cannot keep up. With no model file the "Download model" step shows; after the download, switching captions off and on starts them. Tried only with test engines and, once on one Linux machine, a real model on one 11 second speech clip; no real cast, no real screen, no touch board. Refs #117
- **Live captions, slice 4 (built behind the Cargo features `download` and `captions-download`, off by default, dormant: no caption engine is wired to the app):** a "Download model" step for the speech model. The window shows "Captions need a speech model (78 MB, downloaded once from Hugging Face)" with a "Download model" button, a second "Download" click to confirm, a progress bar, Cancel and Retry; nothing downloads by itself or when captions are turned on. The file must be exactly the pinned size and SHA-256 or it is thrown away. Tested against a local test server; one real download of the 78 MB file was run once on one Linux machine and matched the pinned hash. Not tried on a real screen or touch board. Refs #117
- **Live captions, slice 3 (built behind the receiver feature `captions`, off by default, dormant: no speech engine exists):** a runner thread, a hub that keeps captions on one tile at a time and drops them with the tile, and a Captions toggle with a labelled text band, not offered in room mode. The app gives it no engine, so nothing shows. Tried only with a test engine, in-process tests and a one-machine sound loopback; no real recognition, no real cast and no touch board. Refs #117
- **Live captions, slice 2 (built, not wired to anything):** the receiver's audio chain now has a closed-by-default tap (`AudioControl::set_caption_tap`) which hands mono 16 kHz samples to a callback, taken before volume and mute, on its own leaky branch. Nothing calls it yet, there is no caption engine behind it and no window. Tried only in an in-process test on one machine. Refs #117
- **Android design note, both roles (docs only, nothing built):** `docs/android-receiver-design.md` now covers phones and tablets as receivers and senders, with smart boards as a receive-only build, the sender's consent, pinning and capture risks, and a new slice plan.
- **Firewall help for "Receive from iPhone or Mac" (Linux only, built, never tried on a real firewall):** when ufw or firewalld seems to be running, the receiver shows the exact commands for UxPlay's ports (TCP and UDP 47000 to 47002, from the private network of the default-route connection only; the ufw rule is tied to that connection) with a Copy button, an "Open the firewall for me" button that runs them through `pkexec` (the system password window) and an "Undo" button that is enabled only after Open worked in that run. Nothing runs unless a button is pressed, and "The commands ran" is not shown as proof that the phone can connect. Tested only with a fake runner: no real `pkexec`, `ufw` or `firewall-cmd` was run, and firewalld, other firewalls, IPv6 and desktops without a polkit agent were not tried. Refs #98
- **UxPlay now pairs with a PIN, and the receiver gives it fixed ports.** UxPlay 1.73.7 refused every PIN pairing ("client_proof_len 20 invalid": a length check wants 64 bytes, SHA-1 SRP gives 20). `scripts/build-uxplay` now builds a copy with `patches/uxplay/0001-accept-20-byte-srp-proof.patch`; `third_party/` is untouched. The receiver starts UxPlay with `-p 47000` (TCP and UDP 47000 to 47002) and shows a one-line firewall hint under the checkbox. A device on a firewalled machine needs those ports allowed from the home network, both protocols. Tried on 16 Dec 2026 with one iPhone, through the checkbox: PIN shown, the iPhone paired, mirrored, and audio and video played, a little laggy (the picture window reported dropped frames). One device, one run, one machine; Macs and other iPhones not tried. Refs #98
- **Receive from iPhone or Mac, opt-in (built, never tried with an Apple device):** the receiver (Linux only) can start the vendored UxPlay when "Receive from iPhone or Mac (AirPlay)" is ticked on the waiting page. It is off at every start and only drawn where a `uxplay` binary is found. UxPlay shows video in its own fullscreen window, not inside OpenPlay's. **This is not the Allow prompt:** UxPlay cannot ask a person per connection, so a new device types UxPlay's 4-digit PIN, which OpenPlay shows on the receiver screen, and the PIN is asked again only for a device not registered during this run; that this is enforced has not been shown with an Apple device. OpenPlay's own Allow and 6-digit code are unchanged and do not apply to Apple devices. Findings and limits in `docs/uxplay-wiring.md`. Refs #98
- **Remote View window, view only** (`openplay view [host:port]`, and a "Remote view" tab in the PC app; slice 2 of #113). It shows another computer's VNC screen with a banner "Viewing <host> (view only)" and a Disconnect button on every page while connected. Nothing connects until you press Connect; a VNC password is sent only if you tick "Use a VNC password" (weak, not encrypted), and a server that needs no password is refused unless you tick "Allow a computer with no password". It sends no key, mouse or clipboard: controlling the other computer is not built. Tested against a scripted server only; **never tried against a real VNC server or on a touch screen.** Refs #113
- **Live captions, core only (built, not wired, no real recognition):** a new `openplay-captions` crate with the engine interface and a test engine, a check that a captions model file is exactly the pinned file (size and SHA-256) before it can be loaded, a cleaner for caption text (hidden and direction-changing characters removed, length caps), a bounded audio queue that drops the oldest sound, and a watchdog for a recogniser that is too slow. No speech engine, no model download, no pipeline tap and no screen text exist yet, and neither app calls it. The model hashes are copied from the design note and were not recomputed from a real download. Refs #117
- **Touch screens, desktop apps (built, not tried on a touch screen):** the sender now switches to finger sized buttons, checkboxes and sliders from the first touch it sees and shows a number pad for the approval code (the code is still typed and sent as before); "Remove" on a receiver is a full size button; the receiver has a "Fill screen" button as the tap way to what a double tap does, and drawing makes no ink while two fingers are down. The Allow, Deny and code steps are unchanged.
- **Notice Sync, rules only** (`openplay-abilities::notice_sync`): the checks for showing a phone's notifications on the computer. It needs the Notices permission and a per-app allow list (nothing allowed by default), strips hidden and direction-changing characters, limits length and rate, keeps a bounded queue, and handles replace and dismiss. Refs #116

### Added
- **View-only VNC client core** (new crate `openplay-vnc`, slices 0 and 1 of the
  Remote View card #113, design in `docs/vnc-design.md`). It connects to a VNC
  server over any stream and decodes the screen into a picture. It sends no
  keys, mouse or clipboard, and refuses VNC password login unless the caller
  opts in. Built and tested against a scripted server inside the test suite;
  **not tried against a real VNC server.** The PC app's Remote View window uses it (see below).

- **Quick Send during a cast (#96):** send files from the computer to the
  receiver. A person there presses Allow, and then Accept for the files. Built
  and tested on one computer, never tried between two.

- Receivers you add by address are now remembered, so they are still in the list after the sender restarts, and each one has a "Remove" button. Only the name, address, port and protocol are saved: never a code or a fingerprint, so a remembered OpenPlay receiver still asks for Allow and then the 6-digit code. Built and unit-tested; not tried through a real restart on a desktop.

### Changed
- **The receiver's page is simpler (built and tested without a screen; looked at on one Mac, not tried by a beginner, on a touch board, on Linux or on Windows).** It shows this screen's name, "Ready" and three steps for the other device. The address and port are under "Not listed there?", and iPhone and Mac receiving, Reach, "Forget remembered devices", stats, settings and shortcuts are under "More". While Reach or iPhone receiving is on, its ID, code or state stays on the page. When something goes wrong the page says what happened and what to do next, with the technical reason under "Details". Text grows with the window, and in a small one only the answers of a question scroll, so that the name and every warning stay in sight. A locked room screen keeps its limits, and its PIN pad now lies over a question. Over the picture, "Disconnect" is now "Stop", and "Second screen" and stats are under "More"; "Send link" and "Stop Pick Up" stay with the cast, below Mute. What Allow, the code and every question ask for has not changed.
- **A release tag now builds every platform.** Pushing a `v*.*.*` tag first runs the checks on Linux (formatting, Clippy, the tests, the dependency audit and the Android core tests), then builds the Linux `.deb` and tarball, the macOS `.dmg`, the Windows installer, the Android phone and board APKs and the Flatpak in parallel, and attaches all of them with one `SHA256SUMS` to the draft release. The macOS and Windows files are unsigned; the APKs are signed only when the `ANDROID_KEYSTORE_*` secrets are set, and are otherwise debug builds named `-debug`. See `docs/releasing.md`.
- **Quick Send: a device that takes back its "send you files?" question three times in one cast is not asked about again in that cast.** Built and unit tested. #96
- **CI now builds and tests every crate on Windows**, with the same GStreamer
  version the Windows installer ships. Before, it only compiled the crates that
  need no GStreamer there, and ran no test.

## [0.2.0] - 2026-12-20

### Added
- **macOS `.dmg` build script and a manual dry-run workflow** (`packaging/build-dmg.sh`,
  `macos-dmg.yml`), with GStreamer bundled. Ad-hoc signed only, not
  notarised. The workflow has built it on a CI Mac and a smoke check passed;
  nobody has installed it on a clean Mac or seen a cast.
- **Release pipeline, rest of it:** a daily nightly build of `master` (kept 14 days
  as a workflow artifact, not a release), a Flatpak bundle workflow, and
  `scripts/release-notes` for draft notes. The Flatpak workflow has never run;
  nothing says the Flatpak works.
- **CI image, dev container, UxPlay build.** A Docker image with GStreamer
  and Rust preinstalled (`docker/ci/`, built by a new workflow, not used by CI
  yet), a `.devcontainer/` for contributors, a workflow that builds the bundled
  UxPlay and keeps the program as a download, and the `.deb` now includes UxPlay
  when it was built. Nothing in OpenPlay starts UxPlay yet, so it does nothing
  at run time.
- **Windows installer, dry run only.** An Inno Setup script, a build script and a manual-only workflow that bundle GStreamer. Never built, never installed on a real Windows machine, unsigned; a cast on Windows is not claimed.
- **Pick Up, first part.** The check that a link is safe to show, and the
  one-at-a-time prompt that opens it only after a person presses Allow. Nothing
  calls it yet: no transport and no window prompt, so you cannot use it.
- **Linux tray icon** with the screens found on the network, Stop casting,
  Receive on/off, Settings and Quit. Read back over D-Bus; not yet seen working
  by a person.
- **Second Screen on GNOME** (extend the desktop to an OpenPlay receiver).
  Capture of a virtual monitor and a sender option exist. Never cast for real.
- **Permissions model** (`openplay-abilities`): per-device grants, a session-only
  default, and the platform services with fakes for tests. Not called by either
  app yet.
- **Receivers over a VPN:** the receiver's waiting page shows its VPN address,
  and the sender labels a receiver reached that way ("via VPN").
- **Tidy drawings** on the smart-board receiver.
- **Command line:** `openplay list` and `openplay cast`.
- **Sound Only** to AirPlay speakers and TVs (Linux). Not tested on real AirPlay
  hardware.
- **Play a file on a DLNA TV** (`openplay-dlna`). Never tried on a real TV.
- **Room mode** and **presenter control with drawing** for boards. Unit-tested only.
- **Bitrate follows the network** (`BitrateHint`).
- Vendored **UxPlay** for receiving from iPhones and Macs. Built separately;
  nothing wires it into the receiver yet.
- **Agent and guardrail files** (`AGENTS.md`, agents, skills, `scripts/check-agents`).
- Release tooling: `scripts/release-check`, the Release workflow, this changelog.
- Process tooling: a CI check that fails a PR body with a missing or empty heading (`scripts/check-pr-body`), a Test report issue form, a proposed `CODEOWNERS`, `scripts/protect-branch` (prints by default), `scripts/verify-release`, and draft QA sheets in `docs/qa/`.

### Changed
- The README was rewritten with window screenshots and a Status table.
- The crates now live in folders by layer (`core`, `net`, `media`, `protocols`,
  `ui`, `apps`, `abilities`). Crate names did not change.
- Every change is checked for dependencies with known security problems or with
  licences we cannot use. The ones we accept are listed with reasons in
  `deny.toml`. SQLite, which had a known problem and which nothing used, is gone.

### Fixed
- **A Windows receiver refused every sender on an ordinary (IPv4) network**,
  whether picked by name or added by address. It now listens on IPv4 and IPv6.
- **A hardening pass** on the Allow prompt, the signalling server, pairing,
  capture and casting (#79).
- **A receiver advertised a Docker address** (`172.17.0.1`) to the network, so
  senders tried a bridge nobody could reach. Virtual interfaces are now left out.
- A cast dropped after two minutes, and a second cast never started.
- On Windows, a receiver that ended or refused a cast could close the connection
  before the sender had read why.
- A green picture instead of the screen, and dropped video packets.

### Known limits
- OpenPlay casting between two separate machines has **never been reported
  working**. See issue #55 and `docs/two-machine-test.md`.
- AirPlay video after pairing is not built (#66). Miracast has never been
  verified against a real sink.
- Capture is only exercised on Linux.
