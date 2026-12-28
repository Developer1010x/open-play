# crates/abilities/openplay-abilities/tests/common

Code shared by the test files next door. A test file uses it with `mod common;`.

| Name | What it holds |
|---|---|
| `mod.rs` | `Rig`: the fake platform services, a `PairedStore` in a temp dir, an `Abilities`, two device ids and a manual clock. |

The tests that use it: [../README.md](../README.md).
