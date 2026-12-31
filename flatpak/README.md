# flatpak

The Flatpak packaging of OpenPlay.

| File | What it holds |
|---|---|
| `org.openplay.OpenPlay.yml` | The flatpak-builder manifest: the GNOME runtime and Rust SDK extension, the sandbox permissions (`finish-args`), and three modules: x264, gst-plugins-ugly (for `x264enc`), and OpenPlay itself, built offline from `cargo-sources.json`. It installs the three binaries and the files from `data/` by name. |

`cargo-sources.json` is not committed. [`scripts/flatpak-sources`](../scripts/flatpak-sources) generates it from `Cargo.lock` before a build. `.github/workflows/flatpak.yml` builds the bundle, installs it and checks that the GStreamer elements OpenPlay needs are in the sandbox. It passed in the release dry runs of 31 December 2026; no cast from the Flatpak is on record.

See [../README.md](../README.md) for the project, and [`docs/packaging.md`](../docs/packaging.md) for packaging status and usage.
