# fixtures/notices

Test vectors for Notice Sync. Written by `crates/abilities/openplay-abilities/tests/notice_fixtures.rs`; replayed by `NoticeFixturesTest` and `NoticeWireFixturesTest` in `android/core-notices`.

| File | What it holds |
|---|---|
| `sanitize.json` | `sanitize`: an untrusted notice in, the cleaned notice or the refusal out, with every limit. |
| `sync.json` | Scripted runs of `NoticeSync::handle` for one device (`grant`, `revoke`, `allow`, `disallow`, `post`, `withdraw`), each with Rust's result. |
| `wire.json` | The bytes of the `notices` data channel: posts and withdraw messages, and what the computer's reader makes of good and hostile messages. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test notice_fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
