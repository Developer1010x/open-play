# .github/actions/cargo-deny

A composite action that installs `cargo-deny` on a Linux runner.

| File | What it holds |
|---|---|
| `action.yml` | Downloads a pinned `cargo-deny` release, checks its SHA-256 and puts it on `PATH`. The version and checksum live here so that `ci.yml` and `release.yml` use the same ones. Its description says why the upstream action is not used and how to upgrade. |

Used by `.github/workflows/ci.yml` and `release.yml`. The rules it checks are in `deny.toml` at the repo root.

See [../../../README.md](../../../README.md) for the project.
