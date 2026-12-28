# crates/abilities/openplay-abilities/src/clipboard

The transport part of Shared Clipboard. The decisions are in `../clipboard.rs`.

| Name | What it holds |
|---|---|
| `link.rs` | The start and data frames on the `clipboard` data channel, and one end of that channel. It only moves text the rules in `../clipboard.rs` let through. |

Module list: [../README.md](../README.md).
