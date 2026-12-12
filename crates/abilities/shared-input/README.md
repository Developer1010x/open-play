# Shared Keyboard and Mouse

One mouse and keyboard across two computers.

**Status: Not built.**

Not built. Linux: portals `InputCapture` (the computer in front of you) and `RemoteDesktop` (the computer that types). Needs `openplay-link` and `openplay-platform` first. Typing on another computer is the most dangerous ability here, so its permission rules get their own review before any code.

## Rules (all abilities)

- Its own permission: Allow, then the 6-digit code, on the device that is
  affected. Allowing a screen cast never turns this on.
- Off until someone turns it on, with one switch to stop it on both devices.
- Nothing is recorded, logged or sent beyond the local network.
- Built on `openplay-link` (pairing and permissions) and `openplay-platform`
  (one trait per system service), so no `cfg(target_os)` lives here.

This folder is a placeholder for the plan in `docs/restructure-plan.md` and
`docs/roadmap.md`. It is not a crate yet and is not in the workspace. Create the
crate here when the ability is actually built.
