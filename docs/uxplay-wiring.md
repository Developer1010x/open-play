# Wiring UxPlay into the receiver (#98, B7)

What was checked, what was built, and what is not true. UxPlay is
`third_party/uxplay/` v1.73.7, kept unmodified in the tree, built by
`scripts/build-uxplay` from a copy with `patches/uxplay/0001` to `0003` applied
(see `third_party/README.md`), so the binary is a modified UxPlay. Without 0001,
1.73.7 refuses every PIN pairing ("client_proof_len 20 invalid"); without 0003,
the PIN stops nobody (see "The PIN is enforced only with patch 0003").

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
No Mac and no second iPhone has been tried. The iPhone runs of 22 Dec 2026 are under "The code" below.

## Findings (UxPlay 1.73.7, `uxplay -h`, `uxplay.cpp`, `lib/`)

| Question | Answer |
|---|---|
| Name | `-n name`. `-nh` leaves `@hostname` off. |
| Can its video go into OpenPlay's egui window? | **No, not without changing UxPlay.** Video goes to a GStreamer sink inside UxPlay's own process (`-vs`, default `autovideosink`), which opens its own window. `-vrtp "<rtph264pay ! udpsink ...>"` sends the decoded video out as RTP, and `-vdmp` writes it to a file, but OpenPlay's window paints `VideoFrame`s from its own `ReceiverPipeline`; feeding it from a UDP RTP stream would be a new pipeline, a port, and audio on a separate path (`-artp`). It was not built. The fallback of step 2 in the issue is what exists: UxPlay's own window. |
| Fullscreen | `-fs` (X11, Wayland, VAAPI, D3D, kms). The window passes it. |
| No window, for a smoke test | `-vs 0` (audio only, no video window) and `-as 0` (no audio). Both together print `video_disabled`, `audio_disabled`. |
| PIN | `-pin` (random 4 digits per authentication, 1 to 9999, `random_pin` in `lib/pairing.c`) or `-pin nnnn` (1 to 9999: `get_value` in `uxplay.cpp` refuses 0000 and UxPlay exits). Applies to a device which has not connected before. Logged as `*** CLIENT MUST NOW ENTER PIN = "dddd" AS AIRPLAY PASSWORD` (`lib/raop_handlers.h`), and also drawn as ASCII art. A fixed code is never cleared by a wrong guess (`raop_handler_pairsetup_pin` clears only a random one), and UxPlay has no limit on guesses: a wrong code answers `470 Client Authentication Failure` and logs `Client Authentication Failure (client proof not validated)`. A bare `-pin` after `-rc FILE` keeps the file's number (`parse_arguments` sets the number only if the next word does not start with `-`). |
| Registration | `-reg [file]` keeps a list of PIN-registered devices. **Without `-reg`, `check_register` returns true for any key** (`uxplay.cpp`), and `raop_handler_pairverify` (`lib/raop_handlers.h`) calls it, so on reading the source a device which UxPlay has seen before can pass pair-verify with no PIN. Also, the server key comes from the MAC address by default, so the device's trust of UxPlay survives restarts. With `-reg`, the list is read at start and checked at pair-verify. The supervisor passes `-reg /dev/null`: the real binary accepted it (no file was created in the throwaway HOME, it started and exited 0 on SIGTERM), the list at start is empty, and UxPlay adds a device to the in-memory list when it registers it (`register_client`, at SETUP, writing to `/dev/null`). So on reading the source only devices registered during this run are accepted. **Not established:** no Apple device was used, so the PIN was never seen to be asked, enforced, or skipped. It is not shown to be enforced. Even with `-reg`, within one run a device which typed the PIN is not asked again. |
| Per-connection approval hook | **None.** `report_client_request` (`uxplay.cpp`) logs `connection request from NAME (MODEL) with deviceID = ID` and decides at once from `-restrict` / `-allow` / `-block`, which are fixed lists given at start. There is no callback, pipe, signal or socket by which another program says yes or no later. `-pw` with no password asks for a new PIN at every connection, which is the nearest thing, but it is UxPlay's PIN, not an Allow. |
| Connect log line | `connection request from NAME (MODEL) with deviceID = ID` (INFO). `raop_rtp_mirror starting mirroring` (INFO). |
| Disconnect log line | Only `*** ERROR lost connection with client (network problem?)` and `raop_rtp_mirror->running is no longer true` are INFO. A normal disconnect (`conn_destroy`) logs only with `-d`, which also prints packet data, so it is not used. |
| Output buffering | **UxPlay prints with `printf` to stdout.** Piped, stdout is fully buffered: a run printed 0 bytes after 1.5 s, and 242 bytes with `stdbuf -oL`. This no longer matters: OpenPlay reads no output, only the event descriptor of patch 0002, which is written with `write(2)` and is not buffered. Earlier, the supervisor wrapped UxPlay with `stdbuf -oL` and the switch was drawn only where `stdbuf` was found; neither is needed now. The feature is still compiled for Linux only (`cfg(target_os = "linux")`): it was never tried on macOS. |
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

