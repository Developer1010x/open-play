//! In-process tests of the ability consent rules, with the fake platform.

use std::collections::BTreeSet;

use openplay_abilities::platform::fake::{
    FakeClipboard, FakeInputCapture, FakeInputInjector, FakeNotifier, FakeUrlOpener,
    FakeVirtualDisplay,
};
use openplay_abilities::platform::{
    Clipboard, InputCapture, InputEvent, InputInjector, Notice, Notifier, ServiceError, UrlOpener,
    VirtualDisplay,
};
use openplay_abilities::{
    Abilities, Ability, LinkOutcome, LinkPrompt, OfferError, Outcome, RequestError, Scope,
};
use openplay_crypto::pairing::PairedStore;
use url::Url;

const LAPTOP: &str = "openplay-0123456789abcdef0123456789abcdef";
const PHONE: &str = "openplay-fedcba9876543210fedcba9876543210";

struct Fixture {
    _dir: tempfile::TempDir,
    paired: PairedStore,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paired = PairedStore::new(dir.path().join("paired.json"));
    Fixture { _dir: dir, paired }
}

fn abilities(f: &Fixture) -> Abilities {
    Abilities::new(f.paired.clone())
}

fn allow(a: &mut Abilities, device: &str, ability: Ability, scope: Scope) -> Outcome {
    let id = a.request(device, "Laptop", ability, scope).unwrap().id();
    a.decide(id, true)
}

#[test]
fn a_request_prompts_and_grants_nothing_yet() {
    let f = fixture();
    let mut a = abilities(&f);
    let prompt = a
        .request(LAPTOP, "Bhavana's laptop", Ability::Input, Scope::Session)
        .unwrap();
    assert_eq!(prompt.display_name(), "Bhavana's laptop");
    assert_eq!(prompt.ability(), Ability::Input);
    assert_eq!(
        prompt.text(),
        "Bhavana's laptop (name chosen by the sender) wants to use its keyboard and mouse to control this computer. It will be able to do anything you can do here"
    );
    assert!(a.prompt().is_some());
    assert!(!a.is_granted(LAPTOP, Ability::Input));
}

#[test]
fn allow_grants_for_this_session_only() {
    let f = fixture();
    let mut a = abilities(&f);
    let outcome = allow(&mut a, LAPTOP, Ability::Clipboard, Scope::default());
    let Outcome::Granted(grant) = outcome else {
        panic!("expected a grant, got {outcome:?}");
    };
    assert_eq!(grant.scope, Scope::Session);
    assert!(a.is_granted(LAPTOP, Ability::Clipboard));
    assert!(a.prompt().is_none(), "the answered prompt is gone");
    // Allowing one ability allows nothing else.
    for other in Ability::ALL {
        if other != Ability::Clipboard {
            assert!(!a.is_granted(LAPTOP, other), "{other:?} was not asked for");
        }
    }
    assert!(!a.is_granted(PHONE, Ability::Clipboard));
}

#[test]
fn deny_grants_nothing() {
    let f = fixture();
    let mut a = abilities(&f);
    let id = a
        .request(LAPTOP, "Laptop", Ability::Files, Scope::Session)
        .unwrap()
        .id();
    assert_eq!(
        a.decide(id, false),
        Outcome::Denied {
            device_id: LAPTOP.to_string(),
            ability: Ability::Files
        }
    );
    assert!(!a.is_granted(LAPTOP, Ability::Files));
    assert!(a.prompt().is_none());
}

#[test]
fn session_end_clears_session_grants() {
    let f = fixture();
    let mut a = abilities(&f);
    allow(&mut a, LAPTOP, Ability::Input, Scope::Session);
    allow(&mut a, PHONE, Ability::Input, Scope::Session);
    a.end_session(LAPTOP);
    assert!(!a.is_granted(LAPTOP, Ability::Input));
    assert!(
        a.is_granted(PHONE, Ability::Input),
        "another device's session is untouched"
    );
}

