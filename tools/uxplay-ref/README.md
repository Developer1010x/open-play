# tools/uxplay-ref

Test-only. It compiles UxPlay's own C, unmodified, from `third_party/uxplay/`, so that the tests of `openplay-airplay-rx` can compare the Rust port with it byte for byte. Every function here calls the C and copies the result out; nothing is reimplemented.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The manifest. The crate is not published. |
| `build.rs` | Compiles UxPlay's FairPlay C into a static library for the tests, and the pairing C where OpenSSL's headers are found. Not on Windows. |
| `c/` | One C file of our own: see [c/README.md](c/README.md). |
| `src/` | The Rust side: see [src/README.md](src/README.md). |

Status: test-only; it is a dev-dependency of `openplay-airplay-rx` and is never linked into a program (`src/lib.rs`, `Cargo.toml`).

Why this exists: [`docs/crypto.md`](../../docs/crypto.md). The crates beside this one: [tools](../README.md).
