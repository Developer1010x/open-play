# Testing an OpenPlay cast between two machines

Casts over OpenPlay's own protocol (WebRTC) were made by hand between two machines in
December 2026, and showed a picture. None is kept with the logs of both ends and a
photo, so none counts as confirmed. The in-process tests (`openplay-signaling/tests/loopback.rs`,
`openplay-pipeline/tests/webrtc_loopback.rs`) are tier 2: two real peers in one
process. They cannot see a real network, a real capture device, two separate
desktops, or mDNS between hosts. Issue
[#55](https://github.com/Developer1010x/open-play/issues/55) is the call for a
tier 4 run: two Linux machines, one cast, and a report either way. A report from any
other pair of systems is as welcome.

This page is the repeatable version of that issue. It adds nothing the issue
does not ask for; it only keeps reports comparable.

## Before you start

- Both machines must run the **same commit** of `master`, or the same release. The protocol is
  versioned (`PROTOCOL_VERSION` in `crates/core/openplay-common/src/lib.rs`) and
  an older build is refused with a version mismatch. `scripts/two-machine-test`
  prints the commit on each machine; compare the two lines.
- Both machines need the dependencies from [install.md](install.md), including
  the `nice` GStreamer plugin (`gst-inspect-1.0 nice`).
- Both machines should be on the same LAN, or both on the same VPN (see
  [Across networks](#across-networks)).
- Allow the receiver's **signaling port** (7290 by default) through the
  firewall on the receiver. WebRTC media uses additional UDP ports chosen at
  run time, so a firewall that blocks UDP will give you a connected session
  with no picture.

## Run it

On each machine, build once:

```bash
git clone https://github.com/Developer1010x/open-play && cd open-play
cargo build --release
```

Machine A, the receiver, with the log kept:

```bash
RUST_LOG=info cargo run --release -p openplay-receiver 2>&1 | tee receiver.log
```

Machine B, the sender:

```bash
OPENPLAY_DUMP_CAPTURE=1 RUST_LOG=info cargo run --release -p openplay-sender 2>&1 | tee sender.log
```

On B pick the receiver. On A press **Allow**. A shows a 6-digit code; type it
on B. Then choose the screen. Let the cast run for at least a few minutes, and
note whether it ever drops by itself.

## Collect the report

On each machine, from the repository root:

```bash
scripts/two-machine-test                          # this machine only
scripts/two-machine-test --peer 192.168.1.11:7290  # add the receiver's address
scripts/two-machine-test --log sender.log          # add a log summary
```

The script prints a block per machine. Paste both blocks into the issue
(#55), along with:

- Same network or VPN?
- Did a picture appear? Real screen, green, or nothing?
- How long did it run, and did it drop by itself?
- A photo of the receiver screen, if you can.

The log summary lists counts for the lines that matter (version, wrong code,
encoder, ICE, connection, errors) and the last 40 lines. If a count looks
wrong, attach more of the log; the whole file is fine in a `<details>` block.

## Reading the result

| What you see | Where to look |
|---|---|
| Receiver not in the sender's list | mDNS between the machines, or add it by address |
| "Receiver runs a different OpenPlay version" | The two commits differ; update both ends |
| No Allow prompt | The request did not arrive: port, firewall, or wrong address |
| Code rejected | One try per Allow. Cast again and use the new code |
| Connected, but no picture | UDP blocked, encoder failed, or `nice` missing on either end |
| Green picture | Find which end: `OPENPLAY_DUMP_CAPTURE=1` on the sender logs what was captured, and `OPENPLAY_DUMP_FRAME=/tmp/frame.ppm` on the receiver logs what was decoded (`flat_green=true`) and writes that picture small every two seconds |
| Drops after a while | Note the time. The old two-minute drop is fixed; a new one is a bug |

See [troubleshooting.md](troubleshooting.md) for the per-symptom details.

## Across networks

Discovery does not cross a VPN, but the connection does. Put both machines on
Tailscale (or any WireGuard VPN), then on the sender use **Not listed?**
with the receiver's VPN address (`100.x.y.z`) and port `7290`. The receiver is
added without a pinned certificate, so the 6-digit code is what authenticates
it. One such cast is noted in [reach.md](reach.md#results): it connected, showed a
picture, and dropped after about 55 seconds.

## Runbook: Tailscale across two networks (#82, test T2)

Two Linux machines on **different** networks, one tailnet. The sender adds the
receiver by its `100.x` address. Discovery cannot help here (no multicast over a
VPN), and the code is what authenticates the receiver.

1. **Both machines:** `tailscale up`, then `tailscale ip -4` (the `100.x` address).
   Same commit on both: `git pull --ff-only && cargo build --release`.
2. **Receiver**: `scripts/two-machine-test --tailscale` for the machine
   block, then start the receiver with the log kept (see [Run it](#run-it)). Its
   waiting page shows, under **Not listed there?**, *"From another network: add 100.x.y.z, port 7290"*.
3. **Sender**: `scripts/two-machine-test --peer 100.x.y.z:7290 --tailscale`.
   It prints `Path to the peer: DIRECT` or `RELAYED (via DERP)`. Write that word
   down; the card asks for it. Then **Not listed?**, type the `100.x`
   address and port 7290, and cast.
4. On the receiver press **Allow**, read the 6-digit code out on the call, and
   type it on the sender.
5. When the picture appears, start the soak on the sender and **watch the screen**:

   ```bash
   scripts/two-machine-test --peer 100.x.y.z:7290 --log sender.log --soak 10 | tee soak.txt
   ```

6. Fill in the report (format: [test-report](formats/test-report.md)) and post it
   on #55 with both machine blocks, `soak.txt`, a photo of the receiver, and
   whether the link was direct or relayed.

What the script can and cannot tell you: it sees the receiver's port and new error
lines in the log. It cannot see the picture. "It ran 10 minutes" means a person
watched it; the script only keeps the record.

## Runbook: Linux to Linux, 10 minutes (#87)

The same as above on one LAN, so discovery works and **Not listed?** is not
needed: pick the receiver from the list. Use `--soak 10` as in step 5 and post
both machine blocks on #55.

**After a real, watched, successful run** (and only then) these are the places that
say that no cast is fully recorded and need updating, each in a PR that links the
report: `README.md` (what it says about the state of OpenPlay casts), `CLAUDE.md`
(under Project status), [testing.md](testing.md), [architecture.md](architecture.md),
[protocols.md](protocols.md) and this page's first paragraph. A failed run changes none of them; it gets a bug.

## Why there is no automated version

A tier 4 test needs two machines, two desktops, a person to press Allow, and a
capture source. CI cannot provide the last three. What can be automated is
already in `cargo test --all` (tiers 1 and 2); the gap this page closes is the
report, not the test. If you can run the cast, your comment on issue #55 is
worth more than any test we could add here.
