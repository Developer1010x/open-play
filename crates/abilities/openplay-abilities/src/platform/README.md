# crates/abilities/openplay-abilities/src/platform

One small trait per OS service an ability needs, so the rules can be run against fakes on any machine.

| Name | What it holds |
|---|---|
| `mod.rs` | The traits, the types they share, and a table of which trait has a real implementation. |
| `fake.rs` | In-memory stand-ins that record what they were asked to do and apply the same input checks as the real ones. |
| `linux.rs` | Linux implementations: XDG desktop portals, the desktop's notification service on D-Bus, and sysfs. |
| `input_map.rs` | Touch control on macOS and Windows, the parts with no system call: where the pointer goes, which button and key an event names, what is never played. Tested on every system. |
| `macos.rs` | macOS notifications for Notice Sync: `/usr/bin/osascript` with a fixed script and the texts as arguments. Touch control: `CGEventPost`, only with the Accessibility permission; on one Mac on 29 December 2026 a tablet's swipes moved the pointer, nothing else was tried. Pick Up: `/usr/bin/open` with the link as its one argument; not run yet. |
| `windows.rs` | Windows notifications for Notice Sync: WinRT toasts with the texts set through the XML DOM. Touch control: `SendInput` on the primary screen. Pick Up: `ShellExecuteExW`. Never run on a Windows computer by a person. |

Module list: [../README.md](../README.md).