**Beside it (23 Dec 2026):** OpenPlay's own Rust receiver is a second switch
on the same page, off at every start, behind OpenPlay's Allow and a 4-digit
code (`docs/airplay-rust-receiver.md`, slice 8). Only one of the two switches
can be on. UxPlay stays the default until an iPhone has been tried with the
Rust receiver; nothing below changed.

`crates/apps/openplay-receiver/src/uxplay.rs` (Linux only) and the switch in `src/window/apple.rs` under "More" on the waiting page. Off at every start; the switch is drawn only if a binary is found (`$OPENPLAY_UXPLAY` as an absolute path, then next to the executable, then, in a debug build only, `target/uxplay/uxplay` of the source checkout; a relative path is never run). It starts UxPlay with `-fs` (its own fullscreen window).

### The code (22 Dec 2026)

UxPlay's own code, a new one for each try (`-pin` alone), was refused twice by a real iPhone (iOS AirPlay/1005.13.1); a run with a fixed code (`-pin NNNN`) was accepted and mirrored. So OpenPlay picks a code from the system's random source, 0001 to 9999, for each run of UxPlay. It goes in a new file in `$XDG_RUNTIME_DIR` (else the temporary directory), mode 0600, holding only `pin NNNN`, removed when UxPlay stops. The command line is `-rc FILE -n NAME -nh -reg /dev/null -p 47000 -fs`: the code is never on the command line, which other users can read, and there is no bare `-pin` (with no file read, a bare `-pin` leaves `raop->pin` at 0, and `raop_handler_pairsetup_pin` then uses code `0000` for a device which skips pair-pin-start).

### Events: never from UxPlay's output

UxPlay prints text chosen by the connecting device to stdout, unescaped and before any PIN check: `raop_handler_pairsetup_pin` logs every request header (`request header: %s`) and the plist `user` string (`pair-setup-pin:  device_id = %s`) at INFO, and `report_client_request` logs the device's name and model. `logger_log` and `log()` in `uxplay.cpp` print them with `vprintf`, so a newline in them starts a new line, and a device can print any exact line, such as `raop_rtp_mirror starting mirroring`, `*** ERROR lost connection with client`, or `*** CLIENT MUST NOW ENTER PIN = "1234"`. An earlier version of this supervisor parsed those lines, so a device could reset the wrong-code count with a fake leave, shorten the wait with a fake mirroring, or put a code of its choosing on the screen.

