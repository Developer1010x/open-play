# tools/openplay-nekodrop-plugin/tests

Tests of the NekoDrop plugin in one process. No NekoDrop, no OpenPlay window, no receiver, no Windows.

| Name | What it holds |
|---|---|
| `bridge.rs` | The plugin between two pipes that stand in for NekoDrop, against a real `openplay-local-send` endpoint whose question the test answers: listing receivers, a send that is allowed, refused, cancelled or whose file shrinks, OpenPlay absent and coming back, a wrong token, hostile lines, file lists over the limits, and stopping. Every line the plugin writes is checked to be one of the three events, with no token and no path in it. |
| `manifest.rs` | `plugin.json` against the rules of NekoDrop's manifest schema that apply to it, its two permissions, and the version and program name of the crate. |

Status: [the crate README](../README.md).
