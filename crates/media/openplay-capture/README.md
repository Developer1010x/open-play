# openplay-capture

Platform abstraction for screen capture. Exposes a single `CaptureSession` type regardless of operating system; the underlying mechanism differs per platform.

## Platform implementations

**Linux** (`portal.rs`) — uses the XDG Desktop Portal via `ashpd`. Opens an `org.freedesktop.portal.ScreenCast` session, asks the user to pick a screen or a single window (screens only if the portal cannot share windows; the choice is remembered through a portal restore token; `forget_screen_choice()` clears it), and returns a PipeWire file descriptor and node ID. GStreamer's `pipewiresrc` element consumes these directly.

**Windows / macOS** (`desktop.rs`) — reports the primary display size only; capture itself is left to GStreamer's `d3d11screencapturesrc` (Windows) or `screencapturesrc`/`avfvideosrc` (macOS) inside the pipeline. The size comes from `GetSystemMetrics` on Windows and CoreGraphics on macOS, falling back to 1920x1080. **Neither capture path has been exercised.**

## Public API

```rust
// Start a capture session (shows platform UI on Linux)
let session = CaptureSession::start().await?;

// Linux: access the PipeWire fd and node id
let fd = session.pipewire_fd();
let source = session.primary_source(); // Option<&CaptureSource>

// Windows / macOS only: query the display size
let (w, h) = (session.width(), session.height());
```

On Linux the size is in `source.width` / `source.height`.

**`detect_session_type()`** — returns `SessionType::Wayland`, `X11`, or `Unknown` based on `XDG_SESSION_TYPE` on Linux; `SessionType::Native` on other platforms. Only called from tests; nothing uses it at runtime.

**`CaptureError`** — `Portal`, `Cancelled`, `NoScreens`, `UnsupportedSession`, `Platform`.

## Tests

```bash
cargo test -p openplay-capture
```
