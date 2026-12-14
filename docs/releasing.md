# Releasing

How a version of OpenPlay gets out. Nothing here has been run for a real tag yet:
there has been no release (`git tag` is empty), and the workflow below has been
read and linted but not exercised. Do the dry run first.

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

## The routine

1. **Dry run the pipeline** (any time, changes nothing public). GitHub, Actions,
   *Release*, *Run workflow*. It builds the `.deb`, the tarball and `SHA256SUMS`
   and attaches them to the run as the `release-files` artifact. No release is
   created. Download them and install the `.deb` on a clean machine.
2. **Get the go/no-go** from QA on the milestone.
3. **Bump the version** in a PR: `[workspace.package] version` in `Cargo.toml`,
   refresh `Cargo.lock` (`cargo update -w` or any build), and in `CHANGELOG.md`
   move the *Unreleased* lines under `## [x.y.z] - date`. Merge it.
4. **Check**: `scripts/release-check v0.2.0`. It must say the automated checks
   pass. Then read the four manual gates it prints.
5. **Tag**, exactly as the script prints it:
   ```bash
   git tag -a v0.2.0 -m "OpenPlay 0.2.0"
   git push origin v0.2.0
   ```
6. The *Release* workflow runs: it checks the tag matches `Cargo.toml` and is on
   `master`, runs the tests at the tag, builds, and opens a **draft** GitHub
   Release with the changelog section as notes.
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
builds `OpenPlay-<version>.flatpak` as an artifact and is not yet part of the
release; it is untested (see [packaging.md](packaging.md#flatpak)). Dry runs:

```bash
gh workflow run nightly.yml
gh workflow run flatpak.yml --ref <branch>
```

## Done when

The GitHub Release exists with the `.deb`, the tarball and `SHA256SUMS`
(#91's "done when").

## If something goes wrong

- The workflow fails before the draft: nothing is public. Fix the cause, delete
  the tag (`git push origin :refs/tags/v0.2.0` and `git tag -d v0.2.0`), and tag
  again. Deleting a tag nobody has downloaded is safe; a published release is not
  something to move, so cut a new patch version instead.
- The draft is wrong: delete the draft in the GitHub UI, fix, re-tag as above.

## What the release does not claim

The release notes link to the README's Status table. A release must not say a
feature "works" because it is in the build: say what was tried, and where.
macOS (`.dmg`, #104) and Windows (`.exe`, #110) files are not built by this
workflow; they are separate cards.
