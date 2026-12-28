# data

Desktop integration files for Linux: menu entries, AppStream metadata, the icon, and the D-Bus policy Wi-Fi Direct needs. The packaging installs them one by one, by name.

| Name | What it holds |
|---|---|
| `org.openplay.OpenPlay.desktop` | Menu entry for the PC app (`Exec=openplay`). |
| `org.openplay.OpenPlay.Receiver.desktop` | Menu entry for the receiver (`Exec=openplay-receiver`). |
| `org.openplay.OpenPlay.metainfo.xml` | AppStream metadata: the app id, licences, summary and description that software centres show. |
| [`autostart/`](autostart/README.md) | An XDG autostart entry for the receiver, shipped as an example. |
| [`dbus/`](dbus/README.md) | The D-Bus system policy for reaching wpa_supplicant. |
| `icons/` | The app icon in the hicolor theme layout ([`hicolor/scalable/apps/`](icons/hicolor/scalable/apps/README.md)) and its colour variants ([`variants/`](icons/variants/README.md)). |

Installed by `packaging/build-deb.sh` and `flatpak/org.openplay.OpenPlay.yml`; `packaging/build-dmg.sh` reads the icon.

See [../README.md](../README.md) for the project, and [`docs/packaging.md`](../docs/packaging.md) for where each file is installed.
