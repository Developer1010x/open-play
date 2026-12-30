//! Pick Up: link validation and the one-at-a-time link prompt, in process.

use openplay_abilities::platform::fake::FakeUrlOpener;
use openplay_abilities::platform::{ServiceError, UrlOpener};
use openplay_abilities::{
    validate_link, Ability, LinkAnswer, LinkArrival, LinkError, LinkOutcome, LinkPipe, LinkPrompt,
    LinkSendError, OfferError, Scope, MAX_BAD_LINKS_IN_A_ROW, MAX_LIMITED_LINKS_IN_A_ROW,
    MAX_LINK_BYTES, MAX_LINK_CHARS,
};
use url::Url;

mod common;
use common::{Rig, LAPTOP, PHONE};

const GOOD: &str = "https://example.org/";

/// LAPTOP holds a `Link` grant of the given scope.
fn fixture(scope: Scope) -> Rig {
    let mut rig = Rig::new();
    if scope == Scope::Always {
        rig.remember(LAPTOP);
    }
    rig.allow(LAPTOP, Ability::Link, scope);
    rig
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
        format!("{:?}", LinkArrival::Prompt(o.clone())),
        format!("{:?}", LinkAnswer::Open(link.clone())),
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

/// A host no name server could answer for is only there to fill the screen.
#[test]
fn a_host_longer_than_a_domain_name_can_be_is_refused() {
    let longest = format!("{}org", "a.".repeat(125));
    let over = format!("{longest}o");
    assert_eq!((longest.len(), over.len()), (253, 254));
    for ok in [
        format!("https://{longest}/"),
        format!("https://{longest}.:8080/"),
    ] {
        assert!(validate_link(&ok).is_ok(), "{ok}");
    }
    for bad in [
        format!("https://{over}/"),
        format!("https://{}org/", "a.".repeat(950)),
    ] {
        assert_eq!(validate_link(&bad).unwrap_err(), LinkError::TooLong);
    }
}

/// Other ways to write an address of this computer or its network.
#[test]
fn the_prompt_warns_for_mapped_shared_and_one_word_addresses_too() {
    let f = fixture(Scope::Session);
    let warned = |raw: &str| {
        let mut p = LinkPrompt::new();
        let offer = p.offer(&f.abilities, LAPTOP, "Laptop", raw).unwrap();
        offer.local_network_warning
    };
    for local in [
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:192.168.0.1]/",
        "http://100.64.0.1/",
        "http://100.127.255.255/",
        "http://[::ffff:100.64.0.1]/",
        "http://router/",
        "http://router./",
    ] {
        assert!(warned(local), "{local}");
    }
    for public in [
        "http://[::ffff:8.8.8.8]/",
        "http://100.63.255.255/",
        "http://100.128.0.1/",
        "https://example.org./",
    ] {
        assert!(!warned(public), "{public}");
    }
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

// The `link` data channel: one message is one link.

#[test]
fn a_link_is_one_message_of_its_own_text() {
    let mut f = fixture(Scope::Session);
    let link = validate_link("https://EXAMPLE.org/a?b=c").unwrap();
    let mut here = LinkPipe::new();
    let message = here
        .send(&f.abilities, LAPTOP, &link, f.clock.now())
        .unwrap();
    assert_eq!(message, b"https://example.org/a?b=c");

    let mut there = LinkPipe::new();
    let mut p = LinkPrompt::new();
    let arrival = there.on_message(
        &mut p,
        &f.abilities,
        LAPTOP,
        "Laptop",
        &message,
        f.clock.now(),
    );
    let LinkArrival::Prompt(offer) = arrival else {
        panic!("{arrival:?}");
    };
    assert_eq!(offer.host, "example.org");
    assert_eq!(offer.url, "https://example.org/a?b=c");

    // A second one while the first waits is dropped, and the first stays.
    assert_eq!(
        there.on_message(
            &mut p,
            &f.abilities,
            LAPTOP,
            "Laptop",
            b"https://two.example/",
            f.clock.now(),
        ),
        LinkArrival::Busy
    );
    let LinkAnswer::Open(opened) = p.answer(&f.abilities, offer.id, true) else {
        panic!("not opened");
    };
    assert_eq!(opened, link);
    assert_eq!(p.answer(&f.abilities, offer.id, true), LinkAnswer::Stale);

    // Without the grant nothing leaves, and what arrives is dropped.
    f.abilities.stop(LAPTOP, Ability::Link);
    let now = f.clock.advance(60_000);
    assert_eq!(
        here.send(&f.abilities, LAPTOP, &link, now),
        Err(LinkSendError::NotGranted)
    );
    assert_eq!(
        there.on_message(&mut p, &f.abilities, LAPTOP, "Laptop", &message, now),
        LinkArrival::Dropped
    );
    assert!(!p.is_pending());
}

#[test]
fn hostile_messages_get_no_prompt_and_a_run_of_them_closes_the_channel() {
    let mut f = fixture(Scope::Session);
    let too_long = format!("{GOOD}{}", "a".repeat(MAX_LINK_CHARS));
    let far_too_long = vec![b'a'; MAX_LINK_BYTES + 1];
    let hostile: [&[u8]; 13] = [
        b"javascript:alert(1)",
        b"file:///etc/passwd",
        b"data:text/html,<script>alert(1)</script>",
        b"https://good.com@evil.com/",
        "https://example.org/\u{202E}gpj.exe".as_bytes(),
        "https://example.org/\u{200B}".as_bytes(),
        b"https://example.org/a b",
        b"https://example.org/\nhttps://two.example/",
        b" https://example.org/",
        too_long.as_bytes(),
        &far_too_long,
        &[0xff, 0xfe, 0x00],
        b"",
    ];
    for message in hostile {
        let mut pipe = LinkPipe::new();
        let mut p = LinkPrompt::new();
        let arrival = pipe.on_message(
            &mut p,
            &f.abilities,
            LAPTOP,
            "Laptop",
            message,
            f.clock.now(),
        );
        assert!(matches!(arrival, LinkArrival::Refused(_)), "{arrival:?}");
        assert!(!p.is_pending());
    }

    let mut pipe = LinkPipe::new();
    let mut p = LinkPrompt::new();
    for n in 1..=MAX_BAD_LINKS_IN_A_ROW {
        let now = f.clock.advance(60_000);
        let arrival = pipe.on_message(&mut p, &f.abilities, LAPTOP, "Laptop", b"file:///x", now);
        assert_eq!(
            arrival == LinkArrival::CloseChannel { ask_again: false },
            n == MAX_BAD_LINKS_IN_A_ROW,
            "{n}"
        );
    }
}

#[test]
fn a_flood_of_links_is_dropped_and_then_the_channel_closes() {
    let f = fixture(Scope::Session);
    let mut pipe = LinkPipe::new();
    let mut p = LinkPrompt::new();
    let link = validate_link(GOOD).unwrap();
    let now = f.clock.now();
    let mut results = Vec::new();
    for _ in 0..(5 + MAX_LIMITED_LINKS_IN_A_ROW) {
        let arrival = pipe.on_message(&mut p, &f.abilities, LAPTOP, "Laptop", GOOD.as_bytes(), now);
        // Answered at once, so that it is the limit and not the open prompt
        // that stops the next one.
        if let LinkArrival::Prompt(offer) = &arrival {
            p.answer(&f.abilities, offer.id, false);
        }
        results.push(arrival);
    }
    let prompts = |r: &[LinkArrival]| {
        r.iter()
            .filter(|a| matches!(a, LinkArrival::Prompt(_)))
            .count()
    };
    assert_eq!((prompts(&results[..5]), prompts(&results[5..])), (5, 0));
    assert_eq!(
        results.last(),
        Some(&LinkArrival::CloseChannel { ask_again: true })
    );

    // The sending end keeps to the same limit.
    let mut out = LinkPipe::new();
    for n in 0..6 {
        let sent = out.send(&f.abilities, LAPTOP, &link, now);
        assert_eq!(sent == Err(LinkSendError::RateLimited), n == 5, "{n}");
    }
}
