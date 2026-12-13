# Shared Keyboard and Mouse: threat model

Card #90. EXPERIMENTAL, off by default, GNOME, v0.3.0-beta. This is a
condensed STRIDE table. "This slice" means the pure logic in
`crates/abilities/openplay-abilities/src/input/`, which is built and
unit-tested with a fake injector. "Later" means the portal and transport slice,
which does not exist. Nothing here has run on a real desktop.

## Threats and controls

| # | Threat | Control | Slice |
|---|---|---|---|
| 1 | A cast approval or "remember this device" turns on typing | `Ability::Input` is session-only (`allows_always` false); a Cast or Link grant leaves Input unasked; `Scope::Always` for Input is refused; Stop clears the grant | This |
| 2 | A second connection claims the first one's device id | Authority is a receiver-minted `SessionToken` plus `Epoch`, never the sender's id string; other token or epoch is dropped; an existing grant for a different token starts no session | This (the transport must mint the token from the real connection id: later) |
| 3 | Typing starts before the person can see it | States Idle, Prompted, Starting, Active, Suspended, Ended; Active only after grant, backend Ok and indicator drawn; no indicator means no session; Ended is terminal for its epoch | This |
| 4 | A second device takes over | One slot; second request gets `Busy`, never replaces; ending one device never ends another's grant | This |
| 5 | Input lands in a consent prompt | A prompt open (abilities, or the cast prompt flag the app sets) suspends: keys released, events dropped, resume after close | This (app must set the cast flag: later) |
| 6 | Stuck or foreign keys | Tracker records only what this session pressed; repeat ignored; unmatched release dropped; held set capped at 32 | This |
| 7 | Keys stay down after an exit | Release-all on disconnect, take-back, revoke, forget, violation, rate limit, watchdog, idle, suspend, injector failure; bypasses grant and limits; an injector error still tries every release | This (does the compositor release keys when the portal session closes: unknown) |
| 8 | A late event follows release-all | One ordered path (`&mut self`, one lock); after an end the slot is empty and later events are dropped | This |
| 9 | Sender vanishes, or a key is left down | Injected-clock watchdog: held keys with no accepted input event for 2 s are released even while heartbeats flow (a live link does not mean a key should stay down; the cost is that a deliberate hold longer than 2 s with no other input is released); no heartbeat or event for 10 s ends the session. The sender also sends releases when it stops capturing (`SenderInput::release`). A session stuck Starting for 60 s ends. A waiting prompt has no timeout; it ends only if it vanishes from `Abilities`. All of it only restricts | This (heartbeat on the wire: later) |
| 10 | The person cannot get control back | Take-back from any state, idempotent, never blocked; the chord Ctrl+Alt+Shift+Esc is detected in any order on the inbound stream, is not forwarded, and the held cap cannot hide it; old epoch dropped; a re-ask needs a fresh prompt | This for the logic. **NOT BUILT: the receiver-local chord and tray path.** The chord seen here is the other device's keyboard; the person at this computer has only the Stop button until the app wires `take_back()` to a button, the tray or a portal shortcut |
| 11 | The indicator lies or is spoofed | A pure function of session state; the only text is the checked sender name, marked "(name chosen by the sender)" | This (drawing it: later) |
| 12 | Dangerous keys, chords, bad numbers | Key allowlist (deny by default); chord blocklist in either press order (Ctrl+Alt+Delete, Ctrl+Alt+Backspace, Ctrl+Alt+keypad dot, Ctrl+Alt+F1..F12, Super+L; a key already held is released if a later modifier completes the chord; power, sleep, wake, suspend, rfkill, SysRq never); codes must fit `i32` before any cast; buttons in the mouse range; NaN or infinite motion or scroll ends the session; finite values clamped per event and per tick; relative motion only | This |
| 13 | Flooding | Fixed-window budgets for motion, keys and buttons; motion coalesces; excess motion and scroll is dropped and counted, and ends the session only after 3 windows in a row over budget; a key or button flood ends it at once; release-all with every end; take-back and release-all bypass | This |
| 14 | Re-ask spam after Deny or any abnormal end | Per device and ability cool-down, doubling from 5 s to 1 h, after a Deny and after every end except a plain disconnect or a withdrawn question; it only refuses | This |
| 15 | A forgotten open session | Idle limit (default 10 min without an input event) ends the session and grant | This |
| 16 | Keys leak through `Debug` or errors | Manual fixed-text `Debug` on every type holding events, keys, deltas or state; error types carry no payload; no `Display` for events; golden tests | This |
| 17 | Keys leak through logs | The module has no logging; `tests/shared_input_hygiene.rs` scans its source; a marker-digit test checks `Debug` | This |
| 18 | The prompt is read as the wrong direction | Input line reworded: the other device uses its own keyboard and mouse to control this computer and can do anything the person can do here; name marked as the sender's own word | This |
| 19 | The sender sends without a grant | `SenderInput`: Idle, Armed, Capturing, Released; arming needs an `AuthenticatedGranted`; local release needs no round trip | This |
| 20 | Input flows the wrong way | Separate `InboundInput` and `OutboundInput`; the host (with the injector) exists only where `decide(Allow)` ran; receiver-to-sender input is out of scope | This |

## Open decision (not made here)

`docs/roadmap.md` says Shared Keyboard and Mouse is asked "with Allow and then
the 6-digit code". The abilities crate asks Allow only (as for every ability),
and a remembered sender skips the code at pairing. **The owner decides** whether
Input must demand the code again on every request. Whatever is chosen must not
be weaker than the roadmap sentence, and no timer may ever accept.

## Deferred (later portal and transport slice)

- Input never rides signaling (its 50 messages per second cap would drop or
  stall it). Use an ordered, reliable data channel with caps on message size
  and rate; the `ConnectionId` of that connection is the `SessionToken`.
- RemoteDesktop portal: ask only for Keyboard and Pointer, `PersistMode::DoNot`,
  no restore token, no screencast.
- InputCapture needs an EIS client; no `libei` or `reis` dependency exists yet.
- Receiver-side take-back chord or global shortcut: whether GNOME lets an app
  register one is UNKNOWN.
- Tier 3 on GNOME: do Ctrl+Alt+Fn, Ctrl+Alt+Delete and Super reach mutter
  through the portal; does mutter release held keys when the portal session
  closes; does GNOME show its own remote-control indicator.
- Tier 4, two machines: pull the cable with a key held; take-back while the
  sender is flooding.
- Not in this slice: sender-side local chord detection, persistence of
  cool-downs across restarts, wiring into either app.

## Policy notes

- The Super key and Alt+F2 stay allowed on purpose. A person who allows
  control can do anything they can do here; only chords that leave the session
  or the machine (VT switch, Ctrl+Alt+Delete, lock, power keys) are blocked.
- A cancelled call cannot leave a dead session: the slot is freed and the
  grant stopped before any release is played, and unplayed releases are kept
  and played by the next call.
- A refused release is reported (`Outcome::ReleaseFailed`,
  `InputHost::release_failed`) so the app can tell the person to check for a
  stuck key. It carries no key.
