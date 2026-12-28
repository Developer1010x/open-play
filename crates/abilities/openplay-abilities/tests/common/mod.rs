//! Shared test harness for the ability tests: one `Rig` holding the fake
//! platform services, a temp-dir `PairedStore`, an `Abilities`, two device ids
//! and a manual clock. Use it with `mod common;` at the top of a test file.
//!
//! A new ability's test is then a few lines:
//!
//! ```ignore
//! let mut rig = Rig::new();
//! rig.allow(LAPTOP, Ability::Clipboard, Scope::Session);
//! assert!(rig.abilities.is_granted(LAPTOP, Ability::Clipboard));
//! ```
//!
//! Each test binary uses a different part of this, so unused items are fine.
#![allow(dead_code)]

use openplay_abilities::input::Millis;
use openplay_abilities::platform::fake::{
    FakeClipboard, FakeInputCapture, FakeInputInjector, FakeNotifier, FakeUrlOpener,
    FakeVirtualDisplay,
};
use openplay_abilities::platform::InputEvent;
use openplay_abilities::{Abilities, Ability, Outcome, Scope};
use openplay_crypto::pairing::PairedStore;

/// Two paired devices, as ids the way the apps build them.
pub const LAPTOP: &str = "openplay-0123456789abcdef0123456789abcdef";
pub const PHONE: &str = "openplay-fedcba9876543210fedcba9876543210";

/// A clock the test moves by hand.
#[derive(Debug, Default, Clone, Copy)]
pub struct Clock(u64);

impl Clock {
    pub fn now(&self) -> Millis {
        Millis(self.0)
    }

    /// Moves the manual clock forward and gives the new time.
    pub fn advance(&mut self, ms: u64) -> Millis {
        self.0 += ms;
        self.now()
    }
}

/// What an ability test needs: fake services, a store in a temp dir, a clock.
pub struct Rig {
    /// Kept so the directory outlives the store.
    pub dir: tempfile::TempDir,
    pub paired: PairedStore,
    pub abilities: Abilities,
    pub clock: Clock,
    pub opener: FakeUrlOpener,
    pub clipboard: FakeClipboard,
    pub notifier: FakeNotifier,
    pub injector: FakeInputInjector,
    pub display: FakeVirtualDisplay,
}

impl Rig {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paired = PairedStore::new(dir.path().join("paired.json"));
        Rig {
            abilities: Abilities::new(paired.clone()),
            paired,
            dir,
            clock: Clock::default(),
            opener: FakeUrlOpener::default(),
            clipboard: FakeClipboard::default(),
            notifier: FakeNotifier::default(),
            injector: FakeInputInjector::default(),
            display: FakeVirtualDisplay::default(),
        }
    }

    /// A second `Abilities` over the same paired-device store.
    pub fn new_abilities(&self) -> Abilities {
        Abilities::new(self.paired.clone())
    }

    /// A capture that plays back `events`, then ends.
    pub fn capture(events: impl IntoIterator<Item = InputEvent>) -> FakeInputCapture {
        FakeInputCapture::new(events)
    }

    /// Remember `device` so an "always" grant is allowed for it.
    pub fn remember(&self, device: &str) {
        self.paired.remember(device, "secret").unwrap();
    }

    /// Ask for `ability` as `device` ("Laptop") and answer Allow.
    pub fn allow(&mut self, device: &str, ability: Ability, scope: Scope) -> Outcome {
        let id = self
            .abilities
            .request(device, "Laptop", ability, scope)
            .unwrap()
            .id();
        self.abilities.decide(id, true)
    }
}
