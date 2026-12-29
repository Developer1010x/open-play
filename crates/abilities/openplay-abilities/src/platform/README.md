# crates/abilities/openplay-abilities/src/platform

One small trait per OS service an ability needs, so the rules can be run against fakes on any machine.

| Name | What it holds |
|---|---|
| `mod.rs` | The traits, the types they share, and a table of which trait has a real implementation. |
| `fake.rs` | In-memory stand-ins that record what they were asked to do and apply the same input checks as the real ones. |
| `linux.rs` | Linux implementations: XDG desktop portals, the desktop's notification service on D-Bus, and sysfs. |
| `macos.rs` | macOS notifications for Notice Sync: `/usr/bin/osascript` with a fixed script and the texts as arguments. |
| `windows.rs` | Windows notifications for Notice Sync: WinRT toasts with the texts set through the XML DOM. Never run on Windows by a person. |

Module list: [../README.md](../README.md).
