# Format: plan

Copy this for any change that is multi-file, risky or irreversible. A one-line
fix needs no plan. Keep it short; a plan nobody reads is waste. Sizes are ranges,
not promises. "Done when" is a pasted check, never a belief.

```
# Plan: <short title>

## Goal        One line: what this change makes true.

## Approach    How, in a few sentences. The shape, not the code.

## Touches     Crates and files this will change, one per line; new ones marked (new).
               Reuse as path:line.

## Must not touch
               Files or behaviour this must leave alone (e.g. the consent gate,
               fairplay.rs, PROTOCOL_VERSION unless the wire format changes).

## Size        S (<=25h) | M (25-60h) | L (60-150h), in focused hours.

## Complexity  Platform / Security / Unknowns / Test, each Low/Medium/High.

## Options     At least two, with one line on why the runner-up lost.

## Test tier   Which tier proves it:
               1 unit (CI) · 2 in-process loopback (CI) ·
               3 real desktop, one machine (by hand) · 4 two machines (by hand, log + photo).

## Not doing   What is deliberately out of scope.

## Approval    Code owner only.
```
