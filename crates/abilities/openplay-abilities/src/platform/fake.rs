//! In-memory stand-ins for the OS services, for tests on any machine.
//!
//! Each one records what it was asked to do so a test can check it. They
//! apply the same input checks as the real implementations (for example
//! [`check_link_url`]), so a test against a fake cannot pass something the
//! real one would refuse.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Mutex, MutexGuard};

use url::Url;

use super::{
    check_link_url, Clipboard, DisplayId, InputCapture, InputEvent, InputInjector, Notice,
    Notifier, ServiceError, UrlOpener, VirtualDisplay,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records the links it was asked to open.
#[derive(Default)]
pub struct FakeUrlOpener {
    opened: Mutex<Vec<Url>>,
}

impl FakeUrlOpener {
    /// Every URL that passed the check, in the order it was opened.
    pub fn opened(&self) -> Vec<Url> {
        lock(&self.opened).clone()
    }
}

impl UrlOpener for FakeUrlOpener {
    fn open_url(&self, url: &Url) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let result = check_link_url(url).map(|()| lock(&self.opened).push(url.clone()));
        async move { result }
    }
}

/// A clipboard held in memory.
#[derive(Default)]
pub struct FakeClipboard {
    text: Mutex<Option<String>>,
}

impl Clipboard for FakeClipboard {
    fn read_text(&self) -> impl Future<Output = Result<Option<String>, ServiceError>> + Send {
        let text = lock(&self.text).clone();
        async move { Ok(text) }
    }

    fn write_text(&self, text: &str) -> impl Future<Output = Result<(), ServiceError>> + Send {
        *lock(&self.text) = Some(text.to_string());
        async { Ok(()) }
    }
}

/// Records the notices it was asked to show.
#[derive(Default)]
pub struct FakeNotifier {
    shown: Mutex<Vec<Notice>>,
}

impl FakeNotifier {
    /// Every notice it was asked to show, in order.
    pub fn shown(&self) -> Vec<Notice> {
        lock(&self.shown).clone()
    }
}

impl Notifier for FakeNotifier {
    fn notify(&self, notice: &Notice) -> impl Future<Output = Result<(), ServiceError>> + Send {
        lock(&self.shown).push(notice.clone());
        async { Ok(()) }
    }
}

/// Records the events it was asked to inject.
#[derive(Default)]
pub struct FakeInputInjector {
    injected: Mutex<Vec<InputEvent>>,
}

impl FakeInputInjector {
    /// Every event it was asked to inject, in order.
    pub fn injected(&self) -> Vec<InputEvent> {
        lock(&self.injected).clone()
    }
}

impl InputInjector for FakeInputInjector {
    fn inject(&self, event: InputEvent) -> impl Future<Output = Result<(), ServiceError>> + Send {
        lock(&self.injected).push(event);
        async { Ok(()) }
    }
}

/// Plays back a fixed list of events, then reports capture ended.
#[derive(Default)]
pub struct FakeInputCapture {
    events: VecDeque<InputEvent>,
}

impl FakeInputCapture {
    /// The events to hand out, in order.
    pub fn new(events: impl IntoIterator<Item = InputEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
        }
    }
}

impl InputCapture for FakeInputCapture {
    fn next_event(
        &mut self,
    ) -> impl Future<Output = Result<Option<InputEvent>, ServiceError>> + Send {
        let event = self.events.pop_front();
        async move { Ok(event) }
    }
}

/// Keeps a list of the displays it has made.
#[derive(Debug, Default)]
pub struct FakeVirtualDisplay {
    displays: Vec<(DisplayId, u32, u32)>,
    next: u64,
}

impl FakeVirtualDisplay {
    /// The displays that exist now: id, width, height.
    pub fn displays(&self) -> &[(DisplayId, u32, u32)] {
        &self.displays
    }
}

impl VirtualDisplay for FakeVirtualDisplay {
    fn create(
        &mut self,
        width: u32,
        height: u32,
    ) -> impl Future<Output = Result<DisplayId, ServiceError>> + Send {
        let result = if width == 0 || height == 0 {
            Err(ServiceError::NotAllowed("a display needs a size"))
        } else {
            self.next += 1;
            let id = DisplayId(self.next);
            self.displays.push((id, width, height));
            Ok(id)
        };
        async move { result }
    }

    fn remove(&mut self, id: DisplayId) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let before = self.displays.len();
        self.displays.retain(|(d, _, _)| *d != id);
        let result = if self.displays.len() < before {
            Ok(())
        } else {
            Err(ServiceError::Failed("no such display".to_string()))
        };
        async move { result }
    }
}
