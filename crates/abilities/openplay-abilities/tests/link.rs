//! Pick Up: link validation and the one-at-a-time link prompt, in process.

use openplay_abilities::platform::fake::FakeUrlOpener;
use openplay_abilities::platform::{ServiceError, UrlOpener};
use openplay_abilities::{
    validate_link, Abilities, Ability, LinkError, LinkOutcome, LinkPrompt, OfferError, Scope,
    MAX_LINK_CHARS,
};
use openplay_crypto::pairing::PairedStore;
use url::Url;

const LAPTOP: &str = "openplay-0123456789abcdef0123456789abcdef";
const PHONE: &str = "openplay-fedcba9876543210fedcba9876543210";
const GOOD: &str = "https://example.org/";

struct Fixture {
    _dir: tempfile::TempDir,
    abilities: Abilities,
}

/// LAPTOP holds a `Link` grant of the given scope.
fn fixture(scope: Scope) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paired = PairedStore::new(dir.path().join("paired.json"));
    let mut abilities = Abilities::new(paired.clone());
    if scope == Scope::Always {
        paired.remember(LAPTOP, "secret").unwrap();
    }
    let id = abilities
        .request(LAPTOP, "Laptop", Ability::Link, scope)
        .unwrap()
        .id();
    abilities.decide(id, true);
    Fixture {
        _dir: dir,
        abilities,
    }
}

#[test]
fn accepts_http_and_https() {
    let l = validate_link("https://example.org/a?b=c#d").unwrap();
    assert_eq!(l.url().as_str(), "https://example.org/a?b=c#d");
    assert_eq!(l.display_host(), "example.org");
    assert!(!l.is_idn());
    let l = validate_link("http://127.0.0.1:8080/").unwrap();
    // The port is part of what the person approves, so it is shown.
    assert_eq!(l.display_host(), "127.0.0.1:8080");
}

#[test]
fn refuses_other_schemes() {
    for raw in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hi",
        "ssh://host",
        "intent://x#Intent;end",
    ] {
        assert_eq!(validate_link(raw).unwrap_err(), LinkError::Scheme, "{raw}");
    }
}

#[test]
fn refuses_no_host_and_userinfo() {
    for raw in ["https://", "https://:80/", ""] {
        assert!(validate_link(raw).is_err(), "{raw}");
    }
    // The url crate reads extra slashes after a web scheme as part of the
    // authority, so this has the host "path". It is shown and opened as that.
    let l = validate_link("https:///path").unwrap();
    assert_eq!(l.display_host(), "path");
    for raw in [
        "https://good.com@evil.com",
        "https://a:b@host",
        "https://user@host/",
        "https://:pw@host/",
    ] {
        assert_eq!(
            validate_link(raw).unwrap_err(),
            LinkError::Userinfo,
            "{raw}"
        );
    }
}

#[test]
fn refuses_long_and_hidden_text() {
    let long = format!("{GOOD}{}", "a".repeat(MAX_LINK_CHARS));
    assert_eq!(validate_link(&long).unwrap_err(), LinkError::TooLong);
    let exact = format!("{GOOD}{}", "a".repeat(MAX_LINK_CHARS - GOOD.len()));
    assert!(validate_link(&exact).is_ok());
    for raw in [
        "https://example.org/\n",
        "https://example.org/\u{202E}",
        "https://example.org/\u{200B}",
        "https://example.org/\0",
        "https://example.org/\u{85}",
        "https://example.org/\u{7f}",
        "https://example.org/\u{FEFF}",
        "https://example.org/a b",
        " https://example.org/",
        "https://example.org/\u{2066}",
        "https://example.org/\u{200E}",
    ] {
        assert_eq!(
            validate_link(raw).unwrap_err(),
            LinkError::HiddenCharacter,
            "{raw:?}"
        );
    }
}

#[test]
fn the_host_is_shown_in_full_and_idn_shows_its_xn_form() {
    let l = validate_link("https://login.accounts.example.org:8443/x").unwrap();
    assert_eq!(l.display_host(), "login.accounts.example.org:8443");
    // Cyrillic small a (U+0430), not Latin.
    let l = validate_link("https://\u{0430}pple.com").unwrap();
    assert!(l.display_host().starts_with("xn--"), "{}", l.display_host());
    assert!(l.is_idn());
    assert!(l.url().as_str().starts_with("https://xn--"));
}

