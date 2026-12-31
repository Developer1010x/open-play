# Configuration

Most people never need this page: text size, icon colour, motion and shortcuts are
in the app under **More**, **Settings**. Everything else is in one text file,
`config.toml`. Close OpenPlay, change the file with a text editor, and open
OpenPlay again.

- [Where the file lives](#where-the-file-lives)
- [Keys](#keys)
- [Room mode](#room-mode)
- [Validation](#validation)
- [Command-line options](#command-line-options)
- [Logging](#logging)
- [Data directory](#data-directory)

## Where the file lives

Written on first launch, in the platform config directory:

| Platform | Path |
|---|---|
| Linux | `$XDG_CONFIG_HOME/openplay/config.toml` (usually `~/.config/openplay/config.toml`) |
| macOS | `~/Library/Application Support/org.openplay.OpenPlay/config.toml` |
| Windows | `%APPDATA%\openplay\OpenPlay\config\config.toml` |
| Flatpak | `~/.var/app/org.openplay.OpenPlay/config/openplay/config.toml` |

**More**, **About OpenPlay** shows the file and the data folder this computer
really uses. The Android apps have no such file.

Paths come from the `directories` crate with qualifier `org`, organisation
`openplay`, application `OpenPlay`, so the exact macOS and Windows layout
follows that crate's conventions rather than being hardcoded.

Override the location entirely with `--config <path>` on any of the three
programs.

If the file does not exist, the defaults are written to it and used. If the
directory is read-only, that failure is logged and the application continues
with in-memory defaults rather than refusing to start. If the file exists but
does not parse or does not validate, that **is** fatal — you asked for something
specific and it cannot be honoured silently.

## Keys

```toml
display_name     = "My Laptop"   # shown in the UI, advertised over mDNS, and sent to AirPlay and OpenPlay receivers
port             = 7290          # signaling port the receiver binds
max_bitrate_kbps = 6000          # video bitrate
framerate        = 30            # target frames per second
force_sw_encode  = false         # skip hardware encoder probing
airplay_enabled  = true          # enable AirPlay support
miracast_enabled = true          # enable Miracast support
max_screens      = 4             # senders a receiver shows together
room_mode        = false         # receiver: locked fullscreen for a board or meeting room
room_admin_pin   = ""            # receiver: 4 to 12 digits that unlock room mode
reach_relay      = ""            # filled in when Reach is opened
reach_stun_server = ""           # filled in when Reach is opened
do_not_disturb_while_casting = true  # sender: silence notifications during a cast
local_send_enabled = false       # PC app: other programs here may ask to Quick Send
local_send_port  = 7295          # the port for that, on 127.0.0.1 only
compress_files = false           # sender: compress Quick Send files if the receiver can
reduce_motion    = false         # no opening animation
icon_colour      = "indigo"      # colour of the app icon

[shortcuts]                      # only the keys you changed; see below
mute = "F9"
```

| Key | Type | Default | Valid range |
|---|---|---|---|
| `display_name` | string | system hostname | non-empty after trimming |
| `port` | integer | 7290 | 1–65535 (0 rejected) |
| `max_bitrate_kbps` | integer | 6000 | 100–100000 |
| `framerate` | integer | 30 | 1–240 |
| `force_sw_encode` | boolean | false | — |
| `airplay_enabled` | boolean | true | — |
| `miracast_enabled` | boolean | true | — |
| `max_screens` | integer | 4 | 1–5 |
| `do_not_disturb_while_casting` | boolean | true | — (sender only; see the [sender README](../crates/apps/openplay-sender/README.md)) |
| `compress_files` | boolean | false | — (sender only; see [compression](quick-send-compression.md)) |
| `room_mode` | boolean | false | — (`openplay-receiver` only; see [Room mode](#room-mode)) |
| `room_admin_pin` | string | "" (not set) | empty, or 4–12 digits (`openplay-receiver` only) |
| `reach_relay` | string | "" (none) | no spaces; a relay such as `relay.example.org:8443` |
| `reach_stun_server` | string | "" (none) | empty, or `stun://host:port` (port 3478 if left out) |
| `local_send_enabled` | boolean | false | — (PC app only; see [local-send.md](local-send.md)) |
| `local_send_port` | integer | 7295 | 1–65535 (0 rejected); not the same as `port` |
| `reduce_motion` | boolean | false | — |
| `icon_colour` | string | "indigo" | `indigo`, `blue`, `teal`, `lime`, `sunset`, `violet`, `coral` |
| `shortcuts` | table | empty | action name = keys, see below |

On Linux the receiver also reads `/etc/openplay/receiver.toml`, if it exists:
the same keys, validated the same way, and every key it sets wins over the
user's file and the command line.

`airplay_enabled` and `miracast_enabled` control whether the sender browses for
that kind of receiver. You can still add one by address.

Missing keys take their default because the struct is `#[serde(default)]`, and
unknown keys are ignored because it does not set `#[serde(deny_unknown_fields)]`.

`reduce_motion`, `icon_colour` and `shortcuts` only change the look and the
keys, so a bad value there never stops the app: it is logged, shown at the top
of the settings page, and the default is used. These three and
`local_send_enabled` are the only keys the app writes itself, from its
**Settings** page. It writes only what you changed
there in that session, so two OpenPlay programs open at once do not undo each
other, and an entry it could not read stays as you wrote it. The rest of the
file, comments too, is kept; a `--name` given on the command line is never
written. The file is replaced in one step (a new file beside it with the same
permissions, renamed over it), and a `config.toml` that is a link stays a link.
A key set in `/etc/openplay/receiver.toml` is shown on the receiver's settings
page but cannot be changed there.

What you tick under **More options** on the Share page (for example "Compress files
while sending" or "Pause notifications while sharing") lasts until OpenPlay is
closed. To change it for good, set the key here.

### Notes on individual keys

**`reach_relay` and `reach_stun_server`** (EXPERIMENTAL, see [reach.md](reach.md))
only fill in the fields of the Reach dialogs, on both ends. They never turn Reach on.
Without them no relay and no STUN server is ever contacted, and a cast on the local
network does not use them at all.

**`display_name`** matters on both ends, and on the sender it is a security
setting rather than a cosmetic one. On the receiver it is the window title and
the name published in the mDNS TXT record, so it is what appears in the sender's
receiver list. On the sender it is the name sent in `SessionRequest`, which is
the name on the receiver's **Allow / Deny** prompt — the whole basis on which a
person decides to let the cast through. Set it to something a human at the far
end will recognise.

It is sanitised, not trusted: control characters are stripped and the value is
truncated to the protocol's `MAX_NAME_CHARS`, so a misconfigured name becomes a
shortened one rather than a rejected session. An empty or blank name falls back
to "OpenPlay Sender", which is exactly the uninformative prompt worth avoiding.

**`port`** is the OpenPlay signalling port and matters only to the receiver,
which binds it at startup: `[::]:port` where dual-stack works, falling back to
`0.0.0.0:port`. It is also the port published in the mDNS record, so senders
find it without being told. AirPlay uses 7000 and Miracast RTSP uses 7236;
neither is configurable here. Port 0 is rejected — it means "any free port" to
the OS, which makes a receiver effectively undiscoverable.

**`max_bitrate_kbps` and `framerate`** are what the sender's "Automatic" quality
preset uses. The other presets (Smooth, Balanced, Sharp, Save data) use their
own values for that cast. An OpenPlay receiver reads both keys too. Its
`max_bitrate_kbps` is the most it asks a sender for when it adapts the bitrate to
the network. Its `framerate` is told to the sender but not applied there: the
sender keeps its own.

**`max_bitrate_kbps`** has an upper bound of 100000 (100 Mbps) as a typo guard.
A screen cast never needs that much, so a larger value almost always means bytes
were confused for kilobits.

**`force_sw_encode`** makes the sender skip GStreamer registry probing entirely
and use x264. It exists for debugging hardware-encoder problems — if casting
works with this set and fails without it, the fault is in the hardware encoder
or its driver, not in OpenPlay's pipeline construction.

**`reduce_motion`** turns off the opening animation and egui's own small
movements. The desktop's reduced-motion setting is not read yet.

**The text size and the page last open** are not in `config.toml`. The window keeps
them by itself in a file beside it with `.window` in its name (`config.window.toml`).
Deleting that file, or damaging it, only brings back the normal size and the first
page.

**`icon_colour`** chooses one of the seven pictures in `data/icons/variants/`.
It changes the picture in the window, the opening animation, the window icon
(at once in a title bar on X11 and Windows; the macOS Dock and the Windows task
bar take it at the next start) and the status icon (Linux tray, macOS menu bar, Windows task bar). Choosing a colour other
than indigo on the settings page also writes the same SVG to
`~/.local/share/icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg`, which
the Linux launcher prefers to the installed icon. That file is removed again on
going back to indigo, and only if it is exactly one of OpenPlay's own pictures:
a file of yours there is never changed. Not inside Flatpak. Editing the key by
hand changes the app but not the launcher.

**`shortcuts`** holds the keys you changed, by action:

| Action | Default | In |
|---|---|---|
| `start_stop_cast` | Ctrl+Shift+S | PC app, sender |
| `stop_all_casts` | Ctrl+Shift+E | PC app, sender |
| `toggle_sound` | Ctrl+Shift+A | PC app, sender (for the next cast) |
| `switch_page` | Ctrl+P | PC app |
| `toggle_receiving` | Ctrl+Shift+R | PC app |
| `mute` | M | PC app, receiver |
| `fullscreen` | F11, F | PC app, receiver |
| `stats` | S | PC app, receiver |
| `drawing` | D | PC app, receiver |
| `undo` | Ctrl+Z | PC app, receiver |
| `clear` | Ctrl+Backspace | PC app, receiver |
| `next_spotlight` | N | PC app, receiver |
| `previous_spotlight` | P | PC app, receiver |
| `settings` | Ctrl+Comma | all |
| `shortcut_list` | F1 | all |

Keys are written like `"Ctrl+Shift+S"`; `Ctrl` is Cmd on a Mac. Several keys
are separated by commas (`"F11, F"`), and `"none"` means no key. Enter, Space,
Tab, Esc, the arrows and the copy, paste and zoom keys cannot be used. An entry
that cannot be read, names no action, or takes a key another action has, falls
back to its default. Shortcuts work only while the window is in front, never
while a text field, a code box or the PIN pad has the keyboard, and not at all
for Allow, Accept, "Remember this device" or a code: there is no such action.
While such a question is on screen, Esc says no to it (Deny, Cancel or Decline),
Tab reaches the no button, and Enter and Space press only that; nothing on the
keyboard says yes or ticks "Remember this device". With no question, Esc leaves
fullscreen and ends a second screen. In the PC app the keys for the picture
(fullscreen, mute, stats, drawing, spotlight) work on the Receive page only.
"Reset all" asks first, and resets only the shortcuts of the program it is
pressed in. A locked room screen keeps its own
keys and lets through only mute, stats, drawing and the spotlight.

## Room mode

For a board or a meeting-room screen that guests use. Only `openplay-receiver` has
it. The PC app does not lock its window, but with `room_mode = true` it refuses the
same features (below). Not yet tried on a real board.

```toml
# /etc/openplay/receiver.toml on Linux, or config.toml
display_name   = "Room 4.12"
room_mode      = true
room_admin_pin = "2468"
```

- The window starts in fullscreen. Leaving fullscreen or closing it asks for the
  PIN. **Lock room mode** locks it again, and so does a screen left idle for five
  minutes. After five wrong PINs the pad waits a minute.
- Without a PIN, room mode stays off and the waiting page says why.
- It never accepts a sender: **Allow** and the code work as always.
- Shared Clipboard, Pick Up, touch control, Camera Link and Notice Sync are refused,
  so that nothing of a guest stays on the board and nobody gets out of the locked
  window.
- The PIN is plain text in the file. Let only the receiver's user read it.
- Keys of the desktop, such as Alt+Tab, are not blocked. Use a kiosk session for
  that.
- To start the receiver with the session, copy
  `/usr/share/doc/openplay/examples/autostart/org.openplay.OpenPlay.Receiver.desktop`
  (from the `.deb`) to `/etc/xdg/autostart/`.

If the system file turns room mode on and sets no PIN, a PIN in the user's own file
is not used.

## Validation

Values are checked on load, and **again after command-line overrides are
applied**. That second check is what catches `--port 0` and `--name ""`, which
bypass the file entirely.

An invalid value is reported at startup as a configuration error naming the
field and the accepted range:

```
Error: Configuration error: max_bitrate_kbps must be between 100 and 100000, got 0
```

rather than surfacing later as an opaque GStreamer failure.

## Command-line options

```
openplay
  --config <path>   Use a custom config file
  --name <name>     Change the name by which other devices see this computer
  --pick-screen     Forget the remembered screen, so the next cast asks again (Linux)

openplay list       Look for receivers and print them
  --wait <seconds>  How long to look (default 3, 1 to 60)

openplay cast       Cast this screen without the window; Ctrl-C stops
  --to <name|address>   The receiver (required)
  --protocol <p>        openplay, airplay or miracast
  --minutes <n>         Stop after this many minutes (1 to 1440)
  --max-height <n>      Scale the picture down to this height (144 to 4320)
  --second-screen       "Second Screen": show an extra, empty screen there, not a
                        copy of this one (OpenPlay receivers; from Linux or a Mac;
                        the size of the extra screen is the automatic one)

openplay view [address]   Open the Remote View window (VNC, view only)
  --allow-no-password     Tick "Allow a computer with no password" at the start

(--config, --name and --pick-screen can also stand after list, cast and view.)

openplay-sender
  --config <path>   Use a custom config file
  --name <name>     Override the display name shown in the window and sent to AirPlay and OpenPlay receivers
  --pick-screen     Forget the remembered screen; the next cast shows the picker again (Linux)

openplay-receiver
  --config <path>   Use a custom config file
  --name <name>     Override the display name (window and mDNS record)
  --port <port>     Override the signaling port the receiver binds (default: 7290)
  --fullscreen      Start in fullscreen
```

Every program also has `--help` and `--version`. Overrides apply on top of the file
and are validated; they are not written back to it. The PC app has no `--port`:
set `port` in the file.

## Logging

All three programs use `tracing` and honour `RUST_LOG`, defaulting to `info`
(the `openplay` subcommands default to `warn` and log to stderr):

```bash
RUST_LOG=debug openplay-sender
RUST_LOG=openplay_pipeline=debug,openplay_airplay=trace openplay-sender
RUST_LOG=openplay_airplay=debug openplay-sender     # AirPlay handshake detail
```

In PowerShell on Windows set it first: `$env:RUST_LOG = "debug"`. There is no log
file: the log goes to the terminal, so
[start OpenPlay from one](install.md#start-it-from-a-terminal). Setting `NO_COLOR`
to anything turns the colours off.

Target names use underscores, matching the crate names. One thing cannot be switched
on: the WebSocket library's own messages below `info`, because they contain the Reach
ID and the pairing messages.

## Data directory

This is separate from the config directory on Linux and Windows. On macOS the
`directories` crate gives the same folder for both.

- Linux: `$XDG_DATA_HOME/openplay/` (usually `~/.local/share/openplay/`)
- macOS: `~/Library/Application Support/org.openplay.OpenPlay/`
- Windows: `%APPDATA%\openplay\OpenPlay\data\`
- Flatpak: `~/.var/app/org.openplay.OpenPlay/data/openplay/`

Received files are not here. They go to your Downloads folder.

"Owner only, 0600" below is the rule on Linux and macOS. On Windows the files
get no access list of their own; they take the one of this folder, which a
normal user profile limits to the user, SYSTEM and Administrators (see
"Remembered devices" in [crypto.md](crypto.md)).

| File | Written by | What it is |
|---|---|---|
| `openplay.crt.pem`, `openplay.key.pem` | Receiver, first launch | TLS certificate and key |
| `paired-senders.json` | Receiver | Secrets of remembered senders (owner only, 0600) |
| `paired-receivers.json` | Sender | Secrets of remembered receivers (owner only, 0600) |
| `sender-id` | Sender | Random ID of this install; the receiver files the secret under it |
| `screencast-restore-token` | Sender, Linux | Remembers which screen or window was chosen |
| `manual-receivers.json` | Sender | Receivers added by address: name, protocol and address |
| `paired-apple-devices.json` | Receiver | Remembered Apple devices (owner only, 0600) |
| `airplay-receiver-key.json` | Receiver | The AirPlay receiver's own key (owner only, 0600) |
| `local-send-token` | PC app, when "Quick Send from other programs" is first switched on | The token a program must have (owner only, 0600) |
| `local-send-spool-*` | PC app, during such a send | A folder with the files on their way; deleted when the send is over |

The last two are in the folder that stays on this computer. It is the same one
on Linux and macOS; on Windows it is `%LOCALAPPDATA%\openplay\OpenPlay\data\`.

To forget remembered devices, use **More**, **Forget remembered devices** on the receiver,
or delete the paired file. The next cast will ask for a code again.

If you delete the certificate, the receiver makes a new one with a new
fingerprint. Remembered pairings are tied to the old fingerprint, so a code is
asked again.

`RUST_LOG=debug` is the quickest way to see the OpenPlay handshake:
`openplay_receiver::net` logs the approval, and `openplay_pipeline::webrtc` logs
each SDP and ICE step.
