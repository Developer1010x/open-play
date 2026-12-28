//! The virtual camera (a v4l2loopback sink): its path, the policy that decides
//! which device may be opened, and a fake for tests. No real v4l2 call is made
//! anywhere in this crate yet.

use thiserror::Error;

use super::params::StreamParams;

/// Highest `/dev/video<N>` number accepted.
pub const MAX_DEVICE_NUMBER: u16 = 255;

/// The name apps list the PipeWire camera under.
pub const DESKTOP_CAMERA: &str = "OpenPlay Camera";

/// A device path of exactly the form `/dev/video<N>`: ASCII digits, no leading
/// zero, `N <= MAX_DEVICE_NUMBER`. The check is on the text only. It says
/// nothing about what the node is: the real [`VirtualCamera`] must open it
/// without following symlinks (`O_NOFOLLOW`) and confirm by `VIDIOC_QUERYCAP`
/// that it is a loopback device, which is what [`VirtualCamera::is_loopback`]
/// reports. A symlink named like this still passes the text check, so this
/// type is necessary and not sufficient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePath(String);

impl DevicePath {
    /// Refuses anything that is not exactly `/dev/video<number>`.
    pub fn parse(s: &str) -> Result<Self, DeviceError> {
        let digits = s.strip_prefix("/dev/video").ok_or(DeviceError::BadPath)?;
        let ok_shape = !digits.is_empty()
            && digits.len() <= 3
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'));
        if !ok_shape {
            return Err(DeviceError::BadPath);
        }
        match digits.parse::<u16>() {
            Ok(n) if n <= MAX_DEVICE_NUMBER => Ok(Self(s.to_string())),
            _ => Err(DeviceError::BadPath),
        }
    }
    /// The camera OpenPlay offers through the desktop's own camera service
    /// (PipeWire), with no device node. [`DevicePath::parse`] never gives this,
    /// so no text from outside can name it.
    pub fn desktop() -> Self {
        Self(DESKTOP_CAMERA.to_string())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a device path or a camera device was refused, or that it failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeviceError {
    #[error("the device path must be exactly /dev/video<number>")]
    BadPath,
    #[error("no camera device was chosen")]
    NoneChosen,
    #[error("this is not the device the user chose")]
    NotChosen,
    #[error("this is not a loopback (virtual camera) device")]
    NotLoopback,
    #[error("the device is already open")]
    AlreadyOpen,
    #[error("the device failed")]
    Io,
}

/// The sink frames are written to. The real one wraps a v4l2loopback node.
pub trait VirtualCamera {
    fn path(&self) -> &DevicePath;
    /// Whether this really is a virtual camera: a loopback node, not a real
    /// webcam or anything else, or one that OpenPlay makes itself. Asked before
    /// `open`, never assumed from the name.
    fn is_loopback(&self) -> bool;
    fn is_open(&self) -> bool;
    fn open(&mut self, params: &StreamParams) -> Result<(), DeviceError>;
    fn write(&mut self, frame: &[u8]) -> Result<(), DeviceError>;
    fn close(&mut self);
}

/// Which device may be opened: only the one the user chose, and only if it is
/// a loopback device. The default chooses nothing, so nothing is opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevicePolicy {
    chosen: Option<DevicePath>,
}

impl DevicePolicy {
    /// No device chosen: [`check`](Self::check) refuses every camera.
    pub fn none() -> Self {
        Self::default()
    }
    /// The user picked this device (from a list of loopback devices).
    pub fn chosen(path: DevicePath) -> Self {
        Self { chosen: Some(path) }
    }
    /// Passes only the device the user chose, and only if it is a loopback device.
    pub fn check(&self, camera: &dyn VirtualCamera) -> Result<(), DeviceError> {
        let chosen = self.chosen.as_ref().ok_or(DeviceError::NoneChosen)?;
        if camera.path() != chosen {
            return Err(DeviceError::NotChosen);
        }
        if !camera.is_loopback() {
            return Err(DeviceError::NotLoopback);
        }
        Ok(())
    }
}

/// A camera that records what was done to it and holds no frame bytes.
pub struct FakeCamera {
    path: DevicePath,
    loopback: bool,
    open: bool,
    fail_writes: bool,
    pub opens: u32,
    pub closes: u32,
    pub frames_written: u64,
}

impl FakeCamera {
    pub fn new(path: DevicePath, loopback: bool) -> Self {
        Self {
            path,
            loopback,
            open: false,
            fail_writes: false,
            opens: 0,
            closes: 0,
            frames_written: 0,
        }
    }
    /// Sets the flag that makes later writes fail, for tests of that path.
    pub fn fail_writes(&mut self) {
        self.fail_writes = true;
    }
}

impl std::fmt::Debug for FakeCamera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeCamera")
            .field("path", &self.path)
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}

