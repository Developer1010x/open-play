# openplay-abilities

What a paired device may do on this one, who said yes, and the small OS
service traits those abilities will need. Foundation F1 and F4 of the plan
book (issue #83).

> **Status: built.** Both apps use Quick Send and Shared Clipboard. Both use
> the Files grant and the `quick_send` module (`net/files.rs`,
> `casting/openplay/files.rs`): files went between two machines by hand on 30
> December 2026 with no cast running (`docs/evidence/quick-send-files-only/`),
> never during a cast. Both use the Clipboard grant and `clipboard`
> (`net/clipboard.rs`, `casting/openplay/clipboard.rs`), on demand only, run
> only in tests. The rule that a copy marked secret by a password manager is
> not sent is tested here, but the apps cannot see that mark yet
> (`docs/protocols.md`). The receiver also uses `input`, `camera_link` and
> `notice_sync` for touch control, webcam and notices from a phone
> (`net/input.rs`, `net/camera.rs`, `net/notices.rs`). Pick Up (`link`)
> is called by both apps (`net/link.rs`, `casting/openplay/link.rs`), run only
> in tests, in one process. The data channels (F2) and the protocol v3
> messages (F3) are in `docs/protocols.md` (#93). The crate's tests are
> in-process (tier 1/2) with fakes.

## Rules it enforces

| Rule | Where | Test (`tests/consent.rs`) |
|---|---|---|
| A request prompts; nothing is granted until a person answers. No timeout accepts | `Abilities::request`, `decide` | `a_request_prompts_and_grants_nothing_yet`, `deny_grants_nothing` |
| Allow grants that one ability, for this session by default | `Scope::Session` (default), `decide` | `allow_grants_for_this_session_only` |
| Session end clears session grants (only that device's) | `end_session` | `session_end_clears_session_grants` |
| Stop on either device revokes, whatever the scope | `stop` | `stop_on_either_side_revokes`, `always_needs_a_remembered_device_and_survives_the_session` |
| One prompt at a time; a second request gets `Busy` and never replaces it | `request` | `a_second_request_while_a_prompt_is_open_gets_busy` |
| An answer only applies to the prompt it was given for | `PromptId`, `decide` → `Outcome::Stale` | `an_answer_for_another_prompt_changes_nothing` |
| An asker that leaves cannot leave everyone stuck on `Busy` | `withdraw`, `end_session` | `an_asker_that_leaves_frees_the_prompt` |
| "Always" only for `Link` and `Files`, never `Input` or `RemoteView` | `Ability::allows_always` | `always_is_refused_for_input_and_remote_view`, `always_is_offered_only_for_link_and_files` |
| "Always" only for a device remembered in `PairedStore`; forgetting it removes all its grants; never more than the prompt showed | `request`, `decide`, `forget_device` | `always_needs_a_remembered_device_and_survives_the_session`, `always_falls_back_to_session_if_the_device_is_forgotten_mid_prompt` |
| The name on the prompt passes the receiver's own rule, `openplay_protocol::check_name`, and is shown as given | `request` | `a_name_the_receiver_would_refuse_gets_no_prompt` |
| Wire names of `Ability` are stable snake_case | serde derive | `wire_names_are_stable` |
| No payload in `Debug` output or in errors | `InputEvent`, `Notice` `Debug`; `ServiceError` | `payloads_never_show_in_debug_output` |
| Only `http`/`https` links reach an opener | `platform::check_link_url` | `a_link_grant_alone_opens_nothing_and_openers_refuse_non_http`, `tests/link.rs` |
| Pick Up: a link is checked by `validate_link` (http/https, host, no userinfo, no hidden characters, 2048 max), shown with its full host, and opened only after a person answers that link. A grant, even "always", never skips the prompt; no timeout; one at a time (`Busy`) | `link::validate_link`, `LinkPrompt` | `tests/link.rs` |

The crate does not log at all.

## How an app uses it

The receiver (or any device being asked) owns one `Abilities`, built from its
`PairedStore`:

```rust
let mut abilities = Abilities::new(paired_store.clone());

// A device asked (a v3 `ability` message).
match abilities.request(&device_id, &display_name, ability, scope) {
    Ok(prompt) => { /* show prompt.text(), keep prompt.id() */ }
    Err(RequestError::Busy) => { /* answer Busy, like the cast prompt */ }
    Err(e) => { /* answer deny with e */ }
}

// The person pressed Allow or Deny.
match abilities.decide(prompt_id, allowed) {
    Outcome::Granted(grant) => { /* send grant, open the data channel */ }
    Outcome::Denied { .. } => { /* send deny */ }
    Outcome::Stale => {}
}

// Before acting on anything that arrives for an ability:
if abilities.is_granted(&device_id, Ability::Link) { /* ... */ }

// Stop pressed here, or a stop message from the other device:
abilities.stop(&device_id, ability);
// The session (connection) with that device ended:
abilities.end_session(&device_id);
// "Forget remembered devices":
abilities.forget_device(&device_id);
```

The device id is a key the caller chooses; the receiver uses the connection id,
not the id the sender states. Pairing — Allow, then the 6-digit code — happens
first, in the session; this crate never sees the code.

## Platform traits (`platform`)

`UrlOpener`, `Clipboard`, `Notifier`, `InputInjector`, `InputCapture`,
`VirtualDisplay`. Each has a fake in `platform::fake`. `SystemUrlOpener` is the
`UrlOpener` of each system: the XDG OpenURI portal through `ashpd` on Linux
(`PortalUrlOpener`), `/usr/bin/open` with the link as its one argument on macOS,
and `ShellExecuteExW` on Windows. None starts a shell, and none has opened a
link on a real desktop yet. The other real implementations on Linux are
`PortalInputInjector` (RemoteDesktop portal) and `DesktopNotifications` (which
does not implement the `Notifier` trait). The other traits have only fakes, and
their shape may change.

macOS and Windows have two more pieces: `DesktopNotifications`, for Notice Sync,
with the same three calls as on Linux, and `SystemInputInjector`, for touch
control (below).

- **macOS** (`platform/macos.rs`): `/usr/bin/osascript` runs a fixed script
  that reads the texts from its arguments, after `--`; no text is part of the
  script and no shell is started. At most two run at once (a notice that finds
  both busy is dropped) and one still running after 5 seconds is killed. A
  notice cannot be replaced or taken down, and macOS lists it under "Script
  Editor". Run on one Mac on 29 December 2026 with a harmless and a hostile
  text: `osascript` ended without an error; nobody looked at the banners, and
  it has never run in a cast from a phone.
- **Windows** (`platform/windows.rs`): a WinRT toast whose texts are set as
  text nodes through the XML DOM, under the AppUserModelID `OpenPlay.OpenPlay`,
  which it registers with one `DisplayName` value under
  `HKEY_CURRENT_USER\Software\Classes\AppUserModelId`. A toast can be replaced
  and taken down. **Never run on Windows by a person**: compiled for a Windows
  target on a Mac, and its one test (the XML only) is left to CI.

`SystemInputInjector` plays the events of touch control: `connect()`, the
`InputInjector` trait, and `close()`, which lets go of every key and button it
still holds down (so does dropping it). It asks nobody anything: the question
on screen and every limit are `input::InputHost`'s, before an event reaches
it. **On one Mac on 29 December 2026 a tablet's swipes moved the pointer; a click, a key, a drag and scrolling have not been tried; nothing has been played on Windows.** What it posts is
decided by functions in `platform/input_map.rs` that make no system call and
are tested on every system: a step that is not a number moves nothing, a step
is cut to the host's limit again, the pointer is kept on the main screen, only
the left, right and middle buttons are played, and a key with no place in the
system's table is not played.

- **macOS** (`platform/macos.rs`): `CGEventPost` through the `core-graphics`
  crate. macOS takes events only from a program the person allowed under
  Privacy & Security, Accessibility, and drops them silently otherwise, so
  `connect()` and every event first ask `AXIsProcessTrusted` and fail with
  the way to allow it. That call shows no dialog; the one that does is not
  declared. Keys go by place (Ctrl is Control, Alt is Option, Super is
  Command); an event carries only the modifiers the session holds, never one
  held at the Mac's own keyboard; Command+Q with Control or Shift (lock, log
  out) and Command+Option+Esc (Force Quit) are never played. On 29 December
  2026 only the permission question ran, on one Mac: whether the pointer
  moves, a click lands, a key types or a page scrolls the right way is not
  known.
- **Windows** (`platform/windows.rs`): `SendInput`, with keys as scan codes
  and the pointer as an absolute place on the primary screen (a relative step
  would be changed by the person's pointer speed). One pixel of scrolling is
  one wheel unit, a guess. Windows does not let a program play into a window
  of a program run as administrator. **Never run on a Windows computer**:
  type-checked for a Windows target on a Mac, compiled and tested (the
  functions of `input_map.rs` only) by CI.

## Shared Keyboard and Mouse (`input`, card #90, first slice)

EXPERIMENTAL, off by default. **The rules are unit-tested with the fake
injector and an injected clock. The receiver wires them to the `input` data
channel and to the RemoteDesktop portal on Linux, `CGEventPost` on macOS and
`SendInput` on Windows (`net/input.rs`). Tried only briefly with one tablet on
GNOME; on one Mac on 29 December 2026 a tablet's swipes moved the pointer and nothing else was tried; nothing has been played on Windows.** Rules, each tested in `tests/shared_input.rs`: input is session-only and never "always"; a session
is bound to a receiver-minted token and epoch, never the sender's claimed id;
Active only after grant, backend and a drawn indicator; one controlling
session (`Busy` for a second); a consent prompt pauses it and releases keys;
only keys this session pressed can be released, and everything is released on
every exit; allowlisted keys, blocked chords (Ctrl+Alt+Del, Ctrl+Alt+Fn,
Super+L, power and similar), finite and clamped motion; rate limits, a
watchdog and an idle limit that only restrict; take-back (Ctrl+Alt+Shift+Esc
or `take_back()`) in every state; a doubling re-ask cool-down; no `Debug`
output of a key (`tests/shared_input_hygiene.rs` scans the source).

**Open decision, not made here:** `docs/roadmap.md` says Input is asked with
Allow and then the 6-digit code. This crate asks Allow only, as for every
ability, and a remembered sender skips the code at pairing. The owner should
decide; it must never end up weaker than the roadmap. See
[`docs/shared-input-threat-model.md`](../../../docs/shared-input-threat-model.md).

## Quick Send (`quick_send/`)

The rules for receiving files, and both ends of a transfer:

- `name.rs`, `dest.rs`, `transfer.rs`: file-name rules, where a file or a
  received folder is put (never over an existing one, never into an existing
  folder), and the one incoming transfer with its limits and checksums.
- `frame.rs`: the messages on the `files` data channel.
- `send.rs` and `receive.rs`: `Sender` and `Receiver`. They have no channel of
  their own: the caller carries the frames. `tests/quick_send_transfer.rs`
  runs one against the other with no network.
- `channel.rs`: the `Channel` trait (send one message, or say "busy" or
  "closed") and `Outbox`, which keeps a refused frame and sends it first the
  next time. `openplay-pipeline` implements `Channel` for its `DataChannel`,
  and its `tests/quick_send_loopback.rs` sends a folder over a real data
  channel inside one process.

The receiver app calls it (`openplay-receiver/src/net/files.rs`): it asks
"allow this device to send you files?", then "accept these files?", and saves
into Downloads. The sender app calls it too
(`openplay-sender/src/casting/openplay/files.rs`): "Send files" on a live
OpenPlay cast. Tried between two machines only without a cast
(`docs/evidence/quick-send-files-only/`). Design and the remaining steps:
[`docs/quick-send-design.md`](../../../docs/quick-send-design.md).

## Not built

- "Always" grants are kept in memory only; saving them across restarts is
  for the Pick Up / Quick Send jobs.
- `SystemUrlOpener` has not been run on a real desktop (tier 3).

## Tests

```bash
cargo test -p openplay-abilities
```
