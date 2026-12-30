# openplay-nekodrop-plugin

A plugin for NekoDrop, a Windows app that receives files from other makes of device (an iPhone's AirDrop among them). With the plugin, the OpenPlay receivers on your network show up in NekoDrop as devices, and a file you have in NekoDrop can be passed on to one of them.

It is a bridge between two line protocols and nothing else. It finds no receiver and sends no file by itself: the OpenPlay app on the same PC does both.

```text
NekoDrop  <- JSON lines on stdin/stdout ->  this plugin  <- 127.0.0.1 ->  OpenPlay app  <- Quick Send ->  receiver
```

## Status

**Never run under NekoDrop, and never run on Windows.** It is written from NekoDrop's plugin documentation and tested in one process on other systems: the plugin between two pipes that stand in for NekoDrop, against a real endpoint of `openplay-local-send` (`cargo test -p openplay-nekodrop-plugin`). The package script has not been run by a person either. Nothing is published: no release holds the plugin and it is in no store.

Not known, because the documentation does not say and nothing was tried:

- whether NekoDrop gives the `id` of a send as text or as a number (the plugin takes either and gives it back unchanged);
- whether `files` is always a list of paths as text (anything else is answered with a failed send);
- what NekoDrop shows for `model` (the plugin says `OpenPlay`);
- whether NekoDrop's sandbox lets the plugin read a file as the documentation describes.

## What it does

- `config`: takes the token and the port from the plugin's settings. The token is a `secret` setting, which NekoDrop keeps encrypted for the Windows user. The plugin reads it from nowhere else, writes it nowhere and logs nothing of it.
- `look`: asks OpenPlay for its receivers. Each becomes a `peer`, and a `peer_gone` when it leaves or OpenPlay is closed. Only names cross: OpenPlay tells a helper program no address.
- `send`: opens the files NekoDrop names, for reading only. A folder, a link or anything that is not a plain file is refused, as are more than 100 files or more than 2 GiB together. It then asks OpenPlay, **which asks you in its own window, every time**. Only after you press Send there do the bytes go to OpenPlay, a piece of at most 256 KiB at a time. The receiver then asks its own user as for any Quick Send (Allow, the code).
- The result comes back as NekoDrop's `sending`, `sent`, `declined` (you pressed "Do not send" in OpenPlay), `cancelled` or `failed` with a sentence that says why.
- `cancel` takes a send back. `quit`, or NekoDrop closing the plugin's stdin, ends the plugin and with it whatever was open.
- If OpenPlay is not running, or "Quick Send from other programs" is off there, a send fails with a sentence that says so, and the plugin goes on. While a NekoDrop panel is open it tries again by itself: after 1 second, then twice as long each time, up to 30 seconds.

Lines it does not know are passed over. A line over 4 MiB is skipped whole. Its stdout holds nothing but the three events above; its log (stderr, which NekoDrop keeps) holds fixed sentences with no file name, no token and no address.

It asks NekoDrop for two permissions: `send-files` (show devices and be sent files) and `local-apps` (connect to a program on this PC over 127.0.0.1). It opens no port, receives nothing and needs no internet. `local-apps` needs NekoDrop 2.8.0.

## Installing it

Not tried. By NekoDrop's documentation:

1. On Windows, build and pack:
   ```powershell
   cargo build --locked --release -p openplay-nekodrop-plugin
   ./packaging/windows/pack-nekodrop-plugin.ps1
   ```
   This writes `dist\org.openplay.quick-send-<version>.nekoplugin`.
2. Double-click the file, or install it from a file in NekoDrop's settings. NekoDrop shows the permissions and marks it "not reviewed".
3. In the OpenPlay app: **Settings**, "Quick Send from other programs", switch it on, **Copy**.
4. In NekoDrop, in the plugin's settings, paste into "Token from OpenPlay". Change the port only if you changed `local_send_port` in OpenPlay.

What the token allows, and what it cannot keep out, is in [docs/local-send.md](../../docs/local-send.md).

## Licence

This is OpenPlay's own code, under OpenPlay's licence (GPL-3.0-or-later). NekoDrop is GPL-2.0-only. No code of NekoDrop is used here: not its plugin SDK, not its sample plugin, and `plugin.json` is written from the documented format. The plugin is a program of its own that NekoDrop starts, and the two talk only through NekoDrop's documented plugin protocol, lines of JSON on two pipes.

## Files

| Name | What it holds |
|---|---|
| `plugin.json` | The manifest NekoDrop reads: id, version, the program to start, the two permissions, and the settings (token and port). |
| [`src/`](src/README.md) | The program. |
| [`tests/`](tests/README.md) | The tests in one process. |

Project overview: [the repo root README](../../README.md).