/// Pins how the `url` crate normalises odd hosts. The normalised form is what
/// is shown and what is opened, so the person reads what the browser gets.
#[test]
fn odd_hosts_are_shown_and_opened_as_normalised() {
    for (raw, host) in [
        ("http://2130706433/", "127.0.0.1"),
        ("http://0x7f.1/", "127.0.0.1"),
        ("http://0177.0.0.1/", "127.0.0.1"),
        ("http://[::1]/", "[::1]"),
        ("HTTP://ExAmPlE.ORG/", "example.org"),
    ] {
        let l = validate_link(raw).unwrap();
        assert_eq!(l.display_host(), host, "{raw}");
        assert_eq!(l.url().host_str(), Some(host), "{raw}");
    }
    let l = validate_link("HTTP://ExAmPlE.ORG:80/a").unwrap();
    assert_eq!(l.url().as_str(), "http://example.org/a");
}

#[tokio::test]
async fn a_prompt_never_opens_before_decide_true() {
    let f = fixture(Scope::Session);
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();
    let offer = p
        .offer(&f.abilities, LAPTOP, "Laptop", "https://example.org/a?b=c")
        .unwrap();
    assert!(opener.opened().is_empty());
    assert!(offer.text.starts_with("Laptop"));
    assert!(offer.text.contains("wants to open example.org"));
    assert!(offer.text.contains("chosen by the sender"));
    assert_eq!(offer.url, "https://example.org/a?b=c");
    assert!(!offer.look_alike_warning);
    assert!(p.is_pending());
    assert_eq!(
        p.decide(&f.abilities, &opener, offer.id, true).await,
        LinkOutcome::Opened
    );
    assert_eq!(
        opener.opened(),
        vec![Url::parse("https://example.org/a?b=c").unwrap()]
    );
    assert!(!p.is_pending());
    // Forgotten: the same id opens nothing a second time.
    assert_eq!(
        p.decide(&f.abilities, &opener, offer.id, true).await,
        LinkOutcome::Stale
    );
    assert_eq!(opener.opened().len(), 1);
}

#[tokio::test]
async fn a_second_offer_gets_busy_and_the_first_stays() {
    let f = fixture(Scope::Session);
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();
    let first = p
        .offer(&f.abilities, LAPTOP, "Laptop", "https://one.example/")
        .unwrap();
    assert_eq!(
        p.offer(&f.abilities, LAPTOP, "Laptop", "https://two.example/"),
        Err(OfferError::Busy)
    );
    p.decide(&f.abilities, &opener, first.id, true).await;
    assert_eq!(opener.opened()[0].host_str(), Some("one.example"));
}

#[tokio::test]
async fn deny_and_a_stale_id_open_nothing() {
    let f = fixture(Scope::Session);
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();

    let denied = p.offer(&f.abilities, LAPTOP, "Laptop", GOOD).unwrap();
    assert_eq!(
        p.decide(&f.abilities, &opener, denied.id, false).await,
        LinkOutcome::Dismissed
    );

    // The id of the answered prompt is stale for the next pending link.
    let next = p.offer(&f.abilities, LAPTOP, "Laptop", GOOD).unwrap();
    assert_eq!(
        p.decide(&f.abilities, &opener, denied.id, true).await,
        LinkOutcome::Stale
    );
    assert!(!p.cancel(denied.id));
    assert!(p.is_pending(), "a stale id must not clear the pending link");

    // Cancelled by the sender: its id is stale too.
    assert!(p.cancel(next.id));
    assert_eq!(
        p.decide(&f.abilities, &opener, next.id, true).await,
        LinkOutcome::Stale
    );
    assert!(opener.opened().is_empty());
}

#[tokio::test]
async fn end_session_drops_only_that_devices_link() {
    let f = fixture(Scope::Session);
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();
    let o = p.offer(&f.abilities, LAPTOP, "Laptop", GOOD).unwrap();
    p.end_session(PHONE);
    assert!(p.is_pending());
    p.end_session(LAPTOP);
    assert!(!p.is_pending());
    assert_eq!(
        p.decide(&f.abilities, &opener, o.id, true).await,
        LinkOutcome::Stale
    );
    assert!(opener.opened().is_empty());
}

#[tokio::test]
async fn no_grant_no_prompt_and_stop_wins_over_allow() {
    let mut f = fixture(Scope::Session);
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();
    assert_eq!(
        p.offer(&f.abilities, PHONE, "Phone", GOOD),
        Err(OfferError::NotGranted)
    );
    let o = p.offer(&f.abilities, LAPTOP, "Laptop", GOOD).unwrap();
    f.abilities.stop(LAPTOP, Ability::Link);
    assert_eq!(
        p.decide(&f.abilities, &opener, o.id, true).await,
        LinkOutcome::Dismissed
    );
    assert!(opener.opened().is_empty());
}