So OpenPlay reads nothing from UxPlay's output: stdout and stderr go to `/dev/null`, and no device name is shown (none reaches OpenPlay by a path a device cannot write to). Events come from `patches/uxplay/0002-openplay-event-channel.patch` (GPL-3.0, as UxPlay; see `third_party/README.md`), applied by `scripts/build-uxplay` after 0001. With `$OPENPLAY_EVENT_FD` set, UxPlay writes fixed tokens, one `write(2)` each, to that descriptor: `ready pin NNNN` (after the RAOP server started), `refused no-fixed-pin` (no fixed PIN given: it exits before serving), `pin-requested`, `pair-failed` (every 470 from pair-setup-pin), `pair-ok`, `mirror-start`, `mirror-end`. No client text is ever written there. OpenPlay gives UxPlay the write end of a pipe as its fd 0 (`OPENPLAY_EVENT_FD=0`), so no unsafe code or new dependency is needed, and only OpenPlay holds the read end. First thing in `main`, the patch moves it to a close-on-exec descriptor and puts `/dev/null` on fd 0, so no program UxPlay starts (GStreamer's plugin scanner) keeps the pipe open. Checked on macOS with the patched build: `lsof` showed fd 0 as `/dev/null` and the pipe on fd 3, and the pipe reached end of input 0.00 s after SIGKILL. OpenPlay also waits at most 2 s for its reader thread after UxPlay is gone. The code file is removed as soon as UxPlay confirms the code (it reads the file only at start), and code files left by an OpenPlay that was killed are removed when the receiver starts. Anything on that descriptor which is not exactly one of these tokens is ignored.

### The PIN is enforced only with patch 0003

UxPlay 1.73.7 does not enforce its own PIN. `lib/raop.c` hands `SETUP`, `RECORD`, `/fp-setup`, `SET_PARAMETER`, `GET_PARAMETER`, `FLUSH`, `TEARDOWN`, `/feedback` and `/audioMode` straight to their handlers on any connection. The only check, in `raop_handler_setup` (`lib/raop_handlers.h`), is `!conn->authenticated && raop->callbacks.passwd`, for the password of `-pw`, which `-pin` does not set. So a client which never paired could set up a stream. UxPlay's password mode (`-pw`) was not chosen: its digest check is in the first `SETUP` only, so it would need the same gate on every other request, plus the iPhone shows a password field rather than the PIN entry that was tried on a real iPhone.

`patches/uxplay/0003-openplay-require-pairing.patch` (LGPL-2.1-or-later, as the `lib/` files it changes): while a PIN is set, a connection is marked verified only when pair-setup-pin step 3 succeeds on it, or when pair-verify step 2 succeeds for a key that step 1 found among the keys registered in this run. Until then it is served only `GET /info`, `OPTIONS`, `/pair-pin-start`, `/pair-setup-pin` and `/pair-verify`; anything else gets `470`. Legacy `/pair-setup` (no PIN) is never served. Step 3 is accepted only straight after a step 2 that passed on the same connection, with a 32-byte key and 16-byte tag: without step 2 the SRP session key is all zeros, so anyone could make a tag that passes. It also returns an error instead of crashing (SIGSEGV) on step 2 or 3 with no step 1, and on step 2 with A = 0 mod N.

Also in 0003, from a security review of the first version:

- **Pair-verify trusts only keys paired in this run.** Without `-reg`, UxPlay's `check_register` accepts any key, so a self-made ed25519 key could pair-verify and be treated as paired. When OpenPlay runs it (`$OPENPLAY_EVENT_FD` set), UxPlay refuses to start without `-reg` (`refused no-registration-list`), and never loads keys from the register file, so a key from an older run, or from `~/.uxplay.register`, is not trusted. OpenPlay passes `-reg /dev/null`.
- **An unpaired client cannot keep others out.** UxPlay serves one RAOP connection and answers every other device `409`; any request with a `CSeq` used to take that slot. Now a connection takes it only once paired, a connection is closed after a request the gate refused, and when all 12 connection slots are taken the oldest connection that never became RAOP, AirPlay or HLS is closed. A device that floods connections can still get in the way of others: that is true of any service on a LAN.
- **A failed step 1 is no longer counted as a wrong code.** UxPlay 1.73.7 makes a random 16-byte salt and a 256-byte verifier at pair-setup-pin step 1 and fails the step (`failed to create user, err = -3`, answered `470` and so reported as `pair-failed`) when either has a leading zero byte, about 1 time in 128. With UxPlay at `-d`, both proof runs that showed 4 `pair-failed` for 3 wrong codes had that line on step 1 of an ordinary round; 1000 step-1 requests failed 8 times with the round-4 build. That also broke a real pairing as often. 0003 now makes a new salt and verifier instead (padding would change the salt the verifier was computed from); 1000 step-1 requests then failed 0 times.
- Two leaks are fixed (a bad proof length; A = 0 mod N). Patch 0002 now exits (`refused no-dev-null`) rather than leave fd 0 free if `/dev/null` cannot be opened.

