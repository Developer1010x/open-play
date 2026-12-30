# docs/evidence/quick-send-files-only

Quick Send without a cast, tried between running programs on 30 December 2026. Debug builds, throwaway home folders. Allow, the code, the files question and Accept were answered in the receiver's own window each time, by a script pressing its buttons. No screenshots are kept here.

| From | To | Files | Result |
|---|---|---|---|
| `openplay` window, Mac (at `9d2f91d`) | `openplay-receiver`, same Mac | 1, 3 000 000 bytes | Saved, SHA-256 equal, session closed by itself |
| `openplay` window, Mac (at `9d2f91d`) | `openplay-receiver`, Linux laptop (GNOME, Wayland) | a folder nested too deep | Refused by the sender, but only after Allow and the code; fixed after this run |
| `quick_send_probe`, Mac | `openplay-receiver`, Linux laptop | 2, 3 000 022 bytes | Saved, SHA-256 equal |
| `quick_send_probe`, Linux laptop | `openplay-receiver`, Mac | 1, 5 000 000 bytes | Saved, SHA-256 equal; slow, at most 26 s with the wait for Accept, on a 2.4 GHz link where ssh gave about 1.2 MB/s |

`quick_send_probe` (`crates/apps/openplay-sender/examples/`) runs the app's sender code with no window. Not tried: Windows, the Android app, a remembered device, Cancel in the middle, a link lost in the middle.

See [the evidence index](../README.md).
