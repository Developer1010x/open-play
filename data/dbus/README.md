# data/dbus

The D-Bus system policy that lets OpenPlay talk to wpa_supplicant for Wi-Fi Direct (Miracast).

| File | What it holds |
|---|---|
| `org.openplay.wpa.conf` | A bus policy that allows members of the `netdev` group to send to and receive from `fi.w1.wpa_supplicant1`. Its comments explain why there is no default policy for other users. |

`packaging/build-deb.sh` installs it into `/usr/share/dbus-1/system.d/`.

See [../README.md](../README.md) for the other files in `data/`.