/// The two ends of an ability link, as the apps would hold them: the device
/// that was asked keeps the grants; the asking device keeps what it was told.
/// The messages stand in for the protocol v3 envelope, which is a separate job.
enum Message {
    Granted(Ability),
    Stop(Ability),
}

#[test]
fn stop_on_either_side_revokes() {
    let f = fixture();
    let mut receiver = abilities(&f);
    let mut sender_holds: BTreeSet<Ability> = BTreeSet::new();

    fn deliver_to_sender(m: Message, held: &mut BTreeSet<Ability>) {
        match m {
            Message::Granted(ability) => held.insert(ability),
            Message::Stop(ability) => held.remove(&ability),
        };
    }

    // Grant twice, stop once from each side.
    for ability in [Ability::Input, Ability::Clipboard] {
        let Outcome::Granted(g) = allow(&mut receiver, LAPTOP, ability, Scope::Session) else {
            panic!("not granted");
        };
        deliver_to_sender(Message::Granted(g.ability), &mut sender_holds);
    }
    assert_eq!(sender_holds.len(), 2);

    // Stop pressed on the receiver: revoke here, tell the sender.
    assert!(receiver.stop(LAPTOP, Ability::Input));
    deliver_to_sender(Message::Stop(Ability::Input), &mut sender_holds);
    assert!(!receiver.is_granted(LAPTOP, Ability::Input));
    assert!(!sender_holds.contains(&Ability::Input));

    // Stop pressed on the sender: it forgets, tells the receiver, which revokes.
    sender_holds.remove(&Ability::Clipboard);
    let from_sender = Message::Stop(Ability::Clipboard);
    if let Message::Stop(ability) = from_sender {
        assert!(receiver.stop(LAPTOP, ability));
    }
    assert!(!receiver.is_granted(LAPTOP, Ability::Clipboard));
    assert!(sender_holds.is_empty());

    // A second Stop finds nothing.
    assert!(!receiver.stop(LAPTOP, Ability::Clipboard));
}

#[test]
fn a_second_request_while_a_prompt_is_open_gets_busy() {
    let f = fixture();
    let mut a = abilities(&f);
    let first = a
        .request(LAPTOP, "Laptop", Ability::Input, Scope::Session)
        .unwrap()
        .clone();

    // Another device, and the same device for another ability: both Busy.
    assert_eq!(
        a.request(PHONE, "Phone", Ability::Clipboard, Scope::Session),
        Err(RequestError::Busy)
    );
    assert_eq!(
        a.request(LAPTOP, "Renamed", Ability::Clipboard, Scope::Session),
        Err(RequestError::Busy)
    );
    // The prompt on screen did not change under the person's click.
    assert_eq!(a.prompt(), Some(&first));

    // Once answered, the next request may prompt.
    a.decide(first.id(), false);
    assert!(a
        .request(PHONE, "Phone", Ability::Clipboard, Scope::Session)
        .is_ok());
}

#[test]
fn an_answer_for_another_prompt_changes_nothing() {
    let f = fixture();
    let mut a = abilities(&f);
    let old = a
        .request(LAPTOP, "Laptop", Ability::Input, Scope::Session)
        .unwrap()
        .id();
    a.decide(old, false);
    let current = a
        .request(PHONE, "Phone", Ability::Input, Scope::Session)
        .unwrap()
        .id();
    assert_ne!(old, current);
    // An Allow meant for the old prompt must not land on the new one.
    assert_eq!(a.decide(old, true), Outcome::Stale);
    assert!(!a.is_granted(PHONE, Ability::Input));
    assert_eq!(a.prompt().map(|p| p.id()), Some(current));
}

