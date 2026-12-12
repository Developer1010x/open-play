# Quick Send

Send files and folders to a nearby device.

**Status: Not built.**

Not built. The receiver must press Allow for each transfer, and say where it saves. Never saves outside the chosen folder.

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
