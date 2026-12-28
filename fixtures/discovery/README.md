# fixtures/discovery

A test vector for the receiver's mDNS advertisement. Written by `txt_record_fixtures` in `crates/apps/openplay-receiver/src/net/tests.rs`; replayed by `ReceiverTxtFixturesTest` in `android/core-net`.

| File | What it holds |
|---|---|
| `txt_record.json` | The mDNS service type, the default port, and the receiver's TXT record (keys in order) for several names, ports and frame rates. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
