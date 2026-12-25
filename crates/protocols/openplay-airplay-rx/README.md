# openplay-airplay-rx

OpenPlay's own AirPlay receiver: lets an iPhone, iPad or Mac mirror to OpenPlay,
through OpenPlay's Allow screen and code. **One real Apple device has mirrored through it, on Android (25 December 2026, `docs/evidence/android-airplay/`); never on the desktop receiver.**
Plan and record: [`docs/airplay-rust-receiver.md`](../../../docs/airplay-rust-receiver.md).

UxPlay was working but wasn't compatible with OpenPlay: it is a separate program
with its own window and PIN, so iPhone casts never passed OpenPlay's Allow
screen and code. So we built our own.

## Credits

This crate is a Rust port of [UxPlay](https://github.com/FDH2/UxPlay) 1.73.7
(GPL-3.0), vendored unmodified in `third_party/uxplay/`. The work is theirs; the
mistakes in the port are ours. From UxPlay's own list of authors:

- **F. Duncanh** (FDH2) and contributors: maintain UxPlay.
- **antimof**: created UxPlay from RPiPlay.
- **Florian Draschbacher** (FD-) and contributors: RPiPlay (GPL-3.0).
- **dsafa22**: the AirPlay 2 mirroring server and protocol analysis (LGPL-2.1+).
- **Juho Vähä-Herttua** and contributors: ShairPlay, the origin of most of
  UxPlay's `lib/` (LGPL-2.1+).
- **EstebanKubata**: PlayFair, the FairPlay code in `lib/playfair` (GPL), ported
  here in `src/fairplay/`.
- **Tom Cocagne**: csrp (MIT), the SRP-6a code in UxPlay's `lib/srp.c`, whose
  Apple variant is ported here in `src/pairing/srp.rs`.

Licence: GPL-3.0-or-later, like the rest of OpenPlay (all of the above are
compatible with it).

## Verification

Every FairPlay table and function is compared byte for byte with UxPlay's C,
compiled into the test-only crate `tools/uxplay-ref`. See the plan for the list.
