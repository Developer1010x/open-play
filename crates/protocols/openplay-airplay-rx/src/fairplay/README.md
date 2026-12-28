# crates/protocols/openplay-airplay-rx/src/fairplay

FairPlay, receiver side: the `fp-setup` handshake and the stream key. It is a port of UxPlay's C, and every value is compared with UxPlay's compiled C byte for byte in the tests.

| Name | What it holds |
|---|---|
| `mod.rs` | Module header, the message lengths, `FairPlayError`, and `FairPlay`, one connection's FairPlay state. |
| `garble.rs` | Port of `garble` in UxPlay's `lib/playfair/hand_garble.c`. |
| `md5.rs` | Port of UxPlay's `lib/playfair/modified_md5.c`. |
| `omg_hax.rs` | Port of UxPlay's `lib/playfair/omg_hax.c` and `playfair.c`. |
| `sap_hash.rs` | Port of UxPlay's `lib/playfair/sap_hash.c`. |
| `tables.rs` | The tables, generated from UxPlay's C by `scripts/gen-playfair-tables`. A generated file: it is not edited by hand. |
| `tests.rs` | Compares this module with UxPlay's own C (`tools/uxplay-ref`), byte for byte. |

The decision behind this module is in [`docs/crypto.md`](../../../../../docs/crypto.md). Status and usage are in the crate README; this folder is described in [the `src` README](../README.md).
