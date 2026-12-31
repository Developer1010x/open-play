# Troubleshooting

When something goes wrong, OpenPlay says what happened and what to do next. The
technical text is under **Details** and in the log. Look for the words you see in
the tables below.

- [Check these first](#check-these-first)
- [Messages on the sharing device](#messages-on-the-sharing-device)
- [Messages on the receiving device](#messages-on-the-receiving-device)
- [Messages in the log and on the command line](#messages-in-the-log-and-on-the-command-line)
- [Installing and starting](#installing-and-starting)
- [Read the log](#read-the-log)
- By subject: [Screen capture](#screen-capture) · [Encoding](#encoding) ·
  [Discovery](#discovery) · [OpenPlay casts](#openplay-webrtc) ·
  [Quick Send](#quick-send) · [From a phone](#touch-control-camera-link-and-notice-sync) ·
  [AirPlay](#airplay) · [Miracast](#miracast)
- [Reporting a bug](#reporting-a-bug)

## Check these first

1. OpenPlay is open on both devices, and **Start receiving** was pressed on the
   one that receives.
2. Both devices are on the same Wi-Fi, and it is not a guest Wi-Fi.
3. Somebody pressed **Allow** on the receiving device.
4. Both have the same version of OpenPlay. **More**, **About OpenPlay** shows it.
5. The [firewall](install.md#firewall) of the receiving device lets OpenPlay in.

## Messages on the sharing device

The window puts the name of the other screen in front of most of these.

| What you see | What to do |
|---|---|
| "Now press Allow on the other screen. This waits until somebody does." | Press **Allow** there. No question there? See [below](#the-sender-waits-for-allow) |
| "... asks you to wait 40 seconds after a refused try." | Somebody pressed **Deny**, or the code was wrong. Wait that long, then share again. The number does not count down |
| "That screen is busy, or it makes you wait after a refused try." | See [below](#the-other-screen-is-busy-or-asks-you-to-wait) |
| "The person at the other screen said no." | Ask them to press **Allow**, then share again |
| "That was not the code on the other screen." | Share again and type the **new** code. Each code works once |
| "That screen no longer remembers this computer." | Share again and type the new code |
| "That screen remembers this computer, but this computer does not remember it." | Press **Forget remembered devices** on the other screen, then share again |
| "The two devices have different versions of OpenPlay." | Update both |
| "The other device did not answer." | See [Check these first](#check-these-first) |
| "The address you typed did not answer." | Check the address and the port, that OpenPlay is receiving there, and its firewall |
| "The other device closed the connection before it began. It may be handling too many connections from this computer." | Wait a few seconds and try again |
| "That screen could not prove that it is the right one, so nothing was shared." | Something else may be answering in its place. Ask the person there whether they see your request. If not, do not share to it |
| "That screen did not say how to check that it is the right one, so nothing was shared." | Close OpenPlay on the other device and open it again |
| "The connection was lost. Trying again. The other screen may ask for Allow again." | Wait. Press **Allow** there again if it asks |
| "The two devices found no direct way to each other." | Reach found no direct way. Use [a VPN](user-guide.md#over-a-vpn-such-as-tailscale) |
| "OpenPlay could not take the picture of this screen." | See [Screen capture](#screen-capture) |
| "This computer gives no picture of its screen yet. You can wait, or stop and try again." | See [Screen capture](#screen-capture) |
| "This Mac could not make the extra screen for Second Screen." | Switch Second Screen off. A macOS update may have taken away what it needs |
| "A part that OpenPlay needs is missing on this computer." | Install OpenPlay again. From source or a tarball: a [GStreamer plugin](install.md#prerequisites) is missing |
| "It was closed on that screen." | Somebody pressed **Stop** there. This is not a fault |
| "... is over: the time you set is up." | "Stop by itself after a time" was ticked. This is not a fault |
| "That TV did not let this computer in." | The TV wants a pairing that OpenPlay does not have. See [AirPlay](#airplay) |
| "That TV did not take the picture." | See [AirPlay](#airplay) or [Miracast](#miracast) |

## Messages on the receiving device

| What you see | What to do |
|---|---|
| "OpenPlay could not start receiving on this computer." or "Another program on this computer is in the way." | See [the port is taken](#the-port-is-taken) |
| "OpenPlay could not read or make its own key on this computer." | Check that the disk is not full, and that you may write in the [data folder](configuration.md#data-directory) |
| "Other devices cannot find this screen by its name." | It can still receive. Open **Not listed there?** and type that address on the other device |
| "A device with a different OpenPlay version tried to connect." | Update both |
| "The connection to the other device was lost." | Check the network, then share again. This screen is ready |
| "The two devices could not reach each other over the internet." | Put both on the same VPN and use the address under **Not listed there?** |
| "Receiving from iPhone, iPad and Mac is off, because something went wrong." | Open **More** to see why, and turn it on again |
| "This computer is not on a network. Connect it to Wi-Fi or a cable." | Do that, then close and open **Not listed there?** |

### The port is taken

OpenPlay receives on port 7290, and only one program can use it. Most often
another OpenPlay is still open: the PC app and OpenPlay Receiver on one computer,
or an OpenPlay whose window is closed but whose status icon is still there. Close
it (**Quit** in the menu of the icon), then press **Start receiving** again.

The technical text is "Failed to bind the signaling port". To see which program has
the port:

```bash
ss -ltnp 'sport = :7290'             # Linux
lsof -nP -iTCP:7290 -sTCP:LISTEN     # macOS
```

```powershell
Get-NetTCPConnection -LocalPort 7290 -State Listen     # Windows
```

If you need that program, set another [`port`](configuration.md#keys). Devices that
find this one by name use the new port by themselves. Entries added by address must
be added again.

## Messages in the log and on the command line

`openplay cast` prints these, and the window has them under **Details**.

| Text | Meaning |
|---|---|
| "Waiting for Allow to be pressed on the receiver..." | Somebody has to press **Allow** there. There is no time limit |
| "Wrong code. Cast again to get a new one" | The code did not match. Each Allow gives one try |
| "The old pairing did not match." | The remembered secret is stale. Cast again and type the new code |
| "The receiver asks you to wait 40 seconds after a refused try. Then cast again" | A Deny or a wrong code came just before |
| "The receiver cannot take this cast right now." | Busy, or an older OpenPlay there that does not say how long to wait |
| "Receiver runs a different OpenPlay version" | Update both |
| "The person at the receiver declined the cast" | Somebody pressed **Deny** |
| "Could not reach 192.168.1.20:7290. Check the address and port..." | A receiver given by address did not answer |
| "Could not reach the receiver on any advertised address" | A receiver found by name did not answer. The reason of the last try is in brackets |
| "The receiver closed the connection before it began." | It took the connection and closed it at once. It does so when it has too many from your computer, and the sender cannot see the reason. Wait a few seconds |
| "certificate fingerprint mismatch" | Another device answered than the one that was found. The sender never goes on without the check |
| "Receiver certificate is not usable" | The `fp` value the receiver publishes is bad |
| "Receiver did not publish a certificate fingerprint" | A receiver found by name had no `fp`. The sender will not connect without the check |
| "The receiver ended the cast" | Somebody pressed **Stop** there |
| "Casting ended: time limit reached" | The time you set is up |
| "No receiver named ... was found." | Run `openplay list` and use the name exactly, or use the address |
| "The port in ... is not valid." | A port is a number from 1 to 65535 |
| "Second Screen works from a Linux computer or a Mac so far" | Windows has no Second Screen |
| "does not advertise transient pairing support" | Expected on Apple TV 2nd and 3rd generation; see [AirPlay](#airplay) |

If an OpenPlay cast fails at once and none of these is in the log, the `nice`
GStreamer plugin is probably missing; see
[below](#a-cast-fails-instantly-and-the-log-says-nothing-useful).

## Installing and starting

| Problem | What to do |
|---|---|
| macOS blocks OpenPlay | It is not signed by Apple. See [macOS](install.md#macos) |
| "Windows protected your PC" | The installer is not signed. See [Windows](install.md#windows) |
| Android refuses an update | It has another signature. See [Update](install.md#update) |
| OpenPlay does not start, and says "Configuration error" in a terminal | A value in `config.toml` is out of range. The message names it. Correct it, or move the file away: OpenPlay then writes a new one. See [configuration.md](configuration.md#validation) |
| A setting is refused: "Changed until OpenPlay is closed, but not saved." | The settings file is read only |

## Read the log

OpenPlay keeps no log file. [Start it from a terminal](install.md#start-it-from-a-terminal)
to see the log, and ask for more lines like this:

```bash
RUST_LOG=debug openplay
```

More about it in [configuration.md](configuration.md#logging).

## Screen capture

### No picture from a Mac

Open **System Settings**, **Privacy & Security**, **Screen Recording**, and switch
OpenPlay on. Then close OpenPlay and open it again. If it is on already, switch it
off and on: after an update macOS can hold on to the old version.

### The portal dialog never appears (Linux)

OpenPlay requests capture through the XDG Desktop Portal. You need
`xdg-desktop-portal` **and** a backend matching your desktop:

```bash
# check the service is running
systemctl --user status xdg-desktop-portal

# check a backend is installed
ls /usr/libexec/xdg-desktop-portal-*     # or /usr/lib/xdg-desktop-portal-*
```

Install `xdg-desktop-portal-gnome`, `-kde` or `-wlr` to match your session. On
wlroots compositors, `-wlr` needs a config file naming the output to share.

### The picker does not appear, and I want a different screen (Linux)

Expected. The portal is asked to remember the screen you chose, and the token
it returns is kept in the [data directory](configuration.md#data-directory) as
`screencast-restore-token`. Every later cast hands it back and starts without
the dialog. To choose again:

```bash
openplay --pick-screen
```

That forgets the token before the window opens, so the next cast asks. The
**Choose another screen or window** button in the sender does the same. Deleting
the file by hand does the same. A token the portal no longer accepts — after a
compositor change, or if you revoked it in the desktop's settings — costs one
dialog, not a failure: the portal shows the picker and returns a fresh token.

`cargo run -p openplay-capture --example portal_probe` starts two sessions in a
row and reports whether the second one skipped the dialog.

### Capture fails immediately

```
ERROR openplay_sender::casting: Screen capture failed
```

Usually one of:

- The portal dialog was dismissed or timed out — accept it
- No portal backend, as above
- Running over plain X11 without a portal backend that supports it
- Inside a container or sandbox without the portal socket bound

`detect_session_type()` in `openplay-capture` returns Wayland, X11 or Unknown
from `XDG_SESSION_TYPE`, but nothing calls it at runtime and it logs nothing —
check `echo $XDG_SESSION_TYPE` directly instead.

## Encoding

### No hardware encoder is selected

```
INFO openplay_pipeline::encoder: Selected encoder encoder=x264enc label=x264 (Software) hw=false
```

`hw=false` is what tells you no hardware encoder was chosen.

x264 works but costs noticeably more CPU. Check that GStreamer can actually see
your encoder:

```bash
gst-inspect-1.0 vah264enc     # Intel/AMD VA-API
gst-inspect-1.0 nvh264enc     # NVIDIA NVENC
gst-inspect-1.0 vtenc_h264    # macOS VideoToolbox
gst-inspect-1.0 mfh264enc     # Windows Media Foundation
```

If a factory is missing, install the relevant plugin package. Both `vah264enc`
and `nvh264enc` come from `gstreamer1.0-plugins-bad` (the `va` and `nvcodec`
plugins); VA-API additionally needs a working `libva` driver
(`intel-media-va-driver` or `mesa-va-drivers`), and NVENC needs the NVIDIA
driver. `x264enc` comes from `gstreamer1.0-plugins-ugly`.

Note that OpenPlay does more than check the registry — it also tries to
*instantiate* each candidate, because a factory can be registered while the
underlying device is unavailable. A factory that `gst-inspect-1.0` finds but
OpenPlay skips means instantiation failed, and the log says so:

```
WARN openplay_pipeline::encoder: Encoder found in registry but failed to instantiate
```

That is usually a driver or permissions problem — on Linux, check membership of
the `video` and `render` groups.

### Stream is choppy or the encoder stalls

Try software encoding to isolate the layer:

```toml
force_sw_encode = true
```

If x264 is smooth and hardware is not, the fault is the hardware encoder or its
driver. Lower `max_bitrate_kbps` or `framerate` if x264 is also struggling.

## Discovery

### No receivers appear

mDNS needs UDP 5353 on the local subnet, and does not cross subnets or most VPNs.

```bash
# see what is actually advertised
avahi-browse -a -t
```

OpenPlay looks for:

- `_openplay._tcp.local.` — other OpenPlay receivers, which the receiver binary
  now advertises for itself
- `_airplay._tcp.local.` — AirPlay receivers
- `_display._tcp.local.`, `_miracast._tcp.local.`, `_wfd._tcp.local.` — Miracast

Common causes: a firewall blocking 5353, client isolation on the access point,
being on a VPN, or the devices being on different VLANs. If `avahi-browse` shows
the device and OpenPlay does not, that is a bug worth reporting.

### An OpenPlay receiver does not appear

Check the receiver's own window first. If mDNS registration failed it says
**"Other devices cannot find this screen by its name."** (under **Details**: "Not
discoverable on this network — senders must be pointed here by address")
and keeps listening anyway, which is a different problem from a receiver that
never started.

Then confirm what it is publishing:

```bash
avahi-browse -r _openplay._tcp
```

The TXT record must carry an `fp` key. Without it the sender refuses to cast to
a discovered receiver. This is on purpose.

If discovery does not work on your network (VPN, access point isolation, another
subnet with a route), add the receiver by IP with **Not listed?**. The
receiver's waiting page shows the address and port under **Not listed there?**. The approval code checks that
it is the right machine.

## OpenPlay (WebRTC)

### A cast fails instantly and the log says nothing useful

Check the `nice` plugin before anything else:

```bash
gst-inspect-1.0 nice
```

If that prints `No such element or plugin 'nice'`, that is your bug.
`webrtcbin` lives in `gst-plugins-bad`, but its ICE implementation comes from
libnice and is packaged separately everywhere: `gstreamer1.0-nice` on
Debian/Ubuntu, `libnice-gstreamer1` on Fedora, part of `libnice` on Arch. Without
it `webrtcbin` constructs successfully and then **refuses every pad request**, so
nothing links and no error names the cause. See
[install.md](install.md#the-nice-plugin-specifically).

The same applies to `cargo test --all`: the WebRTC loopback test asserts the
plugin is present and fails with that message rather than hanging.

### The sender waits for Allow

The receiver's screen should ask **Allow** or **Deny**. There is no time limit,
because somebody may have to walk across the room. Press **Stop sharing** to give
up.

If the receiver asks nothing:

- On an Android device, open OpenPlay. A request is not announced while the app is
  in the background.
- In the PC app, look at the Receive page.
- An older OpenPlay on the sharing side can say this also when the request did not
  arrive. Check the address and the firewall.

### The code is not accepted

Each press of Allow gives one try. Cast again and type the new code. To clear
remembered devices, use **More**, **Forget remembered devices** on the receiver. Then both
ends will go through the code again.

### The cast drops and reconnects

The log says "Connection lost — reconnecting...". The sender keeps trying till you
press **Stop sharing**. Somebody has to press **Allow**
again at the receiver. A drop after exactly two minutes was an old fault, now
fixed with keepalive pings; if you see it, check that both ends are new builds.

### Picture but no sound

- "Share sound too" must be ticked before you start. It is off by default.
- Not from a Mac: the box is not shown there, and More options says why. From Windows it is built
  (WASAPI loopback) but has never been run there.
- On a Linux sender PulseAudio or `pipewire-pulse` must be running. The sound
  comes from the monitor of the default output, not the microphone.
- Check `gst-inspect-1.0 pulsesrc` and `opusenc` on the sender, and `opusdec` and
  `rtpopusdepay` on the receiver.
- On the receiver, check the default output device and its volume.

### The other screen is busy, or asks you to wait

- **You were refused a moment ago**: a wrong code, a Deny, or a remembered device
  that did not match. The receiver makes your device wait 10 seconds, and twice as
  long after each repeat, up to 2 minutes. It says how long is left, and the sender
  shows "... asks you to wait 40 seconds after a refused try." The number is from
  the moment of the try and does not count down. An older receiver does not say how
  long; the sender then says only that the screen is busy or makes you wait. The
  receiver's log has a line "Turning a request away" for each such try.
- **The screen is full**, with as many senders as `max_screens` allows (4 by
  default, 5 at most). Stop one. An Android device shows one sender at a time.
- **Another prompt or code is waiting for an answer**, or an Apple device has the
  screen. Answer it, or wait for the receiver's 2-second liveness check to notice a
  sender which vanished.

### Connected, but the picture never appears

The receiver shows a spinner and "Receiving from ..." once the session connects
but before the first decoded frame. If it stays there, media is not arriving:
check that the sender picked an encoder at all
([above](#no-hardware-encoder-is-selected)), and that nothing is filtering UDP
between the two devices: the picture uses UDP ports chosen for each cast, see
[Firewall](install.md#firewall). Only host ICE candidates are gathered — no
STUN or TURN server is configured — so the two machines must have a direct route
to each other on the LAN.

## Quick Send

| What you see | What to do |
|---|---|
| "The person at the other screen said no to the files." | Ask them to press **Allow**. They are asked twice: for the device, and for these files |
| "That screen cannot take files by themselves." | It is an Android device or an older OpenPlay. Share to it first and send the files during the cast |
| "Those are too many files at once." or "Those files are too large to send at once." | One send can have 100 files and 2 GB. Send them in parts |
| "A file or folder has a name that cannot be sent. Nothing was sent.", or a message with the name | Rename it. One such name stops the whole send |
| "That screen is busy with other files." | Wait, then send again |
| "The other screen waited too long for the files." | The network was too slow or stopped for a minute. Send again |
| "The other device could not save a file. Its disk may be full." | Make room there |
| "The window for choosing files could not be opened." | Drop the files on the window during a cast |
| The files arrived but are not in Downloads | With the Flatpak: give it [access to Downloads](install.md#the-flatpak). On Android 8 and 9 they are in the app's own folder |

## Touch control, Camera Link and Notice Sync

These start from the Android phone app while it shares its screen.

| What you see | What to do |
|---|---|
| On the phone: "The computer said no" | Somebody pressed **Deny**. Ask again |
| On the phone: "The computer cannot do this" | Look at the computer: it often says why. A receiver in [room mode](configuration.md#room-mode) refuses all three |
| On a Mac: "macOS does not let OpenPlay do that yet" | Turn OpenPlay on under System Settings, Privacy & Security, Accessibility. Then start it again |
| On Linux: "this computer has no virtual camera" | Install `gstreamer1.0-pipewire`. Camera Link works on Linux only |
| No notifications on the computer | Tick **Show this phone's notices** there. On the phone, check that the app is turned on under **Notice Sync** |

## AirPlay

### No sound with the picture

Expected. AirPlay and Miracast screens get the picture only.
[Sound Only](user-guide.md#sound-only) sends the sound to AirPlay from Linux.

### Rejected during pairing

Pairing previously could never succeed — the SRP group was fabricated. That is
fixed, and transient pairing was reported working against a Mac (issue #27; not independently reproduced). If you hit a
pairing failure, `RUST_LOG=openplay_airplay=debug` will show which message it
died on, and that result is worth adding to issue #66 either way. A HAP error
`0x03` is the receiver backing off after an earlier failure: wait two minutes
and retry before reading anything into it.

### "does not advertise transient pairing support (feature bit 48)"

The receiver asked for authentication but does not offer the no-PIN pairing that
OpenPlay implements. This is expected on Apple TV 2nd and 3rd generation, which
need FairPlay, and FairPlay will not be implemented. No amount of network
debugging will help. See [crypto.md](crypto.md#fairplay--not-fixed).

### "the mirror stream cannot yet send video over an encrypted connection"

Pairing worked. The remaining step is not implemented, so this receiver cannot be
cast to yet.

### "Receiver returned HTTP 403"

The receiver refused this device before any pairing happened. On macOS this is
the AirPlay Receiver access setting — the default, "Current User", rejects
devices not signed into the same Apple ID. Change it under **System Settings →
General → AirDrop & Handoff → AirPlay Receiver**.

To see exactly how far a handshake gets against a given receiver:

```bash
cargo run -p openplay-airplay --example pair_probe -- <ip>:7000
```

## Miracast

Before debugging anything here: **no cast in this repository has ever been
confirmed against a real Miracast sink.** A failure is at least as likely to be
an OpenPlay bug as a problem with your dongle, and a report saying what happened
is worth more than a workaround.

### The cast ends immediately after the handshake succeeds

This was a bug in OpenPlay, not in any sink: the session emitted `Ended` on the
line after `Ready` and dropped the RTSP socket as soon as M7 completed, so every
cast died in milliseconds. It is fixed — `serve_control_channel` now holds the
control connection open for the life of the cast.

If you still see it, report it. Raise `RUST_LOG=openplay_miracast=debug` and look
for `Holding RTSP control connection open` after the negotiation lines: if that
appears and the cast still stops, the sink ended the session or the connection
broke, and the log will say which.

### Wi-Fi Direct finds no peers (Linux)

First check the D-Bus permission — this is the most common cause and is easy to
miss. OpenPlay talks to wpa_supplicant over the **system** bus, which an
unprivileged user cannot do by default. See
[packaging.md](packaging.md#wi-fi-direct-needs-d-bus-permission) for the two
files to install and the `netdev` group membership required.

Then check `wpa_supplicant` itself, talking to it directly rather than through
NetworkManager:

```bash
systemctl status wpa_supplicant
busctl --system tree fi.w1.wpa_supplicant1     # should not be empty
iw list | grep -A5 "Supported interface modes"  # needs P2P-client / P2P-GO
```

If your adapter does not list P2P modes, it cannot do Wi-Fi Direct.
NetworkManager can also fight wpa_supplicant for the interface.

### Group forms, then nothing streams

After the P2P group forms, **OpenPlay is the RTSP server** and waits on port
7236 for the sink to connect — the source listens, per the WFD spec. It falls
back to connecting outbound after 30 seconds. If both directions fail, check
that 7236 is not firewalled on the P2P interface.

### Wi-Fi Direct on macOS or Windows

Not supported. It requires wpa_supplicant over D-Bus, and the code paths are
gated to Linux. The UI reports this rather than failing silently.

MICE (both devices on the same network) is not gated to Linux, but it has never
been tried from a Mac or from Windows.

## Reporting a bug

Include:

- The version of OpenPlay on both devices (**More**, **About OpenPlay**)
- The system of both devices, and for Linux the desktop and session type (Wayland or X11)
- From source or a tarball: `gst-inspect-1.0 --version`, and `gst-inspect-1.0 nice`
  for an OpenPlay cast
- Which protocol, and whether MICE or Wi-Fi Direct for Miracast
- The receiver model, or for OpenPlay, both machines
- Log output at `RUST_LOG=debug`. Take out codes, addresses and names first

For AirPlay and Miracast, whether it works with another sender (an iPhone, iPad
or Mac for AirPlay; a Windows PC or an Android phone for Miracast) is very useful — it separates "OpenPlay is wrong" from "this
receiver is unusual".
