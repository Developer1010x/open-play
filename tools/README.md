# tools

Workspace crates that are not part of the apps: a server people run themselves, a plugin for another app, and a helper for tests.

| Name | What it holds |
|---|---|
| `openplay-nekodrop-plugin/` | [openplay-nekodrop-plugin](openplay-nekodrop-plugin/README.md): a plugin for the Windows app NekoDrop, which passes files on to an OpenPlay receiver through the OpenPlay app of the same PC. Never run under NekoDrop. |
| `openplay-relay/` | [openplay-relay](openplay-relay/README.md): the Reach relay, where a receiver parks and gets an ID, a sender brings the ID, and the relay copies bytes between the two. |
| `uxplay-ref/` | [uxplay-ref](uxplay-ref/README.md): test-only; UxPlay's own C, so `openplay-airplay-rx` can be compared with it. |

Status of each crate is in its own README. Project overview: [the repo root README](../README.md).
