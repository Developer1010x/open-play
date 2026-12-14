//! Shows the `common::Rig` harness: what a new ability's test looks like.

use openplay_abilities::platform::{Clipboard, InputEvent, InputInjector};
use openplay_abilities::{Ability, Outcome, Scope};

mod common;
use common::{Rig, LAPTOP, PHONE};

#[tokio::test]
async fn a_clipboard_write_needs_a_grant_the_rig_can_give() {
    let mut rig = Rig::new();
    assert!(!rig.abilities.is_granted(LAPTOP, Ability::Clipboard));
    let outcome = rig.allow(LAPTOP, Ability::Clipboard, Scope::Session);
    assert!(matches!(outcome, Outcome::Granted(_)));
    assert!(rig.abilities.is_granted(LAPTOP, Ability::Clipboard));
    assert!(!rig.abilities.is_granted(PHONE, Ability::Clipboard));

    rig.clipboard.write_text("hello").await.unwrap();
    assert_eq!(
        rig.clipboard.read_text().await.unwrap().as_deref(),
        Some("hello")
    );
}

#[tokio::test]
async fn the_rig_fakes_record_and_the_clock_moves_by_hand() {
    let mut rig = Rig::new();
    let event = InputEvent::Key {
        code: 30,
        pressed: true,
    };
    rig.injector.inject(event).await.unwrap();
    assert_eq!(rig.injector.injected(), vec![event]);
    assert!(rig.notifier.shown().is_empty());
    assert_eq!(rig.clock.now().0, 0);
    assert_eq!(rig.clock.advance(250).0, 250);
}

#[test]
fn an_always_grant_needs_a_remembered_device() {
    let mut rig = Rig::new();
    rig.remember(LAPTOP);
    let outcome = rig.allow(LAPTOP, Ability::Link, Scope::Always);
    assert!(matches!(outcome, Outcome::Granted(_)));
    assert!(rig.dir.path().exists());
}
