# .github/actions/linux-deps

A composite action that installs the system packages the Linux jobs need.

| File | What it holds |
|---|---|
| `action.yml` | Installs the GStreamer and PipeWire packages with apt: the `-dev` packages to compile against and the plugin packages the tests load. Its description explains the two kinds of package and why this list is not the same as the one in `docs/install.md`. |

Used by `ci.yml`, `coverage.yml`, `nightly.yml` and `release.yml`. `docker/ci/packages.txt` carries a copy of the package list for the CI image.

See [../../../README.md](../../../README.md) for the project.
