# patches/uxplay

Patches for the vendored UxPlay. `third_party/uxplay/` is never edited in place: [`scripts/build-uxplay`](../../scripts/build-uxplay) copies it and applies every `*.patch` file here, in name order, to the copy.

| File | What it holds |
|---|---|
| `0001-accept-20-byte-srp-proof.patch` | Changes the length check in `lib/raop_handlers.h` so that pair-setup-pin accepts the 20-byte SHA-1 SRP proof a client sends. |
| `0002-openplay-event-channel.patch` | Makes UxPlay write pairing and mirroring events as fixed tokens to the file descriptor named in `$OPENPLAY_EVENT_FD`, for OpenPlay's supervisor, in place of reading them from UxPlay's log output. |
| `0003-openplay-require-pairing.patch` | With a PIN set, serves a connection that has not paired only the pairing requests, and checks the order and sizes of the pair-setup-pin steps. |

Each patch begins with its own explanation and licence line.

See [../../README.md](../../README.md) for the project, [`third_party/README.md`](../../third_party/README.md) for the vendored code and its credits, and [`docs/uxplay-wiring.md`](../../docs/uxplay-wiring.md) for how the receiver uses UxPlay.
