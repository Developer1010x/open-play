# crates/apps

The three application crates. Each one builds a program a person starts. The libraries they use are in the other folders of `crates/`.

- [`openplay-app/`](openplay-app/README.md): the PC app, binary `openplay`, with a Share page and a Receive page in one window, and a command line.
- [`openplay-sender/`](openplay-sender/README.md): the sharing side as a library and the `openplay-sender` binary: finds receivers and casts to them.
- [`openplay-receiver/`](openplay-receiver/README.md): the receiving side as a library and the `openplay-receiver` binary for smart boards: shows the casts of approved senders.

For the whole project see [the root README](../../README.md).
