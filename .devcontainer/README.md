# .devcontainer

The dev container definition, for editors that can open a repository inside a container.

| File | What it holds |
|---|---|
| `devcontainer.json` | Names the CI image (`ghcr.io/developer1010x/open-play-ci`) as the container, sets `CARGO_TERM_COLOR` and `RUST_BACKTRACE`, runs `cargo fetch --locked` after creation, and asks VS Code for the rust-analyzer and TOML extensions with clippy as the check command. |

The image is built from [`docker/ci/`](../docker/ci/README.md).

See [../README.md](../README.md) for the project and how to build it.
