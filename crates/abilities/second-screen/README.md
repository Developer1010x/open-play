# Second Screen

Another device as an extra monitor.

**Status: The capture side exists (`openplay-capture`, `start_second_screen`) and the sender has the option.**

The capture side exists (`openplay-capture`, `start_second_screen`) and the sender has the option. Not tried with a real cast. Needs input to come back from the receiver to be useful for touch.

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
