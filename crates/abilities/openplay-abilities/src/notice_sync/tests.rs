//! Unit tests of Notice Sync: cleaning a notice, the per-app allow list, the
//! grant check, the rate limits, the bounded queue, replace, withdraw and close.
use openplay_crypto::pairing::PairedStore;

use super::*;
use crate::input::Millis;
use crate::{Abilities, Ability, Scope};

const DEV: &str = "phone-1";

fn abilities(grant: bool) -> Abilities {
    let mut ab = Abilities::new(PairedStore::new(std::path::PathBuf::from(
        "/nonexistent/openplay-notice-test.json",
    )));
    if grant {
        let id = ab
            .request(DEV, "Phone", Ability::Notices, Scope::Session)
            .unwrap()
            .id();
        ab.decide(id, true);
    }
    ab
}

fn raw(id: &str, app: &str) -> RawNotice {
    RawNotice {
        id: id.to_string(),
        app_id: app.to_string(),
        app_label: "Chat".to_string(),
        title: "Alice".to_string(),
        body: "hello".to_string(),
        posted_at_ms: 1,
    }
}

fn post(id: &str, app: &str) -> NoticeMessage {
    NoticeMessage::Post(raw(id, app))
}

fn sync_with(apps: &[&str]) -> NoticeSync {
    let mut s = NoticeSync::new(DEV);
    for a in apps {
        s.allow_app(a).unwrap();
    }
    s
}

const T0: Millis = Millis(0);

// ---- sanitize ----

#[test]
fn hidden_and_bidi_characters_are_stripped() {
    let mut r = raw("1", "a.b");
    r.title = "Bank\u{202E}gnihtemos\u{200B}\u{0007}\u{0000}!".to_string();
    r.body = "pay\u{2066}now\u{E000}".to_string();
    r.app_label = "Pa\u{202E}y".to_string();
    let n = sanitize(&r).unwrap();
    assert_eq!(n.title(), "Bankgnihtemos!");
    assert_eq!(n.body(), "paynow");
    assert_eq!(n.app_label(), "Pay");
}

#[test]
fn title_cannot_fake_lines_but_body_keeps_them() {
    let mut r = raw("1", "a.b");
    r.title = "one\ntwo\r\nthree\tfour".to_string();
    r.body = "a\n\n\nb\r\nc".to_string();
    let n = sanitize(&r).unwrap();
    assert_eq!(n.title(), "one two three four");
    assert_eq!(n.body(), "a\nb\nc");
}

#[test]
fn long_text_is_cut_at_the_limit() {
    let mut r = raw("1", "a.b");
    r.title = "t".repeat(MAX_TITLE_CHARS + 50);
    r.body = "é".repeat(MAX_BODY_CHARS + 1);
    let n = sanitize(&r).unwrap();
    assert_eq!(n.title().chars().count(), MAX_TITLE_CHARS);
    assert!(n.title().ends_with('…'));
    assert_eq!(n.body().chars().count(), MAX_BODY_CHARS);
    r.title = "t".repeat(MAX_TITLE_CHARS);
    assert_eq!(
        sanitize(&r).unwrap().title().chars().count(),
        MAX_TITLE_CHARS
    );
    assert!(!sanitize(&r).unwrap().title().contains('…'));
}

#[test]
fn absurd_input_is_refused_before_it_is_scanned() {
    let mut r = raw("1", "a.b");
    r.body = "x".repeat(MAX_RAW_FIELD_BYTES + 1);
    assert_eq!(sanitize(&r), Err(NoticeError::TooLong("body")));
}

#[test]
fn bad_ids_are_refused_not_repaired() {
    assert!(matches!(
        sanitize(&raw("", "a.b")),
        Err(NoticeError::Empty(_))
    ));
    assert!(matches!(
        sanitize(&raw("a b", "a.b")),
        Err(NoticeError::BadChar(_))
    ));
    assert!(matches!(
        sanitize(&raw("a\u{202E}b", "a.b")),
        Err(NoticeError::BadChar(_))
    ));
    assert!(matches!(
        sanitize(&raw(&"i".repeat(MAX_ID_CHARS + 1), "a.b")),
        Err(NoticeError::TooLong(_))
    ));
    assert!(matches!(
        sanitize(&raw("1", &"a".repeat(MAX_APP_ID_CHARS + 1))),
        Err(NoticeError::TooLong(_))
    ));
}