#[test]
fn an_asker_that_leaves_frees_the_prompt() {
    let f = fixture();
    let mut a = abilities(&f);
    let id = a
        .request(LAPTOP, "Laptop", Ability::Input, Scope::Session)
        .unwrap()
        .id();
    assert!(!a.withdraw(PHONE), "only the asker's own prompt is removed");
    assert!(a.withdraw(LAPTOP));
    assert!(a.prompt().is_none());
    assert_eq!(a.decide(id, true), Outcome::Stale);
    assert!(!a.is_granted(LAPTOP, Ability::Input));
    // Ending the session of the asker also removes its prompt.
    a.request(PHONE, "Phone", Ability::Input, Scope::Session)
        .unwrap();
    a.end_session(PHONE);
    assert!(a.prompt().is_none());
}

#[test]
fn always_is_refused_for_input_and_remote_view() {
    let f = fixture();
    f.paired.remember(LAPTOP, "secret").unwrap();
    let mut a = abilities(&f);
    for ability in [Ability::Input, Ability::RemoteView] {
        assert_eq!(
            a.request(LAPTOP, "Laptop", ability, Scope::Always),
            Err(RequestError::AlwaysNotOffered(ability))
        );
        assert!(a.prompt().is_none(), "a refused request shows nothing");
    }
}

#[test]
fn always_is_offered_only_for_link_and_files() {
    let allowed: Vec<Ability> = Ability::ALL
        .into_iter()
        .filter(|a| a.allows_always())
        .collect();
    assert_eq!(allowed, vec![Ability::Files, Ability::Link]);
}

#[test]
fn always_needs_a_remembered_device_and_survives_the_session() {
    let f = fixture();
    let mut a = abilities(&f);
    assert_eq!(
        a.request(LAPTOP, "Laptop", Ability::Link, Scope::Always),
        Err(RequestError::NotRemembered)
    );

    f.paired.remember(LAPTOP, "secret").unwrap();
    let Outcome::Granted(g) = allow(&mut a, LAPTOP, Ability::Link, Scope::Always) else {
        panic!("not granted");
    };
    assert_eq!(g.scope, Scope::Always);
    a.end_session(LAPTOP);
    assert!(a.is_granted(LAPTOP, Ability::Link));

    // Stop still revokes an "always" grant.
    assert!(a.stop(LAPTOP, Ability::Link));
    assert!(!a.is_granted(LAPTOP, Ability::Link));

    // Forgetting the device removes every grant it had.
    allow(&mut a, LAPTOP, Ability::Files, Scope::Always);
    a.forget_device(LAPTOP);
    assert_eq!(a.grants().count(), 0);
}

#[test]
fn always_falls_back_to_session_if_the_device_is_forgotten_mid_prompt() {
    let f = fixture();
    f.paired.remember(LAPTOP, "secret").unwrap();
    let mut a = abilities(&f);
    let id = a
        .request(LAPTOP, "Laptop", Ability::Files, Scope::Always)
        .unwrap()
        .id();
    f.paired.forget(LAPTOP).unwrap();
    let Outcome::Granted(g) = a.decide(id, true) else {
        panic!("not granted");
    };
    assert_eq!(g.scope, Scope::Session, "never more than was shown");
}

#[test]
fn a_name_the_receiver_would_refuse_gets_no_prompt() {
    let f = fixture();
    let mut a = abilities(&f);
    for bad in ["", "   ", "Evil\u{202E}pot", "line\nbreak", &"n".repeat(65)] {
        assert!(
            matches!(
                a.request(LAPTOP, bad, Ability::Cast, Scope::Session),
                Err(RequestError::Invalid(_))
            ),
            "{bad:?} must be refused"
        );
    }
    assert!(matches!(
        a.request("", "Laptop", Ability::Cast, Scope::Session),
        Err(RequestError::Invalid(_))
    ));
    assert!(a.prompt().is_none());
}

#[test]
fn asking_again_for_a_granted_ability_shows_no_prompt() {
    let f = fixture();
    let mut a = abilities(&f);
    allow(&mut a, LAPTOP, Ability::Notices, Scope::Session);
    assert_eq!(
        a.request(LAPTOP, "Laptop", Ability::Notices, Scope::Session),
        Err(RequestError::AlreadyGranted)
    );
}

