# Beta (v0.3.0-beta): feature labels (DRAFT)

Cards #105 (N6) and #112 (K7): every feature in the beta gets a label backed by
evidence. This is the table to fill in; it starts from what the repo can prove
today. Label meanings and the PROVEN / PERSON TO CONFIRM rule are in
[go-no-go](../formats/go-no-go.md). Nothing here is signed off.

Runs still owed, all by a person on a real desktop (GNOME and KDE):

| Run | Who | Done |
|---|---|---|
| Pick Up, GNOME | N6 | no: the feature has no transport or window yet (#84, #93) |
| Pick Up, KDE | N6 | no: same |
| Quick Send, GNOME and KDE | N6 | no: not built (#96) |
| Clipboard, GNOME and KDE | N6 | no: not built (#97) |
| Second Screen, GNOME and KDE | K7 | no |
| Tray, GNOME and KDE | K7 | no (KDE: untried; GNOME needs the AppIndicator extension) |
| Tidy drawings, GNOME and KDE | K7 | no (needs a touch board or a mouse in drawing mode) |
| Installer checks (`.deb` clean Ubuntu; macOS DMG, Windows EXE if built) | K7 | no |

| Feature | Card | Label today | Evidence | Needed to move up |
|---|---|---|---|---|
| Pick Up | #84 | NOT BUILT (logic only) | `link.rs` + 18 tests; no transport, no UI | #93 transport, window prompt, two-machine run |
| Quick Send | #96 | NOT BUILT | none | everything |
| Shared Clipboard | #97 | NOT BUILT | none | everything |
| Shared Keyboard and Mouse | #90 | EXPERIMENTAL (logic only) | threat model; 70 + 3 tests on the fake; no portal, no transport | portals, transport, two GNOME machines |
| Sound Only (OpenPlay) | #114 | TESTED once #131 merges | in-process loopback | two machines, real audio |
| Second Screen | #86 | EXPERIMENTAL | capture exists, never cast | a real cast on GNOME |
| Tray / menu bar (Linux) | #88 | TESTED | D-Bus read-back | a person clicks it, on GNOME and KDE |
| Tidy drawings | #89 | TESTED | unit tests | touch board |
| Receiving from iPhone/Mac (UxPlay) | #98 | NOT BUILT | UxPlay is vendored but unwired | wiring, then a real iPhone |
| Reach without a VPN (relay) | #99 | NOT BUILT | none | everything |
| Remember receivers added by address | #94 | NOT BUILT | none | everything |

**Rule:** a feature that is NOT BUILT or EXPERIMENTAL must not appear in the release
notes as something the user can rely on. `CHANGELOG.md` already says "built, not
tried" for these; keep it that way.
