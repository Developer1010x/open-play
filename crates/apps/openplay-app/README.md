# openplay-app

The PC app, binary `openplay`. The first start asks what you
want to do (share this screen, or show another one here); after that it opens on the
page used last. The window has:

- **Share** — the sender (`openplay-sender` library): cast to up to 5 receivers.
- **Receive** — the receiver (`openplay-receiver` library): show up to 5 senders.
- **More** — Remote view, Settings, Keyboard shortcuts, Help and About OpenPlay (what it is, the ways to connect, the features and where each works; the text is in `openplay-ui`). Remote view is view-only VNC (`openplay-vnc`), never tried against a real
  server ([design note](../../../docs/vnc-design.md)).

Receiving is off till you press **Start receiving**, so a computer is not visible
to the network just because the app is open.

**Quick Send from other programs** (Settings, off by default) lets a program on
the same computer ask to send files to an OpenPlay receiver. You are asked each
time in this window. Tested in one process only, never with a real helper
program ([docs/local-send.md](../../../docs/local-send.md)).

Smart boards and TVs use the `openplay-receiver` binary, which only receives.

```bash
cargo run -p openplay-app
```

## Pictures and layout tests

`src/layout_tests.rs` draws every page with made-up data at six window sizes, three
scales, both control sizes and two text sizes, and fails if something is cut off, two
controls overlap, the main button is out of sight, a first page has a technical word or
Tab misses a control. `examples/ui_shots.rs` saves pictures of the same pages.

## Command line

`list` and `cast` work without opening the window, for scripts and hotkeys.
`openplay view [address]` opens the Remote view window. `--config`, `--name` and
`--pick-screen` are accepted with every command.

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
  pinned: the code proves who answered, the same as **Not listed?** in the
  window.
- Logs go to stderr at warning level (`RUST_LOG` changes it); stdout has only
  the list or the cast's status lines. The exit code is 0 when the cast ended
  or was stopped, 1 when it failed.
- Not yet: `openplay stop`, Wi-Fi Direct Miracast, and the window's quality,
  crop, sound and second-screen options.
