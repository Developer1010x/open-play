# tools/openplay-nekodrop-plugin/tests

Tests of the NekoDrop plugin in one process. No NekoDrop, no OpenPlay window, no receiver. CI runs them on Windows too; no person has.

| Name | What it holds |
|---|---|
| `bridge.rs` | The plugin between two pipes that stand in for NekoDrop, against a real `openplay-local-send` endpoint whose question the test answers. Cases: listing receivers (and at most 64, with cleaned names); a send that is allowed, refused, cancelled, or whose file shrinks; one send at a time and one cancel passed on; an id used twice; OpenPlay absent, coming back and going; a wrong token; no more than one try to connect within the wait; hostile lines; file lists over the limits; a flood of lines; stopping. What is checked of the plugin's output: each line a test reads one by one must be a `peer`, `peer_gone` or `send` event with the expected fields, and must not hold the token. That it holds no path is checked in two tests only (the allowed send and the hostile lines), for the folder of their files. Lines a test only counts or skips at the end are not looked at. The plugin's log (stderr) is not checked by any test. |
| `manifest.rs` | `plugin.json` against the rules of NekoDrop's manifest schema that apply to it, its two permissions, and the version and program name of the crate. |

Status: [the crate README](../README.md).
