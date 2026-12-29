# .github/workflows

The GitHub Actions workflows. One line per file: what it runs and what starts it. This page does not say whether a workflow passes; the Actions page does.

| File | Name | What it runs | Started by |
|---|---|---|---|
| `android-app.yml` | Android app | Builds the phone and board debug APKs of `android/app` and checks that the board build cannot capture. When `release.yml` calls it, it also builds the APK files to attach. | Push to dev or master and pull requests that touch `android/` or the JNI crates and scripts; by hand; called by `release.yml`. |
| `android-core.yml` | Android core | The tests of the plain-Kotlin modules under `android/`, which replay the vectors in `fixtures/`, and the `scripts/android-*-interop` runs against the Rust code. | Push to dev or master and pull requests that touch `android/`, `fixtures/` or the Rust crates the modules mirror; by hand; called by `release.yml`. |
| `ci-image.yml` | CI image | Builds the container image in `docker/ci/`. | Push to master that touches `docker/ci/` or this file; by hand; weekly. |
| `ci.yml` | CI | fmt, clippy, the repo's script checks, a cross-platform check on macOS and Windows, a Windows build and test, the MSRV, the dependency audit, the tests on Ubuntu, a release build and the `.deb`. | Push to dev or master; pull requests to dev, testing or master; weekly. |
| `coverage.yml` | Coverage | A coverage report. Its header says it is a report and not a gate. | By hand; weekly; a pull request that changes this file. |
| `flatpak.yml` | Flatpak | Builds a single-file Flatpak bundle from `flatpak/org.openplay.OpenPlay.yml` and uploads it with its checksum as a workflow artifact. | By hand; pull requests that touch `flatpak/`, `scripts/flatpak-sources` or this file; callable from another workflow. |
| `macos-dmg.yml` | macOS DMG (dry run) | Builds the `.dmg` with `packaging/build-dmg.sh` and uploads it and the log as a workflow artifact. | By hand; called by `release.yml`; pull requests that touch `packaging/build-dmg.sh` or this file. |
| `nightly.yml` | Nightly | A build of master for testers (`.deb`, tarball, `SHA256SUMS`), kept as a workflow artifact. A scheduled run builds only when master has a new commit. | Daily; by hand. |
| `promotion.yml` | Promotion path | Runs `scripts/check-promotion --self-test`, then the check on the pull request's two branches: code goes branch → dev → testing → master. | A pull request being opened, edited, updated or reopened (`pull_request`; the base branch's copy of the check script runs. Not `pull_request_target`: GitHub blocks that event in public repositories since 2 December 2026). |
| `pr-body.yml` | PR body | Runs `scripts/test-check-pr-body`, then `scripts/check-pr-body` on the pull request's body. | A pull request being opened, edited, updated or reopened. |
| `release.yml` | Release | Runs the checks, builds every platform's files, writes one `SHA256SUMS` and opens a draft GitHub Release. Run by hand it is a dry run that uploads the files as a workflow artifact. | Push of a tag such as `v0.2.0`; by hand. |
| `rerun-unstarted.yml` | Rerun unstarted jobs | Reruns a `CI` run in which every job that did not succeed never got a runner, as `scripts/only-unstarted-jobs` decides. | A `CI` run completing. |
| `uxplay.yml` | UxPlay | Builds the vendored UxPlay with `scripts/build-uxplay` and keeps the binary as an artifact. | By hand; pull requests that touch `third_party/uxplay/`, `patches/uxplay/`, `scripts/build-uxplay` or this file. |
| `windows-installer.yml` | Windows installer (dry run) | Builds the Windows installer with `packaging/windows/build-installer.ps1` and uploads it as a workflow artifact. | By hand; called by `release.yml`; pull requests that touch `packaging/windows/` or this file. |

The composite actions these workflows share are in [`../actions/`](../actions/).

See [../../README.md](../../README.md) for the project, and [`docs/releasing.md`](../../docs/releasing.md) for the release routine.
