# Example messages

One JSON file per signaling message, as it travels over the WebSocket. They are
for anything that speaks the OpenPlay protocol and is not this crate: the
Android receiver, a browser sender. Copy the folder, write the three checks
below in your own language, and both ends agree on the wire format.

`tests/wire_examples.rs` runs the same checks against the Rust types, so the
files cannot fall behind `src/message.rs`.

These files are for protocol version **2** (`PROTOCOL_VERSION` in
`openplay-common`).

## The three folders

| Folder | What is in it | Your check |
|---|---|---|
| `canonical/` | Exactly what OpenPlay writes | Read the file into your message type, write it back to JSON, compare with the file. Compare as JSON values, not as text: key order and spacing do not matter. |
| `accepted/` | Other spellings OpenPlay also reads | `a__as__b.json` must read as the same message as `canonical/b.json`. |
| `rejected/` | Messages OpenPlay refuses | Reading must fail. |

## Rules the examples show

- Every message is one JSON object with a `type` key. Names are `snake_case`,
  for keys, for `type` values and for reasons.
- An optional value that is absent is written as `null` (`max_resolution`,
  `max_framerate`, `audio_codec`, `sdp_mid`, `sdp_mline_index`). OpenPlay also
  reads it when the key is left out. So write either, and accept `null`.
- `paired` may be left out of `session_request`; it then means `false`.
- Unknown keys are ignored. An unknown `type` or an unknown reason is refused.
- Numbers are JSON numbers, never text. `timestamp_ms` needs 64 bits.
- `ice_complete` has no fields: `{"type": "ice_complete"}`.

## Limits

A message can be valid JSON of the right shape and still be refused. The
receiver checks these after parsing (`SignalingMessage::validate`):

| Field | Limit |
|---|---|
| `sender_id`, `display_name`, `receiver_id` | 1 to 64 characters, no control characters |
| `sdp` | 16 KiB |
| `candidate` | 1024 bytes |
| pairing and authentication values | 1024 bytes each |
| `video_codecs`, `audio_codecs` | 16 entries, 32 characters each |

`src/message.rs` is the source for these numbers.

## Order of messages

A new device, with the approval code:

| # | From | Message |
|---|---|---|
| 1 | sender | `session_request` (`paired: false`) |
| 2 | receiver | `pairing_challenge`, after a person presses Allow |
| 3 | sender | `pairing_response` |
| 4 | receiver | `pairing_confirm` |
| 5 | receiver | `session_accept` |
| 6 | sender | `sdp_offer` |
| 7 | receiver | `sdp_answer` |
| 8 | both | `ice_candidate`, several, then `ice_complete` |
| 9 | both | `ping` and `pong` while the cast runs |
| 10 | either | `session_end` |

A remembered device sends `paired: true` in step 1, and steps 2 to 4 are
`auth_challenge`, `auth_response`, `auth_confirm`. Allow is still pressed.

The receiver can answer step 1, or a wrong code, with `session_reject`.

## What these files do not test

The values in the pairing and authentication examples are made-up hex of the
right length. They are not the output of a real exchange. Passing these checks
means your messages have the right shape; it does not mean your SPAKE2 or your
proofs match `openplay-crypto/src/pairing.rs`. That needs test vectors of its
own.

## Changing a message

Change `src/message.rs`, then the files here, in the same commit. Add a file to
`canonical/` for a new message or reason, and its name to `EVERY_KIND` in
`tests/wire_examples.rs`; the test will not compile, or will fail, until both
are done. Raise `PROTOCOL_VERSION` if old and new builds can no longer talk.
