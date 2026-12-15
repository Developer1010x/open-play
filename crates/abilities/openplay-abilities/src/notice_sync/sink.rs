//! The desktop-notification service, as this module needs it.

use std::sync::{Mutex, MutexGuard};

use thiserror::Error;

use super::Notice;

/// Why the desktop would not show or withdraw a notice. Never holds text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SinkError {
    #[error("the notification service refused the notice")]
    Refused,
    #[error("the notification service failed")]
    Failed,
}

/// Shows and withdraws desktop notifications. Showing a notice whose id is
/// already on screen replaces it.
pub trait NoticeSink {
    fn show(&self, notice: &Notice) -> Result<(), SinkError>;
    fn withdraw(&self, id: &str) -> Result<(), SinkError>;
}

/// Records what it was asked, for tests.
#[derive(Default)]
pub struct FakeNoticeSink {
    state: Mutex<FakeState>,
}

#[derive(Default)]
struct FakeState {
    shown: Vec<Notice>,
    withdrawn: Vec<String>,
    fail_show: bool,
}

fn lock(m: &Mutex<FakeState>) -> MutexGuard<'_, FakeState> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl FakeNoticeSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every `show` call, in order (a replace shows up again).
    pub fn shown(&self) -> Vec<Notice> {
        lock(&self.state).shown.clone()
    }

    /// Every id passed to `withdraw`, in order.
    pub fn withdrawn(&self) -> Vec<String> {
        lock(&self.state).withdrawn.clone()
    }

    /// Make every later `show` fail.
    pub fn set_fail_show(&self, fail: bool) {
        lock(&self.state).fail_show = fail;
    }
}

impl NoticeSink for FakeNoticeSink {
    fn show(&self, notice: &Notice) -> Result<(), SinkError> {
        let mut s = lock(&self.state);
        if s.fail_show {
            return Err(SinkError::Failed);
        }
        s.shown.push(notice.clone());
        Ok(())
    }

    fn withdraw(&self, id: &str) -> Result<(), SinkError> {
        lock(&self.state).withdrawn.push(id.to_string());
        Ok(())
    }
}