#[test]
fn a_notice_with_no_visible_text_is_refused() {
    let mut r = raw("1", "a.b");
    r.title = "\u{200B} ".to_string();
    r.body = "\u{202E}".to_string();
    assert_eq!(sanitize(&r), Err(NoticeError::NoText));
    r.body = "x".to_string();
    assert!(sanitize(&r).is_ok());
}

// ---- allow list ----

#[test]
fn nothing_is_allowed_by_default() {
    let ab = abilities(true);
    let mut s = NoticeSync::new(DEV);
    assert!(s.apps().is_empty());
    assert_eq!(
        s.handle(&ab, post("1", "a.b"), T0),
        Err(Dropped::UnknownApp)
    );
    assert_eq!(s.stats().unknown_app, 1);
    assert_eq!(s.queued(), 0);
}

#[test]
fn only_the_allowed_app_gets_through() {
    let ab = abilities(true);
    let mut s = sync_with(&["good.app"]);
    assert!(s.handle(&ab, post("1", "good.app"), T0).is_ok());
    assert_eq!(
        s.handle(&ab, post("2", "evil.app"), T0),
        Err(Dropped::UnknownApp)
    );
    assert_eq!(s.queued(), 1);
}

#[test]
fn allow_list_is_bounded_and_checks_ids() {
    let mut list = AppAllowList::new();
    for i in 0..MAX_ALLOWED_APPS {
        list.allow(&format!("app.n{i}")).unwrap();
    }
    assert_eq!(list.allow("one.more"), Err(AllowError::Full));
    // An app already on the list is not "one more".
    assert_eq!(list.allow("app.n0"), Ok(()));
    assert_eq!(list.len(), MAX_ALLOWED_APPS);
    assert!(list.disallow("app.n0"));
    assert_eq!(list.allow("one.more"), Ok(()));
    assert!(matches!(list.allow("bad id"), Err(AllowError::Invalid(_))));
    assert!(matches!(list.allow(""), Err(AllowError::Invalid(_))));
}