#[test]
fn wire_names_are_stable() {
    let names: Vec<String> = Ability::ALL
        .iter()
        .map(|a| serde_json::to_string(a).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "\"cast\"",
            "\"audio\"",
            "\"second_screen\"",
            "\"input\"",
            "\"clipboard\"",
            "\"files\"",
            "\"link\"",
            "\"notices\"",
            "\"camera\"",
            "\"remote_view\"",
        ]
    );
    for a in Ability::ALL {
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Ability>(&json).unwrap(), a);
    }
    assert!(serde_json::from_str::<Ability>("\"keyboard\"").is_err());
    assert_eq!(serde_json::to_string(&Scope::Always).unwrap(), "\"always\"");
}

#[test]
fn payloads_never_show_in_debug_output() {
    let key = InputEvent::Key {
        code: 30,
        pressed: true,
    };
    assert_eq!(format!("{key:?}"), "Key { .. }");
    let notice = Notice {
        title: "Bank".into(),
        body: "Your code is 123456".into(),
    };
    assert!(!format!("{notice:?}").contains("123456"));
}

#[tokio::test]
async fn a_link_grant_alone_opens_nothing_and_openers_refuse_non_http() {
    let f = fixture();
    let mut a = abilities(&f);
    let opener = FakeUrlOpener::default();
    let mut prompt = LinkPrompt::new();
    let link = "https://example.org/page";

    // No grant: no prompt.
    assert_eq!(
        prompt.offer(&a, LAPTOP, "Laptop", link),
        Err(OfferError::NotGranted)
    );

    // A grant lets the device ask. It opens nothing: the person's answer does.
    allow(&mut a, LAPTOP, Ability::Link, Scope::Session);
    let offer = prompt.offer(&a, LAPTOP, "Laptop", link).unwrap();
    assert!(opener.opened().is_empty());
    assert_eq!(
        prompt.decide(&a, &opener, offer.id, true).await,
        LinkOutcome::Opened
    );
    assert_eq!(opener.opened(), vec![Url::parse(link).unwrap()]);

    for refused in ["file:///etc/passwd", "javascript:alert(1)", "ssh://host"] {
        let url = Url::parse(refused).unwrap();
        assert!(matches!(
            opener.open_url(&url).await,
            Err(ServiceError::NotAllowed(_))
        ));
    }
    assert_eq!(opener.opened().len(), 1);
}

#[tokio::test]
async fn the_fakes_record_what_they_were_asked() {
    let clipboard = FakeClipboard::default();
    assert_eq!(clipboard.read_text().await, Ok(None));
    clipboard.write_text("copied").await.unwrap();
    assert_eq!(clipboard.read_text().await, Ok(Some("copied".into())));

    let notifier = FakeNotifier::default();
    let notice = Notice {
        title: "t".into(),
        body: "b".into(),
    };
    notifier.notify(&notice).await.unwrap();
    assert!(notifier.shown() == vec![notice]);

    let click = InputEvent::Button {
        code: 272,
        pressed: true,
    };
    let injector = FakeInputInjector::default();
    injector.inject(click).await.unwrap();
    assert!(injector.injected() == vec![click]);

    let mut capture = FakeInputCapture::new([click]);
    assert!(capture.next_event().await.unwrap() == Some(click));
    assert!(capture.next_event().await.unwrap().is_none());

    let mut displays = FakeVirtualDisplay::default();
    let id = displays.create(1920, 1080).await.unwrap();
    assert_eq!(displays.displays(), &[(id, 1920, 1080)]);
    assert!(displays.create(0, 1080).await.is_err());
    displays.remove(id).await.unwrap();
    assert!(displays.displays().is_empty());
    assert!(displays.remove(id).await.is_err());
}
