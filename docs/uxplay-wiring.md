# Wiring UxPlay into the receiver (#98, B7)

What was checked, what was built, and what is not true. UxPlay is
`third_party/uxplay/` v1.73.7, unmodified, built by `scripts/build-uxplay` from a
copy with `patches/uxplay/0001-accept-20-byte-srp-proof.patch` applied (see
`third_party/README.md`). Without that patch, 1.73.7 refuses every PIN pairing
("client_proof_len 20 invalid").

**Ports and firewall.** UxPlay is started with `-p 47000`: TCP and UDP
47000 to 47002. With a firewall on, the iPhone sits on "connecting" (TCP shut)
or the video freezes (only UDP shut). Linux only, `crates/apps/openplay-receiver/src/firewall.rs`:

- When the checkbox is turned on, a worker thread looks (no root, nothing
  changed): `systemctl is-active --quiet ufw` or `firewalld` (exactly one must be
  active, else nothing is shown). Then `ip -4 -o route show default` gives the
  default-route interface (first line, the word after `dev`, checked as 1 to 15
  of `[A-Za-z0-9._-]` not starting with `-`), and
  `ip -4 -o addr show dev NAME scope global` gives its network. Other
  interfaces (docker0, bridges) are never looked at. Only RFC 1918 addresses
  with prefix 16 to 30 count, and the network address is computed in the code.
  Two private networks on that interface, or none, means text and no button. If
  no firewall is found, nothing extra is shown. The look is done once per run of
  the receiver, so a network change is not noticed until it is restarted.