impl VirtualCamera for FakeCamera {
    fn path(&self) -> &DevicePath {
        &self.path
    }
    fn is_loopback(&self) -> bool {
        self.loopback
    }
    fn is_open(&self) -> bool {
        self.open
    }
    fn open(&mut self, _params: &StreamParams) -> Result<(), DeviceError> {
        if self.open {
            return Err(DeviceError::AlreadyOpen);
        }
        self.open = true;
        self.opens += 1;
        Ok(())
    }
    fn write(&mut self, _frame: &[u8]) -> Result<(), DeviceError> {
        if !self.open || self.fail_writes {
            return Err(DeviceError::Io);
        }
        self.frames_written += 1;
        Ok(())
    }
    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.closes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(n: u16) -> DevicePath {
        DevicePath::parse(&format!("/dev/video{n}")).unwrap()
    }

    #[test]
    fn accepts_only_dev_video_n() {
        assert!(DevicePath::parse("/dev/video0").is_ok());
        assert!(DevicePath::parse("/dev/video10").is_ok());
        assert!(DevicePath::parse("/dev/video255").is_ok());
        assert_eq!(
            DevicePath::parse("/dev/video0").unwrap().as_str(),
            "/dev/video0"
        );
    }

    #[test]
    fn refuses_everything_else() {
        for s in [
            "",
            "/dev/video",
            "/dev/video256",
            "/dev/video0000",
            "/dev/video01",
            "/dev/video-1",
            "/dev/video+1",
            "/dev/video1 ",
            "/dev/video1\n",
            "/dev/video1/",
            "/dev/video1/../video2",
            "/dev/../dev/video1",
            "/dev//video1",
            "/dev/./video1",
            "dev/video1",
            "/tmp/dev/video1",
            "/dev/video1\0",
            "/dev/videoA",
            "/dev/video١",
            "/dev/sda",
            "/dev/video0/",
            "//dev/video0",
            "/dev/Video0",
        ] {
            assert_eq!(DevicePath::parse(s), Err(DeviceError::BadPath), "{s:?}");
        }
    }

    #[test]
    fn the_desktop_camera_cannot_be_named_from_outside() {
        assert!(DevicePath::parse(DevicePath::desktop().as_str()).is_err());
    }

    #[test]
    fn policy_opens_nothing_by_default() {
        let cam = FakeCamera::new(path(2), true);
        assert_eq!(
            DevicePolicy::none().check(&cam),
            Err(DeviceError::NoneChosen)
        );
    }

    #[test]
    fn policy_needs_the_chosen_device_and_a_loopback() {
        let p = DevicePolicy::chosen(path(2));
        assert_eq!(p.check(&FakeCamera::new(path(2), true)), Ok(()));
        assert_eq!(
            p.check(&FakeCamera::new(path(3), true)),
            Err(DeviceError::NotChosen)
        );
        assert_eq!(
            p.check(&FakeCamera::new(path(2), false)),
            Err(DeviceError::NotLoopback)
        );
    }
}