#[test]
fn disallowing_an_app_drops_its_queue_and_takes_down_its_notices() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.one", "b.two"]);
    s.handle(&ab, post("1", "a.one"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    s.handle(&ab, post("2", "a.one"), T0).unwrap();
    s.handle(&ab, post("3", "b.two"), T0).unwrap();
    assert!(s.disallow_app("a.one"));
    assert_eq!(s.queued(), 1);
    s.flush(&ab, &sink, T0);
    assert_eq!(sink.withdrawn(), vec!["1".to_string()]);
    let shown: Vec<_> = sink.shown().iter().map(|n| n.id().to_string()).collect();
    assert_eq!(shown, vec!["1", "3"]);
}

// ---- consent ----

#[test]
fn nothing_is_queued_or_shown_without_the_grant() {
    let ab = abilities(false);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    assert_eq!(
        s.handle(&ab, post("1", "a.b"), T0),
        Err(Dropped::NotGranted)
    );
    assert_eq!(
        s.handle(&ab, NoticeMessage::Withdraw { id: "1".into() }, T0),
        Err(Dropped::NotGranted)
    );
    assert_eq!(s.queued(), 0);
    assert_eq!(s.flush(&ab, &sink, T0), FlushReport::default());
    assert!(sink.shown().is_empty());
    assert_eq!(s.stats().not_granted, 2);
}

#[test]
fn a_grant_for_another_ability_or_device_is_not_enough() {
    let mut ab = Abilities::new(PairedStore::new(std::path::PathBuf::from(
        "/nonexistent/openplay-notice-test.json",
    )));
    let id = ab
        .request(DEV, "Phone", Ability::Clipboard, Scope::Session)
        .unwrap()
        .id();
    ab.decide(id, true);
    let id = ab
        .request("other", "Other", Ability::Notices, Scope::Session)
        .unwrap()
        .id();
    ab.decide(id, true);
    let mut s = sync_with(&["a.b"]);
    assert_eq!(
        s.handle(&ab, post("1", "a.b"), T0),
        Err(Dropped::NotGranted)
    );
}

#[test]
fn revoking_the_grant_stops_the_flush_and_clears_the_screen() {
    let mut ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    s.handle(&ab, post("2", "a.b"), T0).unwrap();
    assert!(ab.stop(DEV, Ability::Notices));
    let report = s.flush(&ab, &sink, T0);
    assert_eq!(report.shown, 0);
    assert_eq!(sink.shown().len(), 1);
    assert_eq!(sink.withdrawn(), vec!["1".to_string()]);
    assert_eq!(s.queued(), 0);
}

// ---- rate limits and queue ----

#[test]
fn per_app_rate_limit_applies_and_recovers() {
    let ab = abilities(true);
    let mut s = sync_with(&["a.b", "c.d"]);
    for i in 0..PER_APP_RATE_MAX {
        s.handle(&ab, post(&format!("n{i}"), "a.b"), Millis(i as u64))
            .unwrap();
    }
    assert_eq!(
        s.handle(&ab, post("late", "a.b"), Millis(100)),
        Err(Dropped::RateLimited)
    );
    // Another app is not held back by it.
    assert!(s.handle(&ab, post("other", "c.d"), Millis(100)).is_ok());
    assert_eq!(s.stats().rate_limited, 1);
    // After the window the app may post again.
    assert!(s
        .handle(&ab, post("again", "a.b"), Millis(RATE_WINDOW_MS + 10))
        .is_ok());
}

#[test]
fn global_rate_limit_applies_across_apps() {
    let ab = abilities(true);
    let names: Vec<String> = (0..GLOBAL_RATE_MAX + 1)
        .map(|i| format!("app.n{i}"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut s = sync_with(&refs);
    for (i, app) in names.iter().take(GLOBAL_RATE_MAX).enumerate() {
        s.handle(&ab, post(&format!("n{i}"), app), T0).unwrap();
    }
    assert_eq!(
        s.handle(&ab, post("x", &names[GLOBAL_RATE_MAX]), T0),
        Err(Dropped::RateLimited)
    );
}

#[test]
fn a_rate_limited_notice_does_not_use_up_the_budget() {
    let ab = abilities(true);
    let mut s = sync_with(&["a.b"]);
    for i in 0..PER_APP_RATE_MAX {
        s.handle(&ab, post(&format!("n{i}"), "a.b"), T0).unwrap();
    }
    for _ in 0..50 {
        let _ = s.handle(&ab, post("spam", "a.b"), Millis(5_000));
    }
    // 10 s after the first burst the window is empty, whatever was refused.
    assert!(s
        .handle(&ab, post("ok", "a.b"), Millis(RATE_WINDOW_MS))
        .is_ok());
}

#[test]
fn full_queue_drops_the_oldest_and_counts_it() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    // Spread over time so the rate limit is not what is being tested.
    let mut now = 0;
    let mut last = Accepted::Replaced;
    for i in 0..MAX_QUEUE + 3 {
        last = s
            .handle(&ab, post(&format!("n{i}"), "a.b"), Millis(now))
            .unwrap();
        now += RATE_WINDOW_MS;
    }
    assert_eq!(last, Accepted::Queued { evicted: true });
    assert_eq!(s.queued(), MAX_QUEUE);
    assert_eq!(s.stats().queue_overflow, 3);
    s.flush(&ab, &sink, Millis(now));
    let ids: Vec<_> = sink.shown().iter().map(|n| n.id().to_string()).collect();
    assert_eq!(ids.first().map(String::as_str), Some("n3"));
    assert_eq!(ids.last().map(String::as_str), Some("n22"));
}

// ---- replace and withdraw ----

#[test]
fn same_id_replaces_a_queued_notice() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    let mut newer = raw("1", "a.b");
    newer.body = "updated".to_string();
    assert_eq!(
        s.handle(&ab, NoticeMessage::Post(newer), T0),
        Ok(Accepted::Replaced)
    );
    assert_eq!(s.queued(), 1);
    s.flush(&ab, &sink, T0);
    assert_eq!(sink.shown().len(), 1);
    assert_eq!(sink.shown()[0].body(), "updated");
}

#[test]
fn same_id_after_it_was_shown_is_shown_again_for_the_sink_to_replace() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    assert_eq!(sink.shown().len(), 2);
    assert!(sink.withdrawn().is_empty());
}