#[tokio::test]
async fn an_always_grant_still_prompts_every_link() {
    let f = fixture(Scope::Always);
    assert!(f.abilities.is_granted(LAPTOP, Ability::Link));
    let opener = FakeUrlOpener::default();
    let mut p = LinkPrompt::new();
    for _ in 0..2 {
        let o = p.offer(&f.abilities, LAPTOP, "Laptop", GOOD).unwrap();
        assert!(p.is_pending());
        assert!(opener.opened().is_empty());
        assert_eq!(
            p.decide(&f.abilities, &opener, o.id, false).await,
            LinkOutcome::Dismissed
        );
    }
    assert!(opener.opened().is_empty());
}

#[test]
fn bad_names_and_links_get_no_prompt() {
    let f = fixture(Scope::Session);
    let mut p = LinkPrompt::new();
    assert_eq!(
        p.offer(&f.abilities, LAPTOP, "Lap\u{202E}top", GOOD),
        Err(OfferError::InvalidName)
    );
    assert_eq!(
        p.offer(&f.abilities, LAPTOP, "Laptop", "file:///etc/passwd"),
        Err(OfferError::InvalidLink(LinkError::Scheme))
    );
    assert!(!p.is_pending());
}

#[test]
fn an_idn_link_carries_a_warning() {
    let f = fixture(Scope::Session);
    let mut p = LinkPrompt::new();
    let o = p
        .offer(&f.abilities, LAPTOP, "Laptop", "https://\u{0430}pple.com/")
        .unwrap();
    assert!(o.look_alike_warning);
    assert!(o.text.contains("xn--"));
}

#[test]
fn debug_and_errors_show_no_url() {
    let f = fixture(Scope::Session);
    let mut p = LinkPrompt::new();
    let secret = "https://example.org/secret-path?token=abc123";
    let o = p.offer(&f.abilities, LAPTOP, "Laptop", secret).unwrap();
    let link = validate_link(secret).unwrap();
    let err = validate_link("ssh://secret-host/x").unwrap_err();
    for text in [
        format!("{o:?}"),
        format!("{p:?}"),
        format!("{link:?}"),
        format!("{err:?}"),
        format!("{err}"),
        format!("{:?}", OfferError::InvalidLink(err)),
    ] {
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("abc123"), "{text}");
    }
}

#[tokio::test]
async fn the_opener_enforces_the_same_rules() {
    let opener = FakeUrlOpener::default();
    for raw in ["https://good.com@evil.com/", "file:///etc/passwd"] {
        let url = Url::parse(raw).unwrap();
        assert!(matches!(
            opener.open_url(&url).await,
            Err(ServiceError::NotAllowed(_))
        ));
    }
    assert!(opener.opened().is_empty());
}

#[test]
fn a_link_that_grows_when_normalised_is_refused_before_the_prompt() {
    // 1500 Cyrillic letters are 1500 characters as typed and 9000 once each
    // becomes %XX%XX. The opener checks the longer form, so the offer must too.
    let raw = format!("{GOOD}{}", "\u{0430}".repeat(1500));
    assert!(raw.chars().count() <= MAX_LINK_CHARS);
    assert_eq!(validate_link(&raw).unwrap_err(), LinkError::TooLong);
}

#[test]
fn the_shown_host_has_the_port_and_local_addresses_are_flagged() {
    let with_port = validate_link("http://example.org:8080/x").unwrap();
    assert_eq!(with_port.display_host(), "example.org:8080");
    assert!(!with_port.is_local_address());
    let default_port = validate_link("https://example.org:443/x").unwrap();
    assert_eq!(default_port.display_host(), "example.org");
    for local in [
        "http://127.0.0.1:8080/",
        "http://192.168.0.1/admin",
        "http://10.0.0.5/",
        "http://169.254.1.1/",
        "http://localhost:3000/",
        "http://printer.local/",
        "http://[::1]/",
        "http://[fd00::1]/",
        "http://[fe80::1]/",
        "http://2130706433/",
    ] {
        assert!(validate_link(local).unwrap().is_local_address(), "{local}");
    }
    for public in [
        "https://example.org/",
        "http://8.8.8.8/",
        "http://[2001:db8::1]/",
    ] {
        assert!(
            !validate_link(public).unwrap().is_local_address(),
            "{public}"
        );
    }
    assert_eq!(
        validate_link("http://[::1]:99/").unwrap().display_host(),
        "[::1]:99"
    );
}