- With a firewall and one network found, the window shows the exact commands and
  three buttons. **Copy command** puts the commands (with `sudo`) on the
  clipboard. **Open the firewall for me** runs them through `pkexec` (the
  system's password window; OpenPlay never sees the password). **Undo** runs the
  matching delete commands, and is enabled only after Open ran at least its
  first command in this run, so it cannot delete a rule you made yourself with
  the same words (if you had one, Open reports success without adding anything
  and Undo would still delete it: the text says Undo removes the rule with the
  same words). Nothing runs unless a button is pressed, never at start. They run
  on a worker thread, in order, stopping at the first failure. Exit 0 is shown
  as "The commands ran", not as "it works": the text adds that the firewall may
  have another reason (IPv6, another zone). `pkexec` exit 126 or 127 is shown as
  "Cancelled", and after the first of two commands it says the TCP command may
  already be applied. Each command may ask for the password again. Switching the
  checkbox off does not remove the rule (the text says so) and does not drop a
  running job; Undo stays available when it is switched on again.
- ufw: `ufw allow in on IFACE from NET to any port 47000:47002 proto tcp` and
  `proto udp`; undo is `ufw delete allow in on IFACE ...` with the same words.
  ufw keeps these until deleted. firewalld: a rich rule per protocol for source
  NET, **runtime only** (no `--permanent`) and in the default zone (no
  `--zone`): a wrong rule is gone at the next reload or reboot, and the window
  says so. Make it permanent yourself if you want that.
- Not tested: a real `pkexec`, `ufw` or `firewall-cmd` run by the author (the unit
  tests use a fake runner and never call them); a desktop with no polkit agent;
  firewalld at all, including whether the rich rule syntax and the default zone
  suit your setup; nftables or iptables without ufw, or any other firewall
  (nothing is shown there); IPv6; a machine where ufw's service is active but ufw
  is disabled (the buttons appear and the rule would be added anyway); a VPN or
  a default route on a non-private network (no buttons).

Tried on 16 Dec 2026 with one iPhone, through the receiver's checkbox, on this
Ubuntu 24.04 Wayland machine: OpenPlay showed the PIN, the iPhone paired and
mirrored, and audio and video played, a little laggy. The log showed about 15
video packets a second and repeated `qos` and warning messages from the
`xvimagesink` picture window; the cause of the lag was not found. One device,
one run: no Mac, no other iPhone, no other machine.
Nothing here was tried with an iPhone or a Mac: no Apple device mirrored.

## Findings (UxPlay 1.73.7, `uxplay -h`, `uxplay.cpp`, `lib/`)

| Question | Answer |
|---|---|
| Name | `-n name`. `-nh` leaves `@hostname` off. |
| Can its video go into OpenPlay's egui window? | **No, not without changing UxPlay.** Video goes to a GStreamer sink inside UxPlay's own process (`-vs`, default `autovideosink`), which opens its own window. `-vrtp "<rtph264pay ! udpsink ...>"` sends the decoded video out as RTP, and `-vdmp` writes it to a file, but OpenPlay's window paints `VideoFrame`s from its own `ReceiverPipeline`; feeding it from a UDP RTP stream would be a new pipeline, a port, and audio on a separate path (`-artp`). It was not built. The fallback of step 2 in the issue is what exists: UxPlay's own window. |
| Fullscreen | `-fs` (X11, Wayland, VAAPI, D3D, kms). The window passes it. |
| No window, for a smoke test | `-vs 0` (audio only, no video window) and `-as 0` (no audio). Both together print `video_disabled`, `audio_disabled`. |
| PIN | `-pin` (random 4 digits per authentication) or `-pin nnnn`. Applies to a device which has not connected before. Logged as `*** CLIENT MUST NOW ENTER PIN = "dddd" AS AIRPLAY PASSWORD` (`lib/raop_handlers.h`), and also drawn as ASCII art. |
| Registration | `-reg [file]` keeps a list of PIN-registered devices. **Without `-reg`, `check_register` returns true for any key** (`uxplay.cpp`), and `raop_handler_pairverify` (`lib/raop_handlers.h`) calls it, so on reading the source a device which UxPlay has seen before can pass pair-verify with no PIN. Also, the server key comes from the MAC address by default, so the device's trust of UxPlay survives restarts. With `-reg`, the list is read at start and checked at pair-verify. The supervisor passes `-reg /dev/null`: the real binary accepted it (no file was created in the throwaway HOME, it started and exited 0 on SIGTERM), the list at start is empty, and UxPlay adds a device to the in-memory list when it registers it (`register_client`, at SETUP, writing to `/dev/null`). So on reading the source only devices registered during this run are accepted. **Not established:** no Apple device was used, so the PIN was never seen to be asked, enforced, or skipped. It is not shown to be enforced. Even with `-reg`, within one run a device which typed the PIN is not asked again. |
| Per-connection approval hook | **None.** `report_client_request` (`uxplay.cpp`) logs `connection request from NAME (MODEL) with deviceID = ID` and decides at once from `-restrict` / `-allow` / `-block`, which are fixed lists given at start. There is no callback, pipe, signal or socket by which another program says yes or no later. `-pw` with no password asks for a new PIN at every connection, which is the nearest thing, but it is UxPlay's PIN, not an Allow. |
| Connect log line | `connection request from NAME (MODEL) with deviceID = ID` (INFO). `raop_rtp_mirror starting mirroring` (INFO). |
| Disconnect log line | Only `*** ERROR lost connection with client (network problem?)` and `raop_rtp_mirror->running is no longer true` are INFO. A normal disconnect (`conn_destroy`) logs only with `-d`, which also prints packet data, so it is not used. |
| Output buffering | **UxPlay prints with `printf` to stdout.** Piped, stdout is fully buffered: a run printed 0 bytes after 1.5 s, and 242 bytes with `stdbuf -oL`. The supervisor wraps with `stdbuf -oL`. macOS has no `stdbuf` and was not shown to work, so the feature is compiled for Linux only (`cfg(target_os = "linux")`), and the switch is drawn only where `stdbuf` is found. |
| Startup files | `~/.uxplayrc`, `~/.config/uxplayrc` and `$UXPLAYRC` are applied first and could remove the PIN. `-rc /dev/null` replaces them (seen: `UxPlay: reading configuration from /dev/null`, while `UXPLAYRC` pointed at a file with `vs 0`). The supervisor also removes `UXPLAYRC` from the child's environment. |
| Ports and mDNS | Default ports are not fixed unless `-p` is given. With `-p 47000` it listed on TCP 47001 (and 47000/47002, UDP 47000-47002; only 47001 was seen in `ss`). It registers `_raop._tcp` and `_airplay._tcp` through `libdns_sd` (the Avahi compatibility library on this machine). **`avahi-browse` is not installed here, so the advertisement itself was not looked at: UNVERIFIED.** It uses a MAC address as device id (`using system MAC address ...`), and `-m` sets another. |
| SIGTERM | Handled (`sigterm_callback` quits the main loop). Seen: prints `Stopping RAOP Server...` and exits with status 0, in under a second. |

## What was run

Throwaway `HOME` and `XDG_CONFIG_HOME` in the scratchpad, `-n OpenPlayProbe -nh -vs 0 -as 0 -pin 1234 -p 47000`, started by this session and ended by `kill -TERM <its pid>`:

```
UxPlay 1.73.7: An Open-Source AirPlay mirroring and audio-streaming server.
video_disabled
audio_disabled
using network ports UDP 47000 47001 47002 TCP 47000 47001 47002
using system MAC address 98:46:0a:99:81:f4
Initialized server socket(s)
Stopping RAOP Server...
```

Exit status 0 after SIGTERM, and no `uxplay` process was left. Under `timeout 5` the status is 124, which is `timeout`'s own, not UxPlay's.

## What was built

`crates/apps/openplay-receiver/src/uxplay.rs` (Linux only) and the switch in `src/window/apple.rs` on the waiting page. Off at every start; the switch is drawn only if a binary is found (`$OPENPLAY_UXPLAY` as an absolute path, then next to the executable, then, in a debug build only, `target/uxplay/uxplay` of the source checkout; a relative path is never run). It starts UxPlay with `-fs` (its own fullscreen window) and shows UxPlay's PIN on the receiver screen.

## What this does and does not protect

- It is **not** the OpenPlay gate. `net/gate.rs`, Allow, the 6-digit code and `PROTOCOL_VERSION` are untouched and do not apply to Apple devices.
- The intent is a 4-digit PIN, shown only on the waiting page, for any device not registered during this run (`-pin -reg /dev/null`). **That this is enforced is not shown**: it rests on reading UxPlay's source, with no Apple device to try it. The screen says so.
- It does **not** ask a person before a device which has typed the PIN connects again during the same run, and cannot: see "Per-connection approval hook".
- The PIN is logged by UxPlay when a device starts pairing, before the "connection request" line. The window takes a PIN while idle or requested, drops it at the next request, at mirroring and at a disconnect, and takes none while mirroring. It is drawn only on the waiting page, not while an OpenPlay session fills the window.
- The status line is "last seen", not live: UxPlay does not always log that a device left, so "mirroring" may be out of date.
- The device name shown is chosen by the device. It is cleaned and cut at 40 characters, but it is still an unauthenticated name.
- Anyone on the network can reach UxPlay's ports while the switch is on. The screen says so.
- If the receiver dies without a clean exit (a crash, SIGKILL), a small `sh` guard holding the other end of a pipe sees it close and sends UxPlay SIGTERM (SIGKILL after 3 s). Tested by closing the pipe, not by killing the receiver.
- Known, not fixed: stopping the switch waits up to 3 s for UxPlay on the window thread, so the window can freeze that long.

## Decision for the owner

Whether "PIN once per run, then trusted until the switch is turned off" is acceptable for Apple devices on a smart board. The alternative that would give a real Allow each time is a new pipeline fed by `-vrtp`/`-artp` plus a local-only gate in front of UxPlay (for example a firewall rule), or a change to UxPlay, which `third_party/` forbids. Neither was built.