**Second crafted-client proof (22 Dec 2026, loopback, `cryptography` package for X25519, ed25519 and AES; no Apple device).** Against the first 0003: started without `-reg`, a fresh key's pair-verify passed (`200`, 96-byte reply, `200`) and `SETUP` then got `200`; with the key placed in the register file, the same; a client holding `OPTIONS` open made a second device's `pair-pin-start` get `409`; and with 12 idle sockets open a further device got no answer. With the current 0003, all 28 checks passed: no `-reg` gives `refused no-registration-list` and exit 1, both keys get `SETUP` `470`, and the second device's `pair-pin-start` and step 1 get `200` in all three cases. Not shown: a full, correct PIN pairing followed by `SETUP` (the client has no SRP-6a), and a remembered device's pair-verify; those need an iPhone.

**Crafted-client proof (22 Dec 2026, macOS, loopback, no Apple device).** A local Python script (standard library only, not committed) starts the real UxPlay binary with code 4821 and sends crafted requests. Built with 0001 and 0002 only: 11 session requests on a connection that never paired were all answered `200`, and four of the out-of-order pairing steps crashed UxPlay (exit -11, SIGSEGV). Built with 0001 to 0003: all 21 checks passed (every one of those requests `470`, UxPlay alive after each crafted step, three wrong codes answered `470` and reported as `pair-failed`, and `RECORD` after them `470`). Not shown: a crafted step 3 with the forged all-zero-key tag against the unpatched build (the standard library has no AES-GCM); the patched build refuses step 3 without step 2 whatever its content.

### What OpenPlay does with them

- **Off and on keeps the count.** Switching receiving off and on again neither ends a wait for wrong codes nor forgets wrong codes for the code: when the wait is over, UxPlay starts.
- **Our code or nothing.** The code is shown only after UxPlay said `ready pin NNNN` with OpenPlay's digits. Another code, `refused`, or no `ready` within 10 s means UxPlay is stopped, the switch goes off, and the page says to rebuild UxPlay with `scripts/build-uxplay`. An unpatched UxPlay never says `ready`, so it is stopped after those 10 s; during them it serves with whatever it read (the file's code, or, if the file could not be read, no PIN at all), but nothing is shown as ready.
- **Wrong codes.** Counted on the thread that reads the descriptor, in a counter no flood of other events can push out. Wrong codes count against the code across restarts: a restart because a device left keeps the count, and only the stop for wrong codes starts it again. The third wrong code for a code makes that thread kill UxPlay (SIGKILL, under the lock that also guards reaping, so a reused process number is never hit). No guess can be made during the wait: nothing is listening. When the wait ends, UxPlay starts again with a new code. The wait is 2, 4, 8, 16, 32 s, then 60 s for every later round. **Nothing UxPlay reports makes a wait shorter**: it goes back to 2 s only when a wrong code comes 30 minutes or more after the one before. A wait that has started is never moved. The page says "Too many wrong codes. A new code in N s." and counts down.
- **A device leaving.** On `mirror-end`, UxPlay is restarted with a new code, unless a later event (`pin-requested`, `pair-ok`, `mirror-start`) says another device came in: that one is not cut off. A device which disconnects without ever mirroring does not cause a new code.
- **The big code** is drawn in the middle of the waiting page for 2 minutes after `pin-requested`, until `pair-ok` or `mirror-start`. Only OpenPlay's own confirmed code is ever drawn. In room mode it counts as activity, so the dim layer never covers it.
- **Every frame, every page.** The window polls UxPlay on every frame whatever page is shown: while an OpenPlay cast plays, while a prompt is up, and in the PC app also on the Share and Remote view pages (`ReceiverWindow::poll_background`). Turning receiving off in the PC app drops the window, which stops UxPlay and any wait. Not checked: whether the window system still runs frames while the PC app's window is hidden to the tray; if it does not, a restart after a wait, or the 10 s `ready` check, is late (the stop for wrong codes does not depend on frames).

