//! Camera Link, first slice (issue #115): the rules for using a phone as this
//! computer's webcam, with no network, no GStreamer, no Android app and no real
//! v4l2 call. Built and unit-tested only. The messages on the `camera` data
//! channel are in `wire.rs`; no app opens that channel yet, so nothing here
//! has ever received a frame from a phone or written one to a real
//! `/dev/video` device.
//!
//! - [`CameraLink`]: the one session, `Idle -> Asked -> Allowed -> Streaming
//!   -> Stopped`. It needs [`Ability::Camera`] granted for this session and an
//!   explicit Allow from a person before any frame is accepted. A second phone
//!   gets [`AskError::Busy`]; ending a session for one phone never touches
//!   another's. There is no timeout that accepts.
//! - [`StreamParams`]: width, height, frame rate and bit rate checked against
//!   fixed bounds, H.264 only. Nothing is clamped; an odd value is refused.
//! - [`VirtualCamera`], [`DevicePath`], [`DevicePolicy`]: the v4l2loopback
//!   sink, a strict `/dev/video<N>` path check, and a policy that opens only
//!   the loopback device the user chose.
//! - [`FrameQueue`] and [`Watchdog`]: a bounded drop-oldest queue with
//!   counters, and a stall / rate / size check on every frame.
//! - [`Indicator`]: the "camera is on" state. The window must show it whenever
//!   it is [`Indicator::On`]; it is derived from the state and from the device
//!   itself, so the camera cannot run invisibly.
//!
//! **Privacy:** no type here prints frame bytes in `Debug`, nothing logs, and
//! nothing writes a frame to disk. Frames go from the queue to the
//! [`VirtualCamera`] and nowhere else.
//!
//! [`Ability::Camera`]: crate::Ability::Camera

mod device;
mod params;
mod queue;
mod session;
mod wire;

pub use device::{
    DeviceError, DevicePath, DevicePolicy, FakeCamera, VirtualCamera, DESKTOP_CAMERA,
    MAX_DEVICE_NUMBER,
};
pub use params::{
    Codec, ParamError, StreamParams, MAX_BITRATE_KBPS, MAX_FPS, MAX_HEIGHT, MAX_WIDTH,
    MIN_BITRATE_KBPS, MIN_FPS, MIN_HEIGHT, MIN_WIDTH,
};
pub use queue::{Frame, FrameQueue, FrameRefused, QueueCounters, Watchdog, WatchdogConfig};
pub use session::{
    AskError, CameraLink, CameraState, DecideResult, FrameError, Indicator, StartError, StopReason,
};
pub use wire::{
    encode_frame, encode_start, encode_started, encode_stop, read_from_computer, CameraReader,
    CameraWireError, FromComputer, FromPhone, StartRequest, StopCode, CAMERA_CHANNEL_LABEL,
    MAX_CAMERA_MESSAGE_BYTES,
};
