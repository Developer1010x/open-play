# data/autostart

An XDG autostart entry for a board or meeting-room screen that should start the receiver at login.

| File | What it holds |
|---|---|
| `org.openplay.OpenPlay.Receiver.desktop` | Autostart entry that runs `openplay-receiver`. Its own comment says where to copy it (`/etc/xdg/autostart/` for all users, `~/.config/autostart/` for one) and to turn on `room_mode` in `/etc/openplay/receiver.toml`. |

`packaging/build-deb.sh` installs this file under the package's `examples/` documentation folder, not into `/etc/xdg/autostart`.

See [../README.md](../README.md) for the other files in `data/`.
