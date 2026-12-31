# openplay-capture

Platform abstraction for screen capture. Exposes a single `CaptureSession` type regardless of operating system; the underlying mechanism differs per platform.

## Platform implementations

**Linux** (`portal.rs`) — uses the XDG Desktop Portal via `ashpd`. Opens an `org.freedesktop.portal.ScreenCast` session, asks the user to pick a screen or a single window (screens only if the portal cannot share windows; the choice is remembered through a portal restore token; `forget_screen_choice()` clears it), and returns a PipeWire file descriptor and node ID. GStreamer's `pipewiresrc` element consumes these directly.

**Windows / macOS** (`desktop.rs`) — reports the primary display size only; capture itself is left to GStreamer's `d3d11screencapturesrc` (Windows) or `screencapturesrc`/`avfvideosrc` (macOS) inside the pipeline. The size comes from `GetSystemMetrics` on Windows and CoreGraphics on macOS, falling back to 1920x1080. **Neither capture path has been exercised.**

**macOS, "Second Screen"** (`virtual_display.rs`, EXPERIMENTAL) — `CaptureSession::start_second_screen(size)` adds an extra, empty display named "OpenPlay Second Screen" (the size given, or 1920x1080; 60 Hz; not mirrored) and reports its `CGDirectDisplayID` with `display_id()`. Its pictures are taken with `DisplayFrames` (`display_stream.rs`, CoreGraphics' `CGDisplayStream`: BGRA, with the pointer, only when the screen changes), which the pipeline feeds to an `appsrc`. GStreamer's `avfvideosrc` is not used for this display: in a program with a window it gets no picture of a display added after the program started, and reports no error. The display is there as long as the session: `close()` or dropping it removes it, and macOS removes it with the process. It is made with four classes of CoreGraphics that are in no public header (`CGVirtualDisplayDescriptor`, `CGVirtualDisplaySettings`, `CGVirtualDisplayMode`, `CGVirtualDisplay`), so a macOS update may break it. Each class and selector is looked up at run time; if one is missing the call fails with `CaptureError::SecondScreen("This Mac cannot make an extra screen.")` and no message is sent. Argument types cannot be checked that way. Tried on one Mac (macOS 26.7.3, 31 December 2026) with the by-hand tests below and in casts to one Android tablet (the README's Status table). On Windows `start_second_screen` always fails.

## Public API

```rust
// Start a capture session (shows platform UI on Linux)
let session = CaptureSession::start().await?;

// Or an extra, empty screen ("Second Screen"; Linux portal or macOS).
// The size is used on macOS only: on Linux the pipeline asks for it.
let session = CaptureSession::start_second_screen(Some((1920, 1080))).await?;

// Linux: access the PipeWire fd and node id
let fd = session.pipewire_fd();
let source = session.primary_source(); // Option<&CaptureSource>

// Windows / macOS only: query the display size
let (w, h) = (session.width(), session.height());
```

On Linux the size is in `source.width` / `source.height`.

**`detect_session_type()`** — returns `SessionType::Wayland`, `X11`, or `Unknown` based on `XDG_SESSION_TYPE` on Linux; `SessionType::Native` on other platforms. Only called from tests; nothing uses it at runtime.

**`CaptureError`** — `Portal`, `Cancelled`, `NoScreens`, `UnsupportedSession`, `Platform`, `SecondScreen`.

## Tests

```bash
cargo test -p openplay-capture
```

Two tests are run by hand on a Mac only, because each adds a real, empty display for 3 seconds (the screens may flicker). The second one also needs the Screen Recording permission for the program that runs it:

```bash
cargo test -p openplay-capture --lib -- --ignored --nocapture a_real_extra_screen
cargo test -p openplay-pipeline --lib -- --ignored --nocapture a_real_second_screen
```
