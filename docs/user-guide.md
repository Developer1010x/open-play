# User guide

OpenPlay shows the screen of one device on another. It can also send sound,
files, web links and copied text. It needs no account.

To install it, see [install.md](install.md). When something goes wrong, see
[troubleshooting.md](troubleshooting.md).

## Contents

- [The apps](#the-apps)
- [Your first cast](#your-first-cast)
- [Ways to connect](#ways-to-connect)
  - [On the same network](#on-the-same-network)
  - [By address](#by-address)
  - [Over a VPN such as Tailscale](#over-a-vpn-such-as-tailscale)
  - [Reach](#reach)
  - [AirPlay screens](#airplay-screens)
  - [AirPlay speakers](#airplay-speakers)
  - [Miracast screens](#miracast-screens)
  - [Play a file on a TV (DLNA)](#play-a-file-on-a-tv-dlna)
  - [Receive from an iPhone, iPad or Mac](#receive-from-an-iphone-ipad-or-mac)
  - [Remote view](#remote-view)
- [What you can do](#what-you-can-do)
  - [Share the screen](#share-the-screen)
  - [Share one window, or part of the screen](#share-one-window-or-part-of-the-screen)
  - [Picture quality](#picture-quality)
  - [Share sound too](#share-sound-too)
  - [Sound Only](#sound-only)
  - [Second Screen](#second-screen)
  - [Several screens at once](#several-screens-at-once)
  - [Quick Send](#quick-send)
  - [Shared Clipboard](#shared-clipboard)
  - [Pick Up](#pick-up)
  - [Touch control](#touch-control)
  - [Notice Sync](#notice-sync)
  - [Camera Link](#camera-link)
  - [Drawing and presenter control](#drawing-and-presenter-control)
  - [Live captions](#live-captions)
  - [Stop by itself, and pause notifications](#stop-by-itself-and-pause-notifications)
- [The Android apps](#the-android-apps)
- [The command line](#the-command-line)
- [Staying safe](#staying-safe)
- [Settings, shortcuts and help](#settings-shortcuts-and-help)

## The apps

| App | For | What it does |
|---|---|---|
| **OpenPlay** (`openplay`) | A computer | Shares this screen, and shows other screens here |
| **OpenPlay Receiver** (`openplay-receiver`) | A smart board, a TV box, a meeting room | Only receives. It is ready as soon as it is open |
| `openplay-sender` | A computer that only shares | The Share page by itself. It has no menu entry of its own |
| Android phone app | A phone or tablet | Receives, and shares its screen |
| Android board app | An Android board or TV box | Only receives |

Two words are used in this guide. The device that **shares** sends its picture.
The device that **receives** shows it.

Some features are marked **experimental** or **not yet tried** on real devices.
You can use them, but expect surprises. Tell us what you find on the
[Issues page](https://github.com/Developer1010x/open-play/issues).

## Your first cast

You need two devices with OpenPlay on the same Wi-Fi or cable network.

**On the device that receives**

1. Open OpenPlay. At the first start it asks "What do you want to do?". Choose
   **Show another screen here**. Later, choose the **Receive** page.
2. Press **Start receiving**. The page says "Ready" and shows the name of this
   device. (OpenPlay Receiver and the Android apps are ready without this step.)

**On the device that shares**

3. Open OpenPlay and choose **Share this screen**, or the **Share** page.
4. Choose the other device by its name in the list. If it is not there, see
   [By address](#by-address).
5. Press the big **Share to** button with its name. On Linux, a window of your
   desktop then asks which screen or window to share. On a Mac, macOS asks for
   the Screen Recording permission the first time: switch it on for OpenPlay,
   close OpenPlay, open it again and share again.

**On the device that receives**

6. The question "Allow this device to cast?" appears with the name of the other
   device. Press **Allow** if you know it. **Deny** refuses it.
7. The first time, a 6-digit code appears.

**On the device that shares**

8. Type the code and press **Connect**. Your screen is now shown there.

To end it, press **Stop sharing** on the sharing device or **Stop** on the
receiving one.

If you tick **Remember this device (no code next time)** before you press Allow,
the code is skipped the next time. Allow is always asked.

A computer can be found by others only while receiving is on. **Stop receiving**
on the Receive page turns it off.

## Ways to connect

| Way | Use it when | You need |
|---|---|---|
| [Same network](#on-the-same-network) | Both devices are at home or in the office | OpenPlay on both |
| [By address](#by-address) | The other device is not in the list | OpenPlay on both |
| [VPN](#over-a-vpn-such-as-tailscale) | The devices are in two places | OpenPlay and the same VPN on both |
| [Reach](#reach) | Two places, no VPN (experimental) | OpenPlay on both, and a relay server of your own |
| [AirPlay screen](#airplay-screens) | A TV with AirPlay and no OpenPlay | Nothing on the TV |
| [AirPlay speaker](#airplay-speakers) | You want the sound only | Linux on the computer |
| [Miracast screen](#miracast-screens) | A TV or adapter with Miracast | Nothing on the TV |
| [DLNA](#play-a-file-on-a-tv-dlna) | You want to play one film or song on a TV | Nothing on the TV |
| [iPhone, iPad or Mac](#receive-from-an-iphone-ipad-or-mac) | An Apple device without OpenPlay should share | Nothing on the Apple device |
| [Remote view](#remote-view) | You want to look at a computer that runs VNC | A VNC server there |

### On the same network

Devices with OpenPlay on one network find each other. There is nothing to set up.
A guest Wi-Fi often blocks this, and so can a firewall: see
[the firewall](install.md#firewall).

### By address

1. On the receiving device, open **Not listed there?**. It shows an address and
   a port, such as "192.168.1.20, port 7290". On Android the address is on the
   main screen.
2. On the sharing device, press **Not listed?** under the list. Keep **On this
   network**.
3. Type the address in **Address**. **Name** is optional. If the port is not
   7290, open **More** and change **Port**.
4. Press **Add**, choose the new entry and share as usual.

The entry stays in the list after a restart. Choose it and press **Remove from
the list** to delete it.

### Over a VPN such as Tailscale

Use this when the two devices are on different networks. Put both on the same
VPN. Devices do not find each other over a VPN, so add the receiving one by
address:

1. On the receiving device, open **Not listed there?**. When it is on a VPN it
   also says "From another network: add ..." with its VPN address.
2. On the sharing device, press **Not listed?** and type that address.

The firewall of the receiving device must let OpenPlay in on the VPN; see
[the firewall](install.md#firewall).

New: one cast between two networks over Tailscale has been tried. It connected
and showed a picture, and dropped after about a minute. A long cast has not been
seen yet. More in [reach.md](reach.md).

### Reach

**Experimental, and never tried between two networks.** Reach connects two
devices over the internet without a VPN. It needs a relay: a small server that
you or a friend runs. OpenPlay has none of its own. The relay passes the set-up
messages, never the picture. Setting one up is in [reach.md](reach.md).

1. On the receiving device open **More** and press **Reach (EXPERIMENTAL):
   receive over the internet**. Read the notice. Type the **Relay address** and,
   for most home networks, a **STUN server**. Press **Turn Reach on**.
2. A Reach ID appears. Tell it to the other person, by phone for example. It
   works for one cast.
3. On the sharing device press **Not listed?**, then **On another network**. Type
   the **Reach ID**, the relay and the STUN server, and press **Share once**.
4. On the receiving device press **Allow**. Then type the code on the sharing
   device. Both are asked every time; nothing is remembered.

The relay and the STUN server can see your IP address. If the two devices find
no direct way to each other, the cast ends and says so. Use a VPN then.

### AirPlay screens

A TV or box with AirPlay appears in the list by itself. Choose it and press
**Share to**. No sound goes with the picture.

This works only with screens that ask for no pairing, so many of them will say
no. Apple TV of the 2nd and 3rd generation cannot be used. If the TV can run
OpenPlay, use that instead.

### AirPlay speakers

[Sound Only](#sound-only) plays the computer's sound on a speaker or TV with
AirPlay. It works from Linux. It has not been tried on a real speaker yet.

### Miracast screens

Switch on screen sharing at the TV or adapter. When it is in the list, choose it
and press **Share to**. No sound goes with the picture. On Linux, screens that
use Wi-Fi Direct can be listed too; that needs
[one more step](packaging.md#wi-fi-direct-needs-d-bus-permission). On a Mac and
on Windows only screens on the same network can be used.

This has not been confirmed on a real Miracast screen yet.

### Play a file on a TV (DLNA)

This plays one film, song or picture on a TV. Your screen is not shared.

1. A TV that can do this is at the end of the list on the Share page, with the
   line "TV: plays a video or music file". Press its name.
2. Drop the file on the window, or type where it is.
3. Press **Play a file…**. **Pause**, **Play** and **Stop** control it.

The TV must be able to play that kind of file. Not yet tried on a real TV.

### Receive from an iPhone, iPad or Mac

The Apple device uses its own Screen Mirroring, so it needs no app. This is off
at every start.

**On a computer**

1. On the waiting page, open **More** and tick **Receive from iPhone, iPad or Mac
   with OpenPlay's own receiver (beta)**.
2. On the Apple device open Control Centre, then Screen Mirroring, and choose the
   name of the computer.
3. Press **Allow** on the computer. Then type the 4-digit code it shows on the
   Apple device.

**On Android**

1. On the main screen press **Receive from Apple devices**.
2. Choose the device under Screen Mirroring as above, press **Allow**, and type
   the code.

On Android this has been tried with one Apple device on one tablet. It shows the
picture without sound. On a computer it has never been tried with an Apple
device.

On Linux there can be a second switch, **Receive from iPhone or Mac (AirPlay)**. It
uses a separate program, UxPlay, which you
[build yourself](install.md#airplay-receiving-uxplay). The switch is not shown
without it. It works differently: **Allow is not asked**, and anyone who can read
the code on the screen can connect. Tried with one iPhone. Only one of the two
switches can be on.

### Remote view

Remote view lets you look at the screen of another computer that runs a VNC
server. You can only look: no key and no mouse move is sent.

1. In the PC app open **More**, then **Remote view**.
2. Type the address, such as `192.168.1.20` or `desk.local:5901`.
3. If that computer has a VNC password, tick **Use a VNC password (weak: it is
   not encrypted)** and type it. If it has none, tick **Allow a computer with no
   password**.
4. Press **Connect**. **Disconnect** ends it.

VNC is not encrypted, so use it only on a network you trust. Not yet tried with a
real VNC server.

## What you can do

Most choices are under **More options** on the Share page. A choice that cannot
be used now is grey, and a line under it says why.

"OpenPlay only" below means that the receiving device must run OpenPlay.

### Share the screen

Shows your whole screen on the other device. It is built for Linux, a Mac, Windows
and the Android phone app. Linux has been tested most; a Mac and one Android
tablet have shared by hand; sharing a Windows screen has never been tried.

On Linux your choice of screen is remembered. To choose again, press **Choose
another screen or window** under More options. On a Mac and on Windows the main
screen is shared.

### Share one window, or part of the screen

- **One window (Linux):** choose a window and not a screen when your desktop
  asks what to share.
- **Part of the screen (OpenPlay only):** under More options open **Share only a
  part of it**. Type how many pixels to cut from **Left**, **Right**, **Top** and
  **Bottom**.

### Picture quality

Choose it under More options before you share.

| Quality | Use it for |
|---|---|
| **Automatic** | Most people. It uses the values in the [settings file](configuration.md#keys) |
| **Smooth** | Films and anything that moves a lot |
| **Balanced** | Slides and web pages |
| **Sharp** | Small text. Needs good Wi-Fi |
| **Save data** | Weak Wi-Fi or an old computer |

### Share sound too

Tick **Share sound too** on the Share page before you share. The computer's sound
then plays on the other device. It is what the computer plays, not the
microphone. It is off until you tick it.

OpenPlay only. From Linux it is built and tested on one computer. From Windows it is built but not yet tried.
From a Mac it is not possible yet.

On the receiving device, **Mute** and **Volume** are over the picture.

### Sound Only

Sends the computer's sound without its screen. Tick **Sound Only** under More
options, choose the device and share.

It works from Linux, to a device with OpenPlay or an AirPlay speaker or TV. It
has not been tried between two devices yet.

### Second Screen

The other device becomes an extra screen of your computer. You can move windows
onto it.

1. Under More options tick **Second Screen**.
2. Choose **Size of the extra screen**. The size of the other screen gives the
   sharpest picture. **Automatic** is fine to start with.
3. Share as usual. On your computer, arrange the extra screen in the display
   settings.
4. On a computer that receives, press **More** over the picture, then **Second
   screen**, to fill that screen. Esc ends it.

OpenPlay only. It works from:

- **Linux** with a desktop that can make an extra screen, such as GNOME. Tried
  once, to an Android tablet.
- **A Mac, experimental.** It uses a part of macOS that Apple does not document,
  so a macOS update may break it. Tried to an Android tablet.

Windows cannot do this.

### Several screens at once

**Share to several devices.** While you share, choose another device under **Share
to another screen too** and press **Share to**. You can share to 5 devices, with
at most one AirPlay and one Miracast screen among them. **Stop all** ends
everything.

**Show several devices.** A receiving computer shows up to 4 senders together.
[`max_screens`](configuration.md#keys) changes that, up to 5. **Make large** puts
one in front, and **Even grid** goes back. **Stop** on a picture ends that one
only. An Android device shows one at a time.

### Quick Send

Sends files and folders to a device with OpenPlay.

**During a cast**

1. On the cast, press **Send files...** or **Send a folder...**, or drop files on
   the window.
2. On the other device press **Allow** for "Allow this device to send you
   files?", then **Accept** for these files.

**Without a cast (between computers only)**

1. Choose the other computer in the list and open **More options**.
2. Under **Quick Send** press **Send files...** or **Send a folder...** and choose.
3. On the other computer press **Allow**. The first time, type its code on yours.
4. There, press **Allow** and then **Accept** for the files. Your screen is not
   shown.

Good to know:

- Files are saved in the Downloads folder. No file you have is replaced, and
  nothing is opened.
- One send can have up to 100 files and 2 GB. Send more in parts.
- Each new set of files is asked again. **Stop files from this device** refuses
  them and ends the permission.
- **Compress files while sending**, under More options, can save time on files
  that shrink well. It is used only if the other device can unpack them.
- Quick Send without a cast has been tried between a Mac and Linux, both ways,
  and between two Linux computers. It has not been tried on Windows.
- The Android app takes files during a cast to it. It cannot send files, and it
  refuses files without a cast.

Another program on your computer can also ask OpenPlay to send files. This is off
until you turn it on; see [local-send.md](local-send.md).

### Shared Clipboard

Sends copied text between the two devices during a cast. Text only.

1. On the sharing computer press **Share clipboard** on the cast.
2. On the other device press **Allow** for "Share clipboards with this device?".
3. Copy some text, then press **Send clipboard**. The other device can press
   **Send clipboard** to send its text back.

Nothing is sent until you press the button. The button sends whatever is copied
at that moment, **including passwords**. The text stays on the other clipboard
after the cast. **Stop** ends it. OpenPlay only. Tried once, between a Mac
and an Android tablet; never between two computers.

### Pick Up

Sends one web link to the other device during a cast.

1. Press **Pick Up** on the cast. On the other device press **Allow**.
2. Type or paste a link and press **Send link**. Both devices can do this.
3. The other device shows the name of the site and asks "Open this link?". It
   opens only when somebody presses **Open**. **Dismiss** throws it away.

OpenPlay only. Not yet tried between two devices.

### Touch control

Uses an Android phone or tablet as the touchpad and keyboard of a computer.

1. On the phone, [share its screen](#share-from-an-android-phone) to the computer.
2. Press **Control the computer**, then **Ask to control**.
3. On the computer press **Allow** for "Let this device control this computer?".
   Linux asks once more in a window of the desktop.
4. One finger moves the pointer, a tap clicks, hold to drag, and two fingers
   scroll. Type in the box to type on the computer.

A bar at the top of the computer's window shows that it is controlled. **Stop
control** ends it.

- **Mac:** first allow OpenPlay in System Settings, Privacy & Security,
  Accessibility, and start it again. Only moving the pointer has been tried.
- **Windows:** never tried.

### Notice Sync

Shows the phone's notifications on the computer.

1. In the Android phone app press **Notice Sync**, then **Notification access
   settings**, and turn it on for OpenPlay.
2. Go back and turn on each app whose notifications may be sent. None are on at
   first.
3. [Share the phone's screen](#share-from-an-android-phone) and turn on **Send
   notifications to the computer**.
4. On the computer press **Allow**, then tick **Show this phone's notices**.

The text is shown on the computer's screen, where others may read it. It lasts
until the cast ends. Never tried with a real phone.

### Camera Link

Turns the phone's camera into a webcam of a **Linux** computer.

1. [Share the phone's screen](#share-from-an-android-phone) to the computer.
2. Press **Use as webcam**, choose the camera and press **Start**.
3. On the computer press **Allow**. The question names the camera under which the
   phone will appear.
4. Choose that camera in your video call.

Any program that uses that camera sees the phone's picture. **Stop camera** on the
computer ends it. If the computer says it has no virtual camera, see
[troubleshooting](troubleshooting.md#touch-control-camera-link-and-notice-sync).
Tried with one tablet.

### Drawing and presenter control

These are on the computer or board that receives. Move the mouse or touch the
screen, and the buttons appear.

- **Draw** lets you draw on the picture. Choose a colour. **Undo** takes back the
  last line and **Clear** removes all. **Tidy shapes** turns a rough
  line, arrow, box or circle into a clean one.
- **Make large** and **Even grid** choose what is in front when several devices
  are shown.
- **Fullscreen** fills the screen.
- **More**, **Show stats** shows the size and speed of the picture.

The drawing is not sent to the other device and is not saved. Not yet tried on a
real touch board.

### Live captions

Writes what the sound of a cast says, over the picture. The speech is worked out
on the receiving device and is not sent anywhere.

- **Computer:** not in the published apps. It is a
  [build option](install.md#build-options). With it, press **Captions** over the
  picture. The first time it asks to download a speech model.
- **Android 13 or newer:** press **Turn captions on** during a cast with sound.
  When it cannot work, the reason is shown.

Captions can be wrong. Not yet tried with real speech on Android.

### Stop by itself, and pause notifications

Both are under More options.

- **Stop by itself after a time** ends the cast after the minutes you choose.
  Without it, a cast goes on until somebody stops it.
- **Pause notifications while sharing** keeps messages off the shared screen. It
  is on by default, and works on GNOME and KDE Plasma only. On other systems
  switch notifications off by hand.

## The Android apps

There are two apps. Both need Android 8.0 or newer. They have been tried on one
tablet and on emulators, never on a phone.

**Receive on Android.** Open the app. The main screen says "Ready to receive" and
shows the address. Share from the computer, press **Allow** on the Android device
and type its code on the computer. **End** stops the cast. Keep the app open: a
request is not announced while the app is in the background.

| On the main screen | Phone app | Board app |
|---|---|---|
| Receive a cast from a computer | Yes | Yes |
| **Receive from Apple devices** | Yes | Yes |
| **Share screen** | Yes | No |
| **Notice Sync** | Yes | No |
| **Reach (EXPERIMENTAL): receive over the internet** | Yes | No |
| **Forget remembered devices** | Yes | Yes |
| **About OpenPlay** | Yes | Yes |

During a cast to Android, files, copied text and links from the computer are
asked about first. On Android 10 and newer, files go to `Downloads/OpenPlay`. On
Android 8 and 9 they go to the app's own folder; the question says where.

### Share from an Android phone

1. On the computer, turn receiving on.
2. On the phone press **Share screen**.
3. Turn on **Share phone sound** if you want it (Android 10 or newer). Calls, and
   apps that do not allow it, stay silent. **Stop after** sets a time limit.
4. Press the computer under **Receivers on this network**. Or type its address
   and press **Share to this address**.
5. Say yes when Android asks to capture the screen.
6. Press **Allow** on the computer. Type its code on the phone and press **Send
   code**.

While you share, the page has **Control the computer**, **Use as webcam**, **Send
notifications to the computer** and **Pick Up**. Files and the clipboard cannot be
sent while the phone shares. **Stop sharing** ends it.

## The command line

The PC app can list devices and cast without a window. This is for scripts and
hotkeys. [install.md](install.md#start-it-from-a-terminal) says how to start
`openplay` on each system.

```bash
openplay list                                  # devices found: name, protocol, address
openplay cast --to "Living Room"               # by name, as "list" prints it
openplay cast --to 192.168.1.20:7290           # by address
openplay cast --to "Living Room" --second-screen
openplay cast --to 192.168.1.30 --protocol airplay --minutes 30
openplay view 192.168.1.20                     # open Remote view for this address
```

| Command | Option | What it does |
|---|---|---|
| `list` | `--wait <seconds>` | How long to look: 1 to 60, normally 3 |
| `cast` | `--to <name or address>` | The device to cast to. Must be given |
| | `--protocol <openplay, airplay or miracast>` | The kind of device. Needed for an address that is not OpenPlay, or when two have one name |
| | `--minutes <n>` | Stop after this time: 1 to 1440 |
| | `--max-height <n>` | Make the picture smaller: 144 to 4320. 720 suits most phones and tablets |
| | `--second-screen` | [Second Screen](#second-screen), from Linux or a Mac |
| `view` | `--allow-no-password` | Tick "Allow a computer with no password" at the start |
| any, or none | `--config <file>` | Use another settings file |
| | `--name <name>` | The name other devices see |
| | `--pick-screen` | Forget the remembered screen, so the next cast asks (Linux) |

- Allow and the code are asked as in the window. The command asks you to type the
  code in the terminal.
- Ctrl-C stops the cast. A second Ctrl-C quits at once.
- The command ends with an error code when the cast failed.
- Sound, quality and cropping are not on the command line. Neither are Miracast
  screens over Wi-Fi Direct.

The options of the other two programs are in
[configuration.md](configuration.md#command-line-options).

## Staying safe

**Allow.** Nothing is shown, saved, pasted, opened or controlled until a person at
the receiving device says yes. No timer ever says yes. Files, the clipboard, links,
control, the camera and notices are each asked separately.

**The name can lie.** The name on the question is chosen by the sharing device.
Press Allow only when you expect a cast from it.

**The code.** A new device must also type the 6-digit code from the receiving
screen. This proves to both sides that they are talking to each other. A code
works for one try. After a wrong code or a Deny, that device has to wait before
it can ask again: 10 seconds at first, 2 minutes at most.

**Remembered devices.** They skip the code, never Allow. Do not tick "Remember
this device" for a visitor. To forget them all, open **More** on the waiting page
and press **Forget remembered devices**. The button is there only when a device is
remembered. On Android it is on the main screen. Apple devices are remembered
separately and have a button of their own.

**What is encrypted.** Everything between two devices with OpenPlay is encrypted.
AirPlay, Miracast and DLNA screens follow the rules of those systems. VNC in
Remote view is not encrypted.

**No server.** Your devices talk to each other directly. Only Reach uses a relay,
and only when you turn it on.

**The exception.** The UxPlay switch on Linux, **Receive from iPhone or Mac
(AirPlay)**, asks for its code but not for Allow. The window says so when you turn
it on.

**A board in a room.** OpenPlay Receiver has a room mode that keeps guests out of
its settings; see [configuration.md](configuration.md#room-mode).

## Settings, shortcuts and help

Everything here is under **More**. In OpenPlay Receiver, **More** is on the
waiting page.

- **Settings:** text size, icon colour, less motion and keyboard shortcuts.
  Everything else is in the [settings file](configuration.md).
- **Keyboard shortcuts:** the list of keys. F1 opens it too. No key can press
  Allow.
- **Help** (not in OpenPlay Receiver): the steps and the most common problems.
- **About OpenPlay:** the version, and what works where.

The PC app also has a status icon: in the tray on Linux, in the menu bar on a Mac
and in the task bar on Windows. It can start and stop sharing and receiving. When
the icon is there, closing the window may only hide it, and OpenPlay goes on.
Choose **Quit** in the menu of the icon to end it.
