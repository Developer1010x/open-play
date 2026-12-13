# Format: test report

For a tier-3 (one real desktop) or tier-4 (two machines) run. `cargo test --all`
is tiers 1 and 2 and needs no report. For the two-machine OpenPlay cast, prefer
`scripts/two-machine-test`, which produces most of this; see
[`docs/two-machine-test.md`](../two-machine-test.md).

```
# Test report: <what was tested>, tier <3 or 4>

## Setup       Machines, OS, desktop (GNOME/KDE), Wayland/X11, GPU, same commit on both.
               Same network or VPN?

## What ran    The exact commands or steps. For a cast: who pressed Allow, what the code was.

## Result      Did it work? For a cast: real picture / green / nothing. How long. Did it drop?

## Evidence    Pasted log lines (last ~40 each end, in a <details> block) and a photo if possible.

## Not tested  What this run did NOT cover, and why.

## Bugs found  Each with a reproduction, or "none".
```
