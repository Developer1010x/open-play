//! Shared Notice Sync vectors in `fixtures/notices/`, which the Kotlin port
//! (`android/core-notices`) must also pass (see `fixtures/README.md`).
//!
//! Notice Sync has no wire format yet (`notice_sync/sync.rs`), so these pin the
//! rules, not bytes: what `sanitize` makes of a notice or why it refuses it, and
//! what `NoticeSync::handle` does with a scripted run of posts, withdrawals,
//! allow-list changes and grants. Each test builds its file from what the Rust
//! code does now and fails if the saved one differs.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures` writes
//! the files instead.

use openplay_abilities::input::Millis;
use openplay_abilities::notice_sync::{
    sanitize, Accepted, AllowError, Dropped, FakeNoticeSink, NoticeError, NoticeMessage,
    NoticeSync, RawNotice, GLOBAL_RATE_MAX, MAX_ALLOWED_APPS, MAX_APP_ID_CHARS,
    MAX_APP_LABEL_CHARS, MAX_BODY_CHARS, MAX_ID_CHARS, MAX_QUEUE, MAX_RAW_FIELD_BYTES,
    MAX_SHOWN_TRACKED, MAX_TITLE_CHARS, PER_APP_RATE_MAX, RATE_WINDOW_MS,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use serde_json::{json, Value};
use std::path::PathBuf;

// ── Writing and comparing ──────────────────────────────────────────────────────

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures";
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fresh).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/{name} ({e}). Write it with: {regenerate}")
        });
    if saved == fresh {
        return;
    }
    let (saved_cases, fresh_cases) = (&saved["cases"], &fresh["cases"]);
    // Bounded: when only something outside "cases" differs, every index
    // compares equal and an open range would never end.
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    let first = (0..len(saved_cases).max(len(fresh_cases)))
        .find(|&i| saved_cases.get(i) != fresh_cases.get(i))
        .filter(|_| saved_cases.is_array());
    let detail = match first {
        Some(i) if saved_cases.get(i).is_some() || fresh_cases.get(i).is_some() => format!(
            "first difference in case {i}:\n  saved: {}\n  now:   {}",
            saved_cases.get(i).unwrap_or(&Value::Null),
            fresh_cases.get(i).unwrap_or(&Value::Null)
        ),
        _ => "the difference is outside \"cases\"".to_string(),
    };
    panic!(
        "fixtures/{name} no longer matches what the Rust code does; {detail}\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

// ── Shapes ─────────────────────────────────────────────────────────────────────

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

fn raw_json(r: &RawNotice) -> Value {
    json!({
        "id": r.id,
        "app_id": r.app_id,
        "app_label": r.app_label,
        "title": r.title,
        "body": r.body,
        "posted_at_ms": r.posted_at_ms,
    })
}

fn error_json(e: NoticeError) -> Value {
    match e {
        NoticeError::Empty(f) => json!({"kind": "empty", "field": f}),
        NoticeError::TooLong(f) => json!({"kind": "too_long", "field": f}),
        NoticeError::BadChar(f) => json!({"kind": "bad_char", "field": f}),
        NoticeError::NoText => json!({"kind": "no_text", "field": null}),
    }
}

fn limits() -> Value {
    json!({
        "max_id_chars": MAX_ID_CHARS,
        "max_app_id_chars": MAX_APP_ID_CHARS,
        "max_app_label_chars": MAX_APP_LABEL_CHARS,
        "max_title_chars": MAX_TITLE_CHARS,
        "max_body_chars": MAX_BODY_CHARS,
        "max_raw_field_bytes": MAX_RAW_FIELD_BYTES,
        "max_allowed_apps": MAX_ALLOWED_APPS,
        "max_queue": MAX_QUEUE,
        "max_shown_tracked": MAX_SHOWN_TRACKED,
        "rate_window_ms": RATE_WINDOW_MS,
        "global_rate_max": GLOBAL_RATE_MAX,
        "per_app_rate_max": PER_APP_RATE_MAX,
    })
}

// ── sanitize ───────────────────────────────────────────────────────────────────

fn sanitize_inputs() -> Vec<(&'static str, RawNotice)> {
    let base = || raw("1", "a.b");
    let with = |f: &dyn Fn(&mut RawNotice)| {
        let mut r = base();
        f(&mut r);
        r
    };
    vec![
        ("plain", base()),
        (
            "hidden_and_bidi_stripped",
            with(&|r| {
                r.title = "Bank\u{202E}gnihtemos\u{200B}\u{0007}\u{0000}!".into();
                r.body = "pay\u{2066}now\u{E000}".into();
                r.app_label = "Pa\u{202E}y".into();
            }),
        ),
        (
            "title_flattens_lines_body_keeps_them",
            with(&|r| {
                r.title = "one\ntwo\r\nthree\tfour".into();
                r.body = "a\n\n\nb\r\nc".into();
            }),
        ),
        (
            "whitespace_kinds",
            with(&|r| {
                // NBSP and ideographic space become a space; U+0085, VT, FF and
                // U+2028 are control or hidden and vanish; edges are trimmed.
                r.title = "  a\u{00A0}b\u{3000}c\u{0085}d\u{000B}e\u{000C}f\u{2028}g  ".into();
                r.body = "\n\n x \n \n y \u{2029} z\n".into();
            }),
        ),
        (
            "newline_then_space_is_one_newline",
            with(&|r| r.body = "a \n b\r\n\r\nc".into()),
        ),
        (
            "title_cut_at_limit",
            with(&|r| r.title = "t".repeat(MAX_TITLE_CHARS + 50)),
        ),
        (
            "title_exactly_at_limit",
            with(&|r| r.title = "t".repeat(MAX_TITLE_CHARS)),
        ),
        (
            "body_cut_counts_chars_not_bytes",
            with(&|r| r.body = "é".repeat(MAX_BODY_CHARS + 1)),
        ),
        (
            "emoji_count_as_one_char",
            with(&|r| r.title = "\u{1F600}".repeat(MAX_TITLE_CHARS + 1)),
        ),
        (
            "cut_after_cleaning",
            with(&|r| r.title = format!("{}{}", "\u{200B}".repeat(500), "x".repeat(10))),
        ),
        (
            "combining_marks_kept",
            with(&|r| r.title = "e\u{0301}a\u{0300}".into()),
        ),
        ("title_empty_body_set", with(&|r| r.title = String::new())),
        ("body_empty_title_set", with(&|r| r.body = String::new())),
        (
            "no_visible_text",
            with(&|r| {
                r.title = "\u{200B} ".into();
                r.body = "\u{202E}\n\n".into();
            }),
        ),
        ("empty_id", raw("", "a.b")),
        ("whitespace_id", raw(" \t", "a.b")),
        ("id_with_space", raw("a b", "a.b")),
        ("id_with_nbsp", raw("a\u{00A0}b", "a.b")),
        ("id_with_bidi", raw("a\u{202E}b", "a.b")),
        ("id_at_limit", raw(&"i".repeat(MAX_ID_CHARS), "a.b")),
        ("id_too_long", raw(&"i".repeat(MAX_ID_CHARS + 1), "a.b")),
        (
            "id_too_long_beats_bad_char",
            raw(&"i ".repeat(MAX_ID_CHARS), "a.b"),
        ),
        ("id_is_checked_before_app_id", raw("", "")),
        ("empty_app_id", raw("1", "")),
        ("app_id_with_space", raw("1", "a b")),
        ("app_id_at_limit", raw("1", &"a".repeat(MAX_APP_ID_CHARS))),
        (
            "app_id_too_long",
            raw("1", &"a".repeat(MAX_APP_ID_CHARS + 1)),
        ),
        (
            "app_label_hidden_only",
            with(&|r| r.app_label = "\u{200B}\u{202E}".into()),
        ),
        (
            "app_label_at_limit",
            with(&|r| r.app_label = "L".repeat(MAX_APP_LABEL_CHARS)),
        ),
        (
            "app_label_too_long_is_refused_not_cut",
            with(&|r| r.app_label = "L".repeat(MAX_APP_LABEL_CHARS + 1)),
        ),
        (
            "app_label_counted_after_cleaning",
            with(&|r| {
                r.app_label = format!(
                    "{}{}",
                    "L".repeat(MAX_APP_LABEL_CHARS),
                    "\u{200B}".repeat(10)
                )
            }),
        ),
        (
            "app_label_lines_flattened",
            with(&|r| r.app_label = "My\nApp".into()),
        ),
        (
            "body_over_raw_bytes",
            with(&|r| r.body = "x".repeat(MAX_RAW_FIELD_BYTES + 1)),
        ),
        (
            "body_at_raw_bytes",
            with(&|r| r.body = "x".repeat(MAX_RAW_FIELD_BYTES)),
        ),
        (
            "title_over_raw_bytes_in_multibyte",
            with(&|r| r.title = "é".repeat(MAX_RAW_FIELD_BYTES / 2 + 1)),
        ),
        (
            "title_checked_before_body_for_bytes",
            with(&|r| {
                r.title = "x".repeat(MAX_RAW_FIELD_BYTES + 1);
                r.body = "x".repeat(MAX_RAW_FIELD_BYTES + 1);
            }),
        ),
        (
            "private_use_and_tags_stripped",
            with(&|r| r.title = "a\u{E0041}b\u{F0000}c\u{FEFF}d\u{00AD}e".into()),
        ),
        ("posted_at_large", with(&|r| r.posted_at_ms = u64::MAX / 2)),
    ]
}

#[test]
fn notice_sanitize_fixtures() {
    let mut cases = Vec::new();
    for (name, r) in sanitize_inputs() {
        let mut case = json!({"name": name, "input": raw_json(&r)});
        match sanitize(&r) {
            Ok(n) => {
                case["expect"] = json!("ok");
                case["notice"] = json!({
                    "id": n.id(),
                    "app_id": n.app_id(),
                    "app_label": n.app_label(),
                    "title": n.title(),
                    "body": n.body(),
                    "posted_at_ms": n.posted_at_ms(),
                });
                // The phone may send what it already cleaned: cleaning it again
                // on the computer must change nothing.
                let again = sanitize(&RawNotice {
                    id: n.id().into(),
                    app_id: n.app_id().into(),
                    app_label: n.app_label().into(),
                    title: n.title().into(),
                    body: n.body().into(),
                    posted_at_ms: n.posted_at_ms(),
                })
                .unwrap();
                assert_eq!(again, n, "sanitize is not idempotent for {name}");
            }
            Err(e) => {
                case["expect"] = json!("refused");
                case["error"] = error_json(e);
            }
        }
        cases.push(case);
    }
    check_fixture(
        "notices/sanitize.json",
        json!({
            "about": "notice_sync::sanitize: an untrusted notice in, the cleaned notice or the refusal out. Lengths count code points; byte limits count UTF-8.",
            "limits": limits(),
            "cases": cases,
        }),
    );
}

// ── NoticeSync runs ────────────────────────────────────────────────────────────

const DEV: &str = "phone-1";

enum Step {
    Grant,
    /// `Abilities::stop`, then a flush, which closes the session state.
    Revoke,
    Allow(String),
    Disallow(String),
    Post(u64, RawNotice),
    Withdraw(String),
}

fn post(at: u64, id: &str, app: &str) -> Step {
    Step::Post(at, raw(id, app))
}

fn scenarios() -> Vec<(&'static str, Vec<Step>)> {
    use Step::*;
    let a = |s: &str| Allow(s.to_string());
    let many_apps: Vec<String> = (0..=GLOBAL_RATE_MAX).map(|i| format!("app.n{i}")).collect();
    let mut global = vec![Grant];
    global.extend(many_apps.iter().map(|s| a(s)));
    global.extend(
        many_apps
            .iter()
            .enumerate()
            .map(|(i, app)| post(0, &format!("n{i}"), app)),
    );
    global.push(post(RATE_WINDOW_MS, "after", &many_apps[0]));

    let mut full_list: Vec<Step> = (0..MAX_ALLOWED_APPS)
        .map(|i| a(&format!("app.n{i}")))
        .collect();
    full_list.extend([
        a("one.more"),
        a("app.n0"),
        Disallow("app.n0".into()),
        a("one.more"),
        a("bad id"),
        a(""),
        a(&"x".repeat(MAX_APP_ID_CHARS + 1)),
        Disallow("never.allowed".into()),
    ]);

    let mut per_app = vec![Grant, a("a.b"), a("c.d")];
    per_app.extend((0..PER_APP_RATE_MAX as u64).map(|i| post(i, &format!("n{i}"), "a.b")));
    per_app.extend([
        post(100, "late", "a.b"),
        post(100, "other", "c.d"),
        post(RATE_WINDOW_MS - 1, "edge", "a.b"),
        post(RATE_WINDOW_MS, "again", "a.b"),
    ]);

    let mut budget = vec![Grant, a("a.b")];
    budget.extend((0..PER_APP_RATE_MAX).map(|i| post(0, &format!("n{i}"), "a.b")));
    budget.extend((0..20).map(|_| post(5_000, "spam", "a.b")));
    budget.push(post(RATE_WINDOW_MS, "ok", "a.b"));

    let mut backwards = vec![Grant, a("a.b")];
    backwards.extend((0..PER_APP_RATE_MAX).map(|i| post(50_000, &format!("n{i}"), "a.b")));
    backwards.extend([post(0, "earlier", "a.b"), post(60_000, "later", "a.b")]);

    let mut replace_counts = vec![Grant, a("a.b")];
    replace_counts.extend((0..PER_APP_RATE_MAX + 1).map(|_| post(0, "same", "a.b")));

    let mut revoke = vec![Grant, a("a.b")];
    revoke.extend((0..PER_APP_RATE_MAX).map(|i| post(0, &format!("n{i}"), "a.b")));
    revoke.extend([
        Revoke,
        post(0, "x", "a.b"),
        Withdraw("n0".into()),
        Grant,
        post(0, "y", "a.b"),
        Withdraw("n0".into()),
        Withdraw("y".into()),
    ]);

    let mut invalid = vec![Grant, a("a.b")];
    let mut no_text = raw("t", "a.b");
    no_text.title = "\u{200B}".into();
    no_text.body = String::new();
    invalid.extend([
        post(0, "bad id", "a.b"),
        post(0, "1", "bad app"),
        Post(0, no_text),
        // Invalid comes before the allow list: an unknown app with a bad id is
        // counted as invalid.
        post(0, "bad id", "un.known"),
    ]);

    vec![
        (
            "nothing_allowed_by_default",
            vec![Grant, post(0, "1", "a.b")],
        ),
        (
            "only_the_allowed_app",
            vec![
                Grant,
                a("good.app"),
                post(0, "1", "good.app"),
                post(0, "2", "evil.app"),
            ],
        ),
        (
            "nothing_without_the_grant",
            vec![a("a.b"), post(0, "1", "a.b"), Withdraw("1".into())],
        ),
        ("allow_list_bounded", full_list),
        ("per_app_rate_limit", per_app),
        ("global_rate_limit", global),
        ("refused_posts_do_not_use_the_budget", budget),
        ("clock_going_backwards", backwards),
        ("a_replace_counts_against_the_rate", replace_counts),
        (
            "replace_and_withdraw",
            vec![
                Grant,
                a("a.b"),
                post(0, "1", "a.b"),
                post(0, "1", "a.b"),
                Withdraw("1".into()),
                Withdraw("1".into()),
                Withdraw("never".into()),
            ],
        ),
        (
            "disallow_takes_an_app_away",
            vec![
                Grant,
                a("a.one"),
                a("b.two"),
                post(0, "1", "a.one"),
                post(0, "3", "b.two"),
                Disallow("a.one".into()),
                post(0, "4", "a.one"),
                Withdraw("1".into()),
                Withdraw("3".into()),
            ],
        ),
        ("revoke_clears_and_regrant_starts_fresh", revoke),
        ("invalid_notices", invalid),
    ]
}

fn run(steps: Vec<Step>) -> Vec<Value> {
    let mut ab = Abilities::new(PairedStore::new(PathBuf::from(
        "/nonexistent/openplay-notice-fixtures.json",
    )));
    let sink = FakeNoticeSink::new();
    let mut s = NoticeSync::new(DEV);
    let mut out = Vec::new();
    for step in steps {
        let v = match step {
            Step::Grant => {
                let id = ab
                    .request(DEV, "Phone", Ability::Notices, Scope::Session)
                    .unwrap()
                    .id();
                ab.decide(id, true);
                json!({"op": "grant"})
            }
            Step::Revoke => {
                ab.stop(DEV, Ability::Notices);
                s.flush(&ab, &sink, Millis(0));
                json!({"op": "revoke"})
            }
            Step::Allow(app) => {
                let result = match s.allow_app(&app) {
                    Ok(()) => json!({"result": "ok"}),
                    Err(AllowError::Full) => json!({"result": "full"}),
                    Err(AllowError::Invalid(e)) => {
                        json!({"result": "invalid", "error": error_json(e)})
                    }
                };
                let mut v = json!({"op": "allow", "app_id": app});
                v.as_object_mut()
                    .unwrap()
                    .extend(result.as_object().unwrap().clone());
                v
            }
            Step::Disallow(app) => {
                let was = s.disallow_app(&app);
                json!({"op": "disallow", "app_id": app, "result": was})
            }
            Step::Post(at, r) => {
                let mut v = json!({"op": "post", "at_ms": at, "notice": raw_json(&r)});
                match s.handle(&ab, NoticeMessage::Post(r), Millis(at)) {
                    Ok(Accepted::Queued { .. }) | Ok(Accepted::Replaced) => {
                        v["result"] = json!("accepted")
                    }
                    Ok(other) => panic!("a post answered {other:?}"),
                    Err(Dropped::Invalid(e)) => {
                        v["result"] = json!("invalid");
                        v["error"] = error_json(e);
                    }
                    Err(Dropped::NotGranted) => v["result"] = json!("not_granted"),
                    Err(Dropped::UnknownApp) => v["result"] = json!("unknown_app"),
                    Err(Dropped::RateLimited) => v["result"] = json!("rate_limited"),
                }
                v
            }
            Step::Withdraw(id) => {
                let result =
                    match s.handle(&ab, NoticeMessage::Withdraw { id: id.clone() }, Millis(0)) {
                        Ok(Accepted::Withdrawn) => "withdrawn",
                        Ok(Accepted::NothingToWithdraw) => "nothing_to_withdraw",
                        Err(Dropped::NotGranted) => "not_granted",
                        other => panic!("a withdraw answered {other:?}"),
                    };
                json!({"op": "withdraw", "id": id, "result": result})
            }
        };
        out.push(v);
    }
    out
}

#[test]
fn notice_sync_fixtures() {
    let cases: Vec<Value> = scenarios()
        .into_iter()
        .map(|(name, steps)| json!({"name": name, "steps": run(steps)}))
        .collect();
    check_fixture(
        "notices/sync.json",
        json!({
            "about": "notice_sync::NoticeSync::handle over scripted runs for one device. A post is accepted (queued or replaced) or dropped with a reason; nothing is flushed except by revoke.",
            "device_id": DEV,
            "limits": limits(),
            "cases": cases,
        }),
    );
}
