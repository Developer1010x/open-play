# .github/actions/windows-deps

A composite action that installs GStreamer on a Windows runner. The Windows counterpart of `linux-deps`.

| File | What it holds |
|---|---|
| `action.yml` | Downloads the official GStreamer MSVC installer (cached between runs), checks its SHA-256 and installs it, so that a Windows runner can compile the workspace and run its tests. The `gst-version` and `gst-sha256` inputs choose the release. |

Used by `ci.yml`. The workflow that builds the Windows installer pins the same GStreamer version; change them together.

See [../../../README.md](../../../README.md) for the project.
