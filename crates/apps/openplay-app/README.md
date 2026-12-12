# openplay-app

The PC app, binary `openplay`. It has two pages in one window:

- **Share** — the sender (`openplay-sender` library): cast to up to 5 receivers.
- **Receive** — the receiver (`openplay-receiver` library): show up to 5 senders.

Receiving is off till you press **Start receiving**, so a computer is not visible
to the network just because the app is open.

Smart boards and TVs use the `openplay-receiver` binary, which only receives.

```bash
cargo run -p openplay-app
```

## Command line

With a command, `openplay` casts without opening the window, for scripts and
hotkeys. `--config`, `--name` and `--pick-screen` work with every command.

```bash
# Look for 3 seconds (or --wait N) and print: name<TAB>protocol<TAB>address
openplay list

# Cast to a receiver by its name (exact, any case) ...
openplay cast --to "Living Room"
# ... or by address; the protocol defaults to OpenPlay
openplay cast --to 192.168.1.20:7290
openplay cast --to 192.168.1.30 --protocol airplay --minutes 30
```

- An OpenPlay receiver still shows **Allow** and a 6-digit code. The command
  line asks for the code on the terminal. From a script, pipe it in
  (`echo 123456 | openplay cast ...`); if no code can be read the cast stops
  with an error.
- Ctrl-C stops the cast cleanly. A second Ctrl-C quits at once.
- A receiver found on the network is pinned to the certificate fingerprint it
  publishes, and refused if it publishes none. One given by address is not
  pinned: the code proves who answered, the same as **Add receiver** in the
  window.
- Logs go to stderr at warning level (`RUST_LOG` changes it); stdout has only
  the list or the cast's status lines. The exit code is 0 when the cast ended
  or was stopped, 1 when it failed.
- Not yet: `openplay stop`, Wi-Fi Direct Miracast, and the window's quality,
  crop, sound and second-screen options.
