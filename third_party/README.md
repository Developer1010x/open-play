# Third-party code

Code in this folder was written by other projects and is included here
**unmodified**. It keeps its own licence and authors. Do not edit it in place:
fix problems upstream, then update the copy. The one exception is the small
patches in `patches/uxplay/`, which `scripts/build-uxplay` applies, in order,
to a *copy* of the source before building; the files here stay as upstream
wrote them. The patches change `uxplay.cpp` (GPL-3.0) and files in `lib/`
(LGPL-2.1-or-later); each change is under the licence of the file it changes,
and each patched file gets a notice saying OpenPlay modified it. The UxPlay
that OpenPlay builds and ships (the .deb's `/usr/lib/openplay/uxplay`) is
therefore a **modified** UxPlay: its source is this folder plus these patches.
Current patches:

- `0001-accept-20-byte-srp-proof.patch`: UxPlay 1.73.7 refuses every PIN
  pairing because a length check wants 64 bytes where SHA-1 SRP gives 20. Drop
  it once upstream fixes the check.
- `0002-openplay-event-channel.patch`: with `$OPENPLAY_EVENT_FD` set, UxPlay
  writes fixed event tokens (pairing failed or succeeded, mirroring started or
  ended, ready with its PIN) to that descriptor, and refuses to start without a
  fixed PIN. OpenPlay reads its events only from there, because UxPlay's stdout
  carries text chosen by the connecting device. The descriptor is moved to a
  close-on-exec one first thing, so programs UxPlay starts do not inherit it.
- `0003-openplay-require-pairing.patch`: with a PIN set, refuses every request
  but `GET /info`, `OPTIONS` and the PIN pairing steps on a connection which
  has not paired (UxPlay alone serves `SETUP`, `RECORD`, `/fp-setup` and the
  rest to anyone), never serves legacy `/pair-setup`, and no longer crashes on
  pair-setup-pin steps sent out of order or with A = 0 mod N. An unpaired
  connection no longer takes the one RAOP slot, and is closed after a refused
  request; when all connection slots are taken, the oldest unpaired one is
  closed. When OpenPlay runs it, it refuses to start without `-reg` and trusts
  only keys paired in that run. It also makes a new salt and verifier when
  either comes out a byte short, which made step 1 fail about 1 time in 128.

## UxPlay

| | |
|---|---|
| What | An AirPlay mirroring and audio receiver (lets iPhones, iPads and Macs mirror to this machine) |
| Upstream | https://github.com/FDH2/UxPlay |
| Version | v1.73.7, commit `df67c212a433cf6dda3676dd40c097900d24e645` |
| Vendored | 13 December 2026 |
| Licence | GPL-3.0 (`uxplay/LICENSE`); parts under LGPL-2.1+ and MIT, listed below |
| Folder | `third_party/uxplay/` |
| Build | `scripts/build-uxplay` (CMake) → `target/uxplay/uxplay` |

**Thank you** to the people whose work this is. From UxPlay's own list of
authors (`uxplay/README.md`, "UxPlay authors"):

- **F. Duncanh** (FDH2) and contributors: maintain UxPlay today.
- **antimof**: created UxPlay from RPiPlay, with GStreamer rendering for desktop Linux.
- **Florian Draschbacher** (FD-) and contributors: [RPiPlay](https://github.com/FD-/RPiPlay), GPL-3.0.
- **dsafa22**: the AirPlay 2 mirroring server and protocol analysis that made RPiPlay possible (all mirroring code in `lib/`), LGPL-2.1+.
- **Juho Vähä-Herttua** and contributors: [ShairPlay](https://github.com/juhovh/shairplay), the origin of most of `lib/`, LGPL-2.1+.
- **EstebanKubata**: [PlayFair](https://github.com/EstebanKubata/playfair), the FairPlay library in `lib/playfair`, GPL.
- **Fedor Indutny** and contributors: [llhttp](https://github.com/nodejs/llhttp) in `lib/llhttp`, MIT.
- **Tom Cocagne**: [csrp](https://github.com/cocagne/csrp), the SRP-6a code in `lib/srp.c`, MIT.

All of these licences are compatible with OpenPlay's GPL-3.0-or-later.

**`lib/playfair` implements Apple's FairPlay handshake**, which iPhones and Macs
require before they will mirror. Including it is a deliberate decision recorded
in `docs/crypto.md` ("Revised 13 December 2026"). It is used only by UxPlay, for
receiving. OpenPlay's own AirPlay *sender* still has no FairPlay
(`crates/protocols/openplay-airplay/src/fairplay.rs` has no callers).

**OpenPlay's own receiver is a Rust port of this UxPlay** (decision of 22
December 2026 in `docs/crypto.md`): `crates/protocols/openplay-airplay-rx`,
GPL-3.0-or-later, credits in its README. Its FairPlay tables are copied from
`lib/playfair` and `lib/fairplay_playfair.c` by `scripts/gen-playfair-tables`,
and its tests compare it byte for byte with this C, which `tools/uxplay-ref`
compiles for the tests only. If you update UxPlay, run
`scripts/gen-playfair-tables --check` and those tests.

### Updating

1. Pick a release tag at https://github.com/FDH2/UxPlay/releases.
2. Replace the folder with that tag's contents, unchanged:
   ```bash
   rm -rf third_party/uxplay && mkdir third_party/uxplay
   git -C /path/to/UxPlay archive <tag> | tar -x -C third_party/uxplay
   ```
3. Update the version and commit above, run `scripts/build-uxplay --clean`, and
   note the change in the PR.
