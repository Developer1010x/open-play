# packaging/windows

The Windows installer build, which `.github/workflows/windows-installer.yml` runs, and the script that packs the NekoDrop plugin.

| File | What it holds |
|---|---|
| `build-installer.ps1` | PowerShell script. Stages `openplay.exe`, `openplay-sender.exe` and `openplay-receiver.exe` with a GStreamer runtime (its DLLs, an allowlist of plugins, the plugin scanner) and the licence files into a folder under the build output, then runs Inno Setup on `openplay.iss`. Writes the setup `.exe` and a `.sha256` file into `dist\`. |
| `pack-nekodrop-plugin.ps1` | PowerShell script. Packs `tools/openplay-nekodrop-plugin/plugin.json`, an already built `openplay-nekodrop-plugin.exe`, the licence and a `NOTICE.txt` (source address, commit, where the licences of the crates inside are) into `dist\<id>-<version>.nekoplugin` (a zip, as the Windows app NekoDrop installs plugins), with a `.sha256` file. CI's `Windows build and test` job runs it and publishes nothing. Never run on a Windows computer by a person; the package was never installed in NekoDrop. |
| `openplay.iss` | Inno Setup script. Not run by hand: `build-installer.ps1` passes it the version, the staged folder and the output name. It packs the whole staged folder. |

See [../README.md](../README.md) for the other packaging scripts, and [`docs/packaging.md`](../../docs/packaging.md) for status and usage.