#[test]
fn withdraw_removes_queued_and_shown_notices() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("q", "a.b"), T0).unwrap();
    assert_eq!(
        s.handle(&ab, NoticeMessage::Withdraw { id: "q".into() }, T0),
        Ok(Accepted::Withdrawn)
    );
    assert_eq!(s.queued(), 0);

    s.handle(&ab, post("s", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    assert_eq!(
        s.handle(&ab, NoticeMessage::Withdraw { id: "s".into() }, T0),
        Ok(Accepted::Withdrawn)
    );
    s.flush(&ab, &sink, T0);
    assert_eq!(sink.withdrawn(), vec!["s".to_string()]);
    assert_eq!(sink.shown().len(), 1);
    // A second withdraw finds nothing.
    assert_eq!(
        s.handle(&ab, NoticeMessage::Withdraw { id: "s".into() }, T0),
        Ok(Accepted::NothingToWithdraw)
    );
}

#[test]
fn withdraw_reaches_a_notice_shown_and_replaced_in_the_queue() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.handle(&ab, NoticeMessage::Withdraw { id: "1".into() }, T0)
        .unwrap();
    s.flush(&ab, &sink, T0);
    assert_eq!(sink.shown().len(), 1);
    assert_eq!(sink.withdrawn(), vec!["1".to_string()]);
}

#[test]
fn close_takes_everything_down_and_keeps_the_allow_list() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    s.flush(&ab, &sink, T0);
    s.handle(&ab, post("2", "a.b"), T0).unwrap();
    s.close(&sink);
    assert_eq!(s.queued(), 0);
    assert_eq!(sink.withdrawn(), vec!["1".to_string()]);
    assert!(s.apps().is_allowed("a.b"));
}

#[test]
fn a_failing_sink_drops_the_notice_and_counts_it() {
    let ab = abilities(true);
    let sink = FakeNoticeSink::new();
    sink.set_fail_show(true);
    let mut s = sync_with(&["a.b"]);
    s.handle(&ab, post("1", "a.b"), T0).unwrap();
    let report = s.flush(&ab, &sink, T0);
    assert_eq!(
        report,
        FlushReport {
            shown: 0,
            failed: 1
        }
    );
    assert_eq!(s.stats().sink_failed, 1);
    assert_eq!(s.queued(), 0);
    // Not shown, so a withdraw has nothing on screen to reach.
    assert_eq!(
        s.handle(&ab, NoticeMessage::Withdraw { id: "1".into() }, T0),
        Ok(Accepted::NothingToWithdraw)
    );
}

#[test]
fn invalid_notices_are_counted() {
    let ab = abilities(true);
    let mut s = sync_with(&["a.b"]);
    let r = s.handle(&ab, post("bad id", "a.b"), T0);
    assert!(matches!(r, Err(Dropped::Invalid(_))));
    assert_eq!(s.stats().invalid, 1);
}

// ---- privacy ----

#[test]
fn debug_output_never_contains_the_text() {
    let mut r = raw("id-secret", "app.secret");
    r.title = "TITLE-SECRET".to_string();
    r.body = "BODY-SECRET".to_string();
    r.app_label = "LABEL-SECRET".to_string();
    let n = sanitize(&r).unwrap();
    let ab = abilities(true);
    let mut s = sync_with(&["app.secret"]);
    s.handle(&ab, NoticeMessage::Post(r.clone()), T0).unwrap();
    for dbg in [
        format!("{r:?}"),
        format!("{n:?}"),
        format!("{:?}", NoticeMessage::Post(r)),
        format!("{s:?}"),
    ] {
        assert!(!dbg.contains("SECRET"), "{dbg}");
    }
}
