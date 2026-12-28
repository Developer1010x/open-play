# packaging/windows

The Windows installer build. `.github/workflows/windows-installer.yml` runs it.

| File | What it holds |
|---|---|
| `build-installer.ps1` | PowerShell script. Stages `openplay.exe`, `openplay-sender.exe` and `openplay-receiver.exe` with a GStreamer runtime (its DLLs, an allowlist of plugins, the plugin scanner) and the licence files into a folder under the build output, then runs Inno Setup on `openplay.iss`. Writes the setup `.exe` and a `.sha256` file into `dist\`. |
| `openplay.iss` | Inno Setup script. Not run by hand: `build-installer.ps1` passes it the version, the staged folder and the output name. It packs the whole staged folder. |

See [../README.md](../README.md) for the other packaging scripts, and [`docs/packaging.md`](../../docs/packaging.md) for status and usage.
