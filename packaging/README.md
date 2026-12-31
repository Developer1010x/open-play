# packaging

Scripts that turn an already-compiled release tree into an installable package. Each expects `cargo build --release` to have run first. `.github/workflows/release.yml` runs them all for a release tag.

| Name | What it holds |
|---|---|
| `build-deb.sh` | Builds a `.deb` with `dpkg-deb`. Runtime dependencies come from `dpkg-shlibdeps` on the shipped binaries, plus an explicit list of GStreamer plugin packages. Installs the three programs and the files from `data/` by name, and UxPlay if `scripts/build-uxplay` was run before. Usage: `packaging/build-deb.sh [output-dir]`. |
| `build-dmg.sh` | macOS only. Builds `OpenPlay.app` with the Homebrew GStreamer copied inside, rewrites library paths to `@rpath`, signs ad hoc, and makes a `.dmg` that is not signed with an Apple certificate. Usage: `packaging/build-dmg.sh [output-dir]`. |
| [`windows/`](windows/README.md) | The Windows installer: a PowerShell staging script and an Inno Setup script. Also the script that packs the NekoDrop plugin (`tools/openplay-nekodrop-plugin`). |

The Flatpak manifest is in [`../flatpak/`](../flatpak/README.md).

See [../README.md](../README.md) for the project, and [`docs/packaging.md`](../docs/packaging.md) for packaging status and usage.
