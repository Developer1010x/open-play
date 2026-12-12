# openplay-common

Shared foundation for all OpenPlay crates. Provides configuration, logging, path resolution, and a shared error type (currently used for configuration errors).

## What it contains

**`AppConfig`** — the application configuration struct, serialised to `config.toml`. Covers display name, signalling port, max bitrate, framerate, hardware encode toggle, and per-protocol enable flags. Loaded with `AppConfig::load()` (from the XDG config dir) or `AppConfig::load_from(path)`. Saved with `save()` / `save_to(path)`.

`AppConfig::validate()` checks that the loaded values fall within supported ranges (non-empty display name, non-zero port, bitrate within `MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS`, framerate within `MIN_FRAMERATE..=MAX_FRAMERATE`) and returns the first problem as an `OpenPlayError::Config`. Use `AppConfig::load_validated()` / `load_validated_from(path)` to load and validate in one step, catching typos in a hand-edited `config.toml` before they surface as confusing failures deep inside the GStreamer pipeline.

**`OpenPlayError`** — a shared error type. Variants map to subsystems: `Config`, `Io`, `Certificate`, `Discovery`, `Signaling`, `Pipeline`, `Capture`, `Protocol`, `Timeout`.

**`init_logging()`** — initialises `tracing-subscriber` with `RUST_LOG` env support. Call once at the start of `main()`.

**Path helpers** — `config_dir()`, `data_dir()`, `ensure_dirs()`. All paths follow the XDG Base Directory spec on Linux, and standard platform conventions on macOS and Windows. Both binaries call `ensure_dirs()` at startup.

**Constants** — `DEFAULT_PORT` (7290), `PROTOCOL_VERSION` (2; old and new builds do not work together), `MDNS_SERVICE_TYPE`, `AIRPLAY_MDNS_SERVICE_TYPE`, `AIRPLAY_NTP_PORT`, `AIRPLAY_DEFAULT_PORT`, and the config validation bounds `MIN_BITRATE_KBPS`, `MAX_BITRATE_KBPS`, `MIN_FRAMERATE`, `MAX_FRAMERATE`.

## Usage

```rust
use openplay_common::{AppConfig, init_logging, ensure_dirs};

init_logging();
let config = AppConfig::load_or_create()?; // what both binaries call
ensure_dirs()?;
```

## Tests

```bash
cargo test -p openplay-common
```
