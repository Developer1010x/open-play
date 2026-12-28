# crates/protocols/openplay-airplay-rx/src/pairing

Pairing, server side: pair-setup-pin and pair-verify, as UxPlay does them. The values are compared with UxPlay's compiled C in the tests.

| Name | What it holds |
|---|---|
| `mod.rs` | Module header, and `Identity`, the receiver's long-term key. |
| `pin.rs` | pair-setup-pin: three requests on one connection. |
| `srp.rs` | SRP-6a, server side, as UxPlay does it. |
| `srp_group.rs` | The SRP group, generated from UxPlay's C by `scripts/gen-srp-group`. A generated file: it is not edited by hand. |
| `verify.rs` | pair-verify, server side. |
| `tests.rs` | Compares pairing with UxPlay's own C (`tools/uxplay-ref`) and with an independent client. |

Background: [`docs/crypto.md`](../../../../../docs/crypto.md). Status and usage are in the crate README; this folder is described in [the `src` README](../README.md).
