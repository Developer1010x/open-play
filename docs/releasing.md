# Releasing

How a version of OpenPlay gets out. The examples use 1.0.0; put your version in their
place. v0.2.0 was released with Linux files only. Since then a tag builds every
platform. That pipeline has been run as a dry run, so do one before each tag.

Tagging and publishing are seen by everybody, so a person does both. Scripts check,
build and prepare; they never tag and never publish.

## What a tag builds

`release.yml`, in this order:

1. **Check the tag** against `[workspace.package] version` and `master`.
2. **Checks on Linux** (ubuntu-24.04), in parallel; nothing is built unless all
   pass: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo deny check`
   (job *Format, Clippy, dependency audit*), `cargo test --locked --all`
   (*Test*), and the Android core module tests with their Rust interop checks
   (`android-core.yml`, called).
3. **Builds, in parallel.** Each platform workflow is called as it is, so a tag
   builds exactly what that workflow's own dry run builds. `<v>` is the version:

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
5. **Publish** (pushed tag only): a draft release with those files and `SHA256SUMS`.
   Its notes are the `CHANGELOG.md` section of the version. Without one it stops.

For 1.0.0 that is:

```
openplay_1.0.0_amd64.deb
openplay-1.0.0-linux-x86_64.tar.gz
OpenPlay-1.0.0.flatpak
OpenPlay-1.0.0-macos-arm64.dmg
OpenPlay-1.0.0-windows-x64-setup.exe
OpenPlay-1.0.0-android-phone.apk    (OpenPlay-1.0.0-android-phone-debug.apk without the secrets)
OpenPlay-1.0.0-android-board.apk    (OpenPlay-1.0.0-android-board-debug.apk without the secrets)
SHA256SUMS
```

There is no signing step for macOS and Windows, and so no secret for it. The `.dmg` is
signed ad hoc only and the installer not at all, so both systems warn at the first
start.

### Android signing secrets

Optional. Without them the release attaches the debug APKs, named `-debug`
(signed with a throwaway key, not for distribution) and the run shows a warning.
To ship signed APKs, set these repository secrets (Settings, Secrets and
variables, Actions); never commit a keystore. The first one switches signing on, and
then all four are needed:

| Secret | Value |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | the release keystore, `base64 < release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore's password |
| `ANDROID_KEY_ALIAS` | the key's alias |
| `ANDROID_KEY_PASSWORD` | the key's password |

With them, `android-app.yml` decodes the keystore into the runner's temp folder,
builds `assemblePhoneRelease` and `assembleBoardRelease` (signing config in
`android/app/build.gradle.kts`, read from `OPENPLAY_ANDROID_*` environment
variables) and runs `verifyBoardReleaseNoCapture`. No run with the secrets set is on
record, so do a dry run after setting them. An app installed from a `-debug` file has
another key: it must be removed before the signed one can be installed. Losing the key means the app can never be updated in place: keep
a copy outside GitHub.

## Files that carry the version

Change them in one pull request:

| File | What to change |
|---|---|
| `Cargo.toml` | `version` under `[workspace.package]`. The programs, the About pages, the `.deb`, the `.dmg`, the installer and the Flatpak take it from here |
| `Cargo.lock` | refresh it with `cargo update -w` or any build; CI uses `--locked` |
| `tools/openplay-nekodrop-plugin/plugin.json` | `version`, without anything after a dash. Its test fails otherwise: `cargo test -p openplay-nekodrop-plugin --test manifest` |
| `android/app/build.gradle.kts` | `versionName`, and `versionCode` up by one |
| `data/org.openplay.OpenPlay.metainfo.xml` | a new `<release>` entry |
| `CHANGELOG.md` | the *Unreleased* lines move under `## [1.0.0] - date` |
| `.github/ISSUE_TEMPLATE/bug_report.yml` | the example in the version field |

`plugin.json` is the one that was forgotten in the bump to 1.0.0 and had to follow in a
second commit. `scripts/release-check` looks only at `Cargo.toml`, `Cargo.lock` and
`CHANGELOG.md`, so check the others yourself:

```bash
git grep -n "1\.0\.0" -- Cargo.toml tools/openplay-nekodrop-plugin/plugin.json \
  android/app/build.gradle.kts data/org.openplay.OpenPlay.metainfo.xml CHANGELOG.md
```

## The routine

1. **Dry run the pipeline** (any time, changes nothing public). GitHub, Actions,
   *Release*, *Run workflow*, or
   `gh workflow run release.yml --ref <branch>`. It runs every check and every
   platform build above and attaches the files and `SHA256SUMS` to the run as
   the `release-files` artifact. No release is created. If a single job fails,
   re-run that job only (`gh run rerun --job <job-id>`). Download the files and try
   them on clean machines.
2. **Get the go/no-go** from the person who tests, on a sheet as in
   [formats/go-no-go.md](formats/go-no-go.md). The sheets of earlier versions are in
   [qa/](qa/README.md).
3. **Bump the version** in a pull request into `master`: every file in
   [the table above](#files-that-carry-the-version). Read the moved changelog section
   once as the public release notes it becomes, and take out lines that later work
   made untrue. A tag on a commit that is not on `master` is refused.
4. **Check**: on an up to date `master`, run `scripts/release-check v1.0.0`. It must say
   that the automated checks pass: the tag name, the branch, a clean tree, the version,
   the lock file, an unused tag, the changelog section, and green CI on that commit.
   Then go through the four manual gates it prints.
5. **Tag**, exactly as the script prints it:
   ```bash
   git tag -a v1.0.0 -m "OpenPlay 1.0.0"
   git push origin v1.0.0
   ```
6. The *Release* workflow runs: it checks the tag matches `Cargo.toml` and is on
   `master`, runs the checks at the tag, builds every platform, and opens a
   **draft** GitHub Release with the changelog section as notes.
7. **Read the draft.** `scripts/verify-release v1.0.0` downloads its files and checks
   them against `SHA256SUMS`. Read the notes, then publish it by hand.

A version with a dash (`v1.1.0-beta`) is marked *pre-release*.

## Release notes

`scripts/release-notes 1.0.0 [v0.2.0]` prints the `CHANGELOG.md` section for the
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
  the tag (`git push origin :refs/tags/v1.0.0` and `git tag -d v1.0.0`), and tag
  again. Deleting a tag nobody has downloaded is safe; a published release is not
  something to move, so cut a new patch version instead.
- The draft is wrong: delete the draft in the GitHub UI, fix, re-tag as above.

## What the release does not claim

The release notes link to the README's Status table. A release must not say a
feature "works" because it is in the build: say what was tried, and where.
The workflow builds the files and starts some of them, but nobody casts with them
there. What was tried of each package is in [packaging.md](packaging.md).
