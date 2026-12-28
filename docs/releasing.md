# Releasing

How a version of OpenPlay gets out. v0.2.0 was released with the Linux files
only. Since then a tag builds every platform (below); that pipeline has been
dry-run but not yet run for a real tag, so do the dry run first.

Tagging and publishing are outward-facing, so a person does both. Scripts check,
build and prepare; they never tag and never publish.

## Who does what (sprint cards)

| Step | Card | Owner |
|---|---|---|
| Release workflow (this file's `release.yml`; can be refined) | #107 K2 | Karthik |
| QA go/no-go for v0.2.0 | #103 N4 | Nikhil |
| QA go/no-go for the beta | #105 N6 | Nikhil |
| Cut the tag | #91 P10 | Prajwall |
| Check and publish the draft | #111 K6 | Karthik |

## What a tag builds

`release.yml`, in this order:

1. **Check the tag** against `[workspace.package] version` and `master`.
2. **Checks on Linux** (ubuntu-24.04), in parallel; nothing is built unless all
   pass: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo deny check`
   (job *Format, Clippy, dependency audit*), `cargo test --locked --all`
   (*Test*), and the Android core module tests with their Rust interop checks
   (`android-core.yml`, called).
3. **Builds, in parallel.** Each platform workflow is called as it is, so a tag
   builds exactly what that workflow's own dry run builds:

   | Platform | Built by | File | Signed |
   |---|---|---|---|
   | Linux | `release.yml` job *Linux* | `openplay_<v>_amd64.deb`, `openplay-<v>-linux-x86_64.tar.gz` | no |
   | macOS | `macos-dmg.yml` | `OpenPlay-<v>-macos-arm64.dmg` | no |
   | Windows | `windows-installer.yml` | `OpenPlay-<v>-windows-x64-setup.exe` | no |
   | Android | `android-app.yml` | `OpenPlay-<v>-android-phone.apk` and `-board.apk`, or `-phone-debug.apk` and `-board-debug.apk` | release key if the secrets below are set, else debug key |
   | Flatpak | `flatpak.yml` | `OpenPlay-<v>.flatpak` | no |

   The Android job also runs the board no-capture check and
   `scripts/android-api-check`, as on every pull request.
4. **Collect**: one `SHA256SUMS` over every file, uploaded as the
   `release-files` artifact.
5. **Publish** (pushed tag only): a draft release with those files.

The macOS and Windows files are unsigned and have not been tried on a real
machine; the release notes say so.

### Android signing secrets

Optional. Without them the release attaches the debug APKs, named `-debug`
(signed with a throwaway key, not for distribution) and the run shows a warning.
To ship signed APKs, set these repository secrets (Settings, Secrets and
variables, Actions); never commit a keystore:

| Secret | Value |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | the release keystore, `base64 < release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore's password |
| `ANDROID_KEY_ALIAS` | the key's alias |
| `ANDROID_KEY_PASSWORD` | the key's password |

With them, `android-app.yml` decodes the keystore into the runner's temp folder,
builds `assemblePhoneRelease` and `assembleBoardRelease` (signing config in
`android/app/build.gradle.kts`, read from `OPENPLAY_ANDROID_*` environment
variables) and runs `verifyBoardReleaseNoCapture`. This signed path has not yet
run: the first run with the secrets set is its test, so do a dry run after
setting them. Losing the key means the app can never be updated in place: keep
a copy outside GitHub.

## The routine

1. **Dry run the pipeline** (any time, changes nothing public). GitHub, Actions,
   *Release*, *Run workflow*, or
   `gh workflow run release.yml --ref <branch>`. It runs every check and every
   platform build above and attaches the files and `SHA256SUMS` to the run as
   the `release-files` artifact. No release is created. It takes about half an
   hour of runner time across all jobs, so run it once, and if a single job
   fails re-run that job only (`gh run rerun <run-id> --job <job-id>`).
   Download the files and try them on clean machines.
2. **Get the go/no-go** from QA on the milestone.
3. **Bump the version** in a PR: `[workspace.package] version` in `Cargo.toml`,
   refresh `Cargo.lock` (`cargo update -w` or any build), and in `CHANGELOG.md`
   move the *Unreleased* lines under `## [x.y.z] - date`. In
   `android/app/build.gradle.kts` set `versionName` to the same version and
   raise `versionCode` by one (it must go up with every release after the
   first, or a phone refuses the update). Read the moved changelog section
   once as the public release notes it becomes, and take out lines that later
   work made untrue. Merge it into `dev`.
   Then bring it to `master`: `scripts/promote testing`, and when its checks
   are green `scripts/promote testing --apply`; try that build by hand; then
   `scripts/promote master` and `scripts/promote master --apply`. A tag on a
   commit that is not on `master` is refused.
4. **Check**: `scripts/release-check v0.2.0`. It must say the automated checks
   pass. Then read the four manual gates it prints.
5. **Tag**, exactly as the script prints it:
   ```bash
   git tag -a v0.2.0 -m "OpenPlay 0.2.0"
   git push origin v0.2.0
   ```
6. The *Release* workflow runs: it checks the tag matches `Cargo.toml` and is on
   `master`, runs the checks at the tag, builds every platform, and opens a
   **draft** GitHub Release with the changelog section as notes.
7. **Read the draft** (files, notes, `SHA256SUMS`), then publish it by hand.

A tag with a dash (`v0.3.0-beta`) is marked *pre-release*.

## Release notes

`scripts/release-notes 0.2.0 [v0.1.0]` prints the `CHANGELOG.md` section for the
version (the same lookup `release.yml` uses) and, under it, "Merged since
<previous tag>": the subject of every commit since the previous tag. Use it to
fill in a thin changelog section. It is a draft: the `release-notes` agent can
turn the list into plain English, and a person still reads it before publishing.

## Nightly builds and the Flatpak

`nightly.yml` builds `master` every day when it has a new commit and keeps the
files as a workflow artifact for 14 days; it creates no release. `flatpak.yml`
builds `OpenPlay-<version>.flatpak` as an artifact; a tag runs it as part of the
release (see [packaging.md](packaging.md#flatpak)). Dry runs:

```bash
gh workflow run nightly.yml
gh workflow run flatpak.yml --ref <branch>
```

## Done when

The GitHub Release exists with the files of every platform in the table above
and `SHA256SUMS`.

## If something goes wrong

- The workflow fails before the draft: nothing is public. Fix the cause, delete
  the tag (`git push origin :refs/tags/v0.2.0` and `git tag -d v0.2.0`), and tag
  again. Deleting a tag nobody has downloaded is safe; a published release is not
  something to move, so cut a new patch version instead.
- The draft is wrong: delete the draft in the GitHub UI, fix, re-tag as above.

## What the release does not claim

The release notes link to the README's Status table. A release must not say a
feature "works" because it is in the build: say what was tried, and where.
The `.dmg`, the Windows installer and the Flatpak are built by CI and have not
been installed and run on a real machine by the release; say so until someone has.
