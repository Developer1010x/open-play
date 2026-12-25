# Beta (v0.3.0-beta): feature labels (DRAFT)

Cards #105 (N6) and #112 (K7): every feature in the beta gets a label backed by
evidence. This is the table to fill in; it starts from what the repo can prove
today. Label meanings and the PROVEN / PERSON TO CONFIRM rule are in
[go-no-go](../formats/go-no-go.md). Nothing here is signed off. The runs that
fill it in are in [v0.3.0-beta-test-plan.md](v0.3.0-beta-test-plan.md);
`scripts/check-beta-labels` checks the table below in CI.

Runs still owed, all by a person on a real desktop (GNOME and KDE):

| Run | Who | Done |
|---|---|---|
| Pick Up, GNOME | N6 | no: the feature has no transport or window yet (#84, #93) |
| Pick Up, KDE | N6 | no: same |
| Quick Send, GNOME and KDE | N6 | no: built (#179, #180) and in-process tests pass (22 Dec, below); no person's run on either desktop |
| Clipboard, GNOME and KDE | N6 | no: built (#206, #215, #216) and in-process tests pass; no person's run on either desktop |
| Second Screen, GNOME and KDE | K7 | no: on 23 Dec the GNOME probe waited for the portal's dialog, which needs a person ([test table](v0.3.0-beta-test-table.md), SS1) |
| Tray, GNOME and KDE | K7 | partly: GNOME driven over D-Bus on 2026-12-15 (see below) and again on 2026-12-23 at `1c1e57d`, adding Receive off, Settings… and Open OpenPlay ([test table](v0.3.0-beta-test-table.md), TR1-TR5); no person's click, no screenshot, KDE untried |
| Tidy drawings, GNOME and KDE | K7 | no (needs a touch board or a mouse in drawing mode); unit tests `23 passed` on the GNOME laptop, 23 Dec |
| Installer checks (`.deb` clean Ubuntu; macOS DMG, Windows EXE, Flatpak) | K7 | no: CI builds all four, nobody has installed one on a clean machine (see below); the `.deb` was built and inspected on the GNOME laptop on 23 Dec, not installed (no sudo) |

| Feature | Card | Label today | Evidence | Needed to move up |
|---|---|---|---|---|
| Pick Up | #84 | NOT BUILT (logic only) | `link.rs` + 18 tests; no transport, no UI | #93 transport, window prompt, two-machine run |
| Quick Send | #96 | TESTED | Linux GNOME laptop, `d97d4b0`, 22 Dec: `quick_send_loopback` `test result: ok. 3 passed; 0 failed`; `quick_send_transfer` `test result: ok. 30 passed; 0 failed`; RG22 and RG23 OK in `scripts/regression` | Q1-Q8 on two machines, GNOME and KDE |
| Shared Clipboard | #97 | TESTED | CI on `bac16f8` (run 51815795051): the `clipboard::` unit tests and `text_crosses_the_clipboard_channel_both_ways` ok | C1-C6 on real desktops |
| Shared Keyboard and Mouse | #90 | EXPERIMENTAL (logic only) | threat model; 70 + 3 tests on the fake; no portal, no transport | portals, transport, two GNOME machines |
| Sound Only (OpenPlay) | #114 | TESTED | in-process loopback (#131 merged); `SoundSenderPipeline` has no lifecycle test | two machines, real audio |
| Second Screen | #86 | EXPERIMENTAL | capture exists, never cast | a real cast on GNOME |
| Tray / menu bar (Linux) | #88 | TESTED | D-Bus read-back, plus a GNOME run driven over D-Bus (below) | a person clicks it, on GNOME and KDE |
| Tidy drawings | #89 | TESTED | unit tests | touch board |
| Receiving from iPhone/Mac on the desktop | #98 | EXPERIMENTAL | off by default; `CHANGELOG.md` records one iPhone through UxPlay on 16 Dec; OpenPlay's own receiver ran over loopback only (`a_whole_cast_over_loopback` ok) | a real iPhone and Mac on the desktop receiver |
| Reach without a VPN (relay) | #99 | EXPERIMENTAL | off by default; relay tests 20 and 4 passed in CI on `bac16f8`, one process only | two networks |
| Remember receivers added by address | #94 | TESTED | #152; `only_receivers_added_by_hand_are_saved` ok in CI on `bac16f8` | a real restart on a desktop |

**Rule:** a feature that is NOT BUILT or EXPERIMENTAL must not appear in the release
notes as something the user can rely on. `CHANGELOG.md` already says "built, not
tried" for these; keep it that way.

## Installer checks (K7)

What CI has shown, as of 15 Dec 2026. None of this is a person installing and
using the package, so every row stays **EXPERIMENTAL** until one does.

| Package | Card | What CI showed | Label | Needed to move up |
|---|---|---|---|---|
| `.deb` | #107 | Built by the release workflow; its dry run (manual run on `master`) was green. 25 Dec: a local build of the beta installed clean and over 0.2.0 in Ubuntu 24.04 containers, and both windows opened ([go/no-go](v0.3.0-beta-go-no-go.md)) | TESTED (build, install, start) | Install on a real Ubuntu desktop and cast |
| Windows installer | #110 | Built with Inno Setup and the GStreamer MSVC installer; `gst-inspect nice` finds `gstnice.dll`; silent install and uninstall smoke passed | EXPERIMENTAL | Install on a clean Windows 11, cast |
| macOS `.dmg` | #104 | Built on a macOS runner; ad-hoc signed; `codesign --verify --deep --strict` passes; scrubbed-environment `openplay --help` runs. Not notarised, so Gatekeeper will warn | EXPERIMENTAL | Open on a clean Mac (right-click, Open), cast |
| Flatpak | #107 | Built, bundled and installed in CI; `webrtcbin`, `nice`, `x264enc`, `rtph264pay`, `opusenc` and `pipewiresrc` are found inside the sandbox | EXPERIMENTAL | Run on a clean machine; H.264 decode on the receiver is unknown (no ffmpeg-full extension declared) |

These packages are not in v0.2.0. Do not describe any of them as working in the
notes until the "Needed to move up" step has a report behind it.

## Tray on GNOME: run of 2026-12-15 (driven over D-Bus, not clicked by a person)

Machine: Ubuntu 24.04, GNOME Shell 50.1, Wayland, `ubuntu-appindicators` extension
enabled. Release build of `openplay` from master, throwaway config and data
directories. Menu events were sent with `com.canonical.dbusmenu` `Event` calls; no
mouse was used and no screenshot was taken.

| Item | Result |
|---|---|
| Icon | Registered with the GNOME watcher as "OpenPlay", status Active; log "Status icon shown" |
| Menu | Cast to (the receivers found, plus "Open OpenPlay to cast"), Receive (checkmark), Settings…, Open OpenPlay, Quit |
| Receive on | Checkmark turned on, port 7290 opened, mDNS name registered, receiver window created |
| Stop casting… | Does not stop a cast: it asks to raise the window, which Wayland ignores ("Unminimizing is ignored on Wayland") |
| Someone wants to cast — show the prompt | Appeared while a request was waiting at Allow |
| Quit | Exited; the icon left the watcher, port 7290 freed, mDNS unregistered, notifications restored |

Not tested: Receive off, Settings…, Open OpenPlay, how the icon and menu look, a real
click, KDE. Shutdown logs one harmless `ERROR mdns_sd::service_daemon: unregister:
failed to send response: sending on a closed channel`.

Mistake during the run, kept here so nobody repeats it: after Receive was turned on,
the menu was renumbered (this machine joined "Cast to"), and a click on the old id
started a cast to itself. Nobody pressed Allow, nothing was shared, and Quit ended
it. A script that drives the menu must re-read the layout before every click.
