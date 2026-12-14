# Switching CI jobs to the prebuilt image

Status: **not applied.** `ci.yml` and `release.yml` still install packages with
`.github/actions/linux-deps`. The image is built by `.github/workflows/ci-image.yml`
from `docker/ci/Dockerfile` and is pushed to `ghcr.io/developer1010x/open-play-ci`.
Only switch after all of this is true:

1. `gh workflow run ci-image.yml` has run green (it was never run: the author had
   no way to run Docker or push).
2. The package is public (GitHub > Packages > open-play-ci > Package settings),
   or every job logs in with `credentials:`. A private image makes pull requests
   from forks fail.
3. `docker run --rm ghcr.io/developer1010x/open-play-ci:latest gst-inspect-1.0 nice`
   prints the plugin. The Dockerfile already fails the build if `nice` or
   `webrtcbin` is missing, because `cargo test --all` (the webrtc loopback test)
   needs both and `cargo fmt/clippy/test` jobs need the `-dev` packages.

## Baseline (master run 49208917483, 2026-12-14, all green)

| Job | Wall time | Of which apt step | Run tests / Clippy / Build |
|---|---|---|---|
| Check & Lint | 1m40s | 39s | clippy 36s |
| Test | 3m25s | 44s | tests 1m41s |
| Build Release | 9m10s | 2m14s | build 6m02s |
| MSRV | 1m07s | none | |

The apt step is 40s to 2m15s on a good day. The 39-minute figure in `linux-deps`
is only its retry worst case. So the image saves roughly 0.5 to 2 minutes per
Linux job (about 3.5 minutes of runner time per run) and, more important,
removes the apt mirror failures as a way for CI to break. The pull of a large
image costs part of that back (typically 20 to 60 s), so expect a modest gain, not
a halving. Measure after the switch with the same `gh api .../jobs` query.

## The change

For the `check`, `test` and `build` jobs (and `test`/`build` in `release.yml`):
add `container:`, drop the `dtolnay/rust-toolchain` step (Rust is in the image),
and drop the `linux-deps` step. Keep `Swatinem/rust-cache`.

```yaml
  check:
    runs-on: ubuntu-24.04
    container:
      image: ghcr.io/developer1010x/open-play-ci:latest
    steps:
      - uses: actions/checkout@v7
      - uses: Swatinem/rust-cache@v2
      # was: dtolnay/rust-toolchain + ./.github/actions/linux-deps
```

The `msrv` job can use `container:` too, with `run: cargo +1.88.0 check ...`
instead of `dtolnay/rust-toolchain@1.88.0`. The macOS and Windows jobs are not
affected. Pin by date tag (`:20261214-abc1234`) rather than `:latest` if
reproducibility matters more than freshness.

Things to check on the first run: `actions/checkout` inside a container needs
`git` (it is in the image); `Swatinem/rust-cache` keys on the runner's rustc, which
is the image's; the `build` job's `packaging/build-deb.sh` needs `dpkg-dev`
(in the image).
