# android/core-links/src/main/kotlin/org/openplay/core/links/pickup

Pick Up: an incoming link is checked, then waits for a person's decision.

- `LinkPipe.kt`: One end of the `link` data channel: one message is one link, with the rate limit and when to close.
- `LinkPrompt.kt`: The one incoming link waiting for a person: `LinkPrompt`, `LinkOpener` and the results of an offer and of a decision.
- `PickUpLink.kt`: `validateLink`: the link check, a strict subset of what the Rust check accepts, giving a `PickUpLink` or a `LinkError`.

For status and usage see [android/core-links/src/main/kotlin/org/openplay/core/links/README.md](../README.md), and for the whole app [android/README.md](../../../../../../../../../README.md).