**Guessing, in numbers.** A guesser who never stops gets 3 guesses per round, and a round is at least 60 s in the steady state: at most 3 guesses a minute, 180 an hour, each round against a fresh code from 9,999. Each round succeeds with chance 3 in 9,999: about 1.8% within an hour, 35% within a day, half the time after about 38 hours. Only after 30 minutes with no wrong code does a guesser get the short waits again (15 guesses in about a minute). Guesses already in flight when the third wrong code is read can still be answered; given the round trips of one pairing attempt this is expected to be none or very few, and was not measured. UxPlay's own per-try code has no limit at all: each guess has chance about 1 in 9,999, and the rate is bounded only by the network and the computer (not measured). The price: a guesser can keep UxPlay stopped most of the time, so a real device may wait up to a minute.

**Smoke test of the patched binary (22 Dec 2026, Ubuntu laptop, no Apple device).** Built by `UXPLAY_OUT=... scripts/build-uxplay` into a separate folder (both patches applied), run with a throwaway `HOME`, `-rc FILE` holding `pin 4821`, `-vs 0 -as 0 -reg /dev/null -p 47100`, and `OPENPLAY_EVENT_FD=3` (also once with a pipe on fd 0, as OpenPlay runs it). With no client, the descriptor held only `ready pin 4821` after 4 s. A local Python client, not an Apple device, then sent `pair-pin-start` (200), a `pair-setup-pin` whose binary-plist `user` string was `x` followed by newlines and `raop_rtp_mirror starting mirroring`, `mirror-end`, `*** CLIENT MUST NOW ENTER PIN = "1234" AS AIRPLAY PASSWORD` and `ready pin 1234` (470), and a non-plist `pair-setup-pin` (470). UxPlay's stdout then held those four fake lines as lines of their own (lines 35 to 38 of its output), confirming the injection; the descriptor held `ready pin 4821`, `pin-requested`, `pair-failed`, `pair-failed`, and nothing else. SIGTERM ended it with status 0. Run with `-rc /dev/null` (no PIN), it wrote `refused no-fixed-pin` and exited with status 1 before initialising any server socket. No iPhone, iPad or Mac was used, so a real pairing, a real `pair-ok` or `mirror-start`, and whether iOS still accepts the code through this build, are not shown.

## What this does and does not protect

- It is **not** the OpenPlay gate. `net/gate.rs`, Allow, the 6-digit code and `PROTOCOL_VERSION` are untouched and do not apply to Apple devices.
- A 4-digit PIN picked by OpenPlay for each run of UxPlay, for any device not registered during that run (`-reg /dev/null`), enforced on every request that changes the session by patch 0003 (shown with a crafted client above, not with an Apple device). A real iPhone was asked for a fixed code and accepted it (22 Dec 2026), with an earlier build. The event descriptor, the limits and the restarts were tested with a fake UxPlay, and the patched UxPlay only in the smoke test above: no Apple device was used with them.
- It does **not** ask a person before a device which has typed the PIN connects again during the same run of UxPlay, and cannot: see "Per-connection approval hook". A restart (wrong codes, a mirror ending, switching off) forgets every device.
- The status line ("last seen") comes from the event descriptor, not from output.
- No device name is shown.
- Anyone on the network can reach UxPlay's ports while the switch is on. The screen says so.
- If the receiver dies without a clean exit (a crash, SIGKILL), a small `sh` guard holding the other end of a pipe sees it close and sends UxPlay SIGTERM (SIGKILL after 3 s). Tested by closing the pipe, not by killing the receiver. UxPlay's next event write then also fails (SIGPIPE).
- Known, not fixed: stopping the switch, or a restart after a device left, waits up to 3 s for UxPlay on the window thread, so the window can freeze that long.

## Decision for the owner

Whether "PIN once per run of UxPlay, then trusted until it restarts" is acceptable for Apple devices on a smart board. The alternative that would give a real Allow each time is a new pipeline fed by `-vrtp`/`-artp` plus a local-only gate in front of UxPlay (for example a firewall rule), or a change to UxPlay, which `third_party/` forbids. Neither was built.
