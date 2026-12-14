# Format: go/no-go sheet

One sheet per release, filled in before the tag (`docs/releasing.md`, step 2). It
is what QA hands to whoever cuts the tag. Produced with `/op-release-check`.

Every row is **PROVEN** or **PERSON TO CONFIRM**. There is no third state, and a
row is never "probably fine".

- **PROVEN**: there is evidence a reader can open: a CI run, a test name with its
  result, a log, a report on #55. Write the evidence in the row.
- **PERSON TO CONFIRM**: nobody has shown it. Say exactly what the person must do
  and on what machine.

A two-machine cast is never PROVEN without a tier-4 log. "Never tried on real
hardware" is a PERSON TO CONFIRM row, not a pass.

Labels for each feature (used in the README Status table and the release notes):

| Label | Means |
|---|---|
| **VERIFIED** | A tier-3 or tier-4 report from a person exists, and it worked. |
| **TESTED** | Automated tests pass, including an in-process run, but nobody has tried it on real devices. |
| **EXPERIMENTAL** | Built but off by default, or only partly built, or tried and flaky. Say so in the UI. |
| **NOT BUILT** | A card exists; there is no working code. It does not appear in release notes as a feature. |

```
# Go/no-go: <version>, <date>, commit <sha>

## Gates       CI green on the commit; release dry run done; installs on a clean machine.
## Features    One row each: feature | label | PROVEN or PERSON TO CONFIRM | evidence or what to do.
## Known gaps  What the release does NOT do, in plain words (copied into the notes).
## Decision    GO / NO-GO, who decided, when.
```
