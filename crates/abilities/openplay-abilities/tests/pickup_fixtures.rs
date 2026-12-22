//! Pick Up's vectors in `fixtures/links/pickup.json`, which the Kotlin port
//! (`android/core-links`, `PickUpFixturesTest`) replays (`fixtures/README.md`).
//!
//! Every answer comes from the real code: `validate_link` for each input, and
//! scripted runs of the real `LinkPrompt` with real `Abilities` grants.
//!
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test pickup_fixtures`
//! writes the file. Without the variable the same test compares, and fails
//! when the Rust behaviour changed.

use std::fs;
use std::path::PathBuf;

use openplay_abilities::platform::fake::FakeUrlOpener;
use openplay_abilities::{
    validate_link, Abilities, Ability, LinkError, LinkOutcome, LinkPrompt, LinkPromptId,
    OfferError, Scope, MAX_LINK_CHARS,
};
use openplay_crypto::pairing::PairedStore;
use serde_json::{json, Value};

const REGENERATE: &str =
    "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test pickup_fixtures";

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/links/pickup.json")
}

/// Writes `fresh` when regenerating, otherwise checks it against the file.
fn write_or_compare(fresh: Value) {
    let file = path();
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: Value = fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/links/pickup.json ({e}). Write it with: {REGENERATE}")
        });
    assert!(
        saved == fresh,
        "fixtures/links/pickup.json no longer matches what the Rust code does.\n\
         If the change is intended, regenerate with\n  {REGENERATE}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

fn error_name(e: LinkError) -> &'static str {
    match e {
        LinkError::TooLong => "too_long",
        LinkError::HiddenCharacter => "hidden_character",
        LinkError::Malformed => "malformed",
        LinkError::Scheme => "scheme",
        LinkError::NoHost => "no_host",
        LinkError::Userinfo => "userinfo",
    }
}

fn verdict(raw: &str) -> Value {
    match validate_link(raw) {
        Ok(l) => json!({
            "ok": {
                "url": l.url().as_str(),
                "display_host": l.display_host(),
                "is_idn": l.is_idn(),
                "is_local": l.is_local_address(),
            }
        }),
        Err(e) => json!({ "error": error_name(e) }),
    }
}

/// `(name, input)`. Names are unique and stable: the Kotlin test lists its
/// known differences by name.
fn inputs() -> Vec<(&'static str, String)> {
    let s = |x: &str| x.to_string();
    let base = "https://example.org/";
    let mut v: Vec<(&'static str, String)> = vec![
        // Benign.
        ("plain_https", s("https://example.org/")),
        ("plain_http", s("http://example.org/")),
        ("no_path", s("https://example.org")),
        (
            "path_query_fragment",
            s("https://example.org/a/b?c=d&e=f#g"),
        ),
        ("empty_query", s("https://example.org/?")),
        ("empty_fragment", s("https://example.org/#")),
        ("query_without_path", s("https://example.org?x=1")),
        ("fragment_without_path", s("https://example.org#top")),
        ("subdomains", s("https://login.accounts.example.org/x")),
        ("hyphen_host", s("https://my-site.example.org/")),
        ("digit_labels", s("https://1.2.3.example.org/")),
        ("uppercase_scheme", s("HTTPS://example.org/")),
        ("mixed_case_scheme", s("hTtP://example.org/")),
        ("uppercase_host", s("https://ExAmPlE.ORG/Path")),
        ("uppercase_path_kept", s("https://example.org/ABC?Q=R#F")),
        (
            "sub_delims_in_path",
            s("https://example.org/a!$&'()*+,;=:@b"),
        ),
        ("unreserved_in_path", s("https://example.org/a-b._~c")),
        ("question_in_query", s("https://example.org/a?b?c/d")),
        ("question_in_fragment", s("https://example.org/a#b?c/d")),
        ("apostrophe_in_query", s("https://example.org/?a='b'")),
        ("apostrophe_in_fragment", s("https://example.org/#'a'")),
        ("double_slash_in_path", s("https://example.org//a//b")),
        ("trailing_dot_host", s("https://example.org./")),
        ("long_label", format!("https://{}.org/", "a".repeat(70))),
        ("percent_in_path", s("https://example.org/a%20b%2Fc")),
        ("percent_lowercase_hex", s("https://example.org/%e2%82%ac")),
        ("percent_00", s("https://example.org/%00")),
        ("percent_00_in_query", s("https://example.org/?q=%00")),
        ("percent_invalid", s("https://example.org/%zz")),
        ("percent_alone", s("https://example.org/100%")),
        ("percent_in_host", s("https://exa%6dple.org/")),
        ("percent_2e_segment", s("https://example.org/a/%2e/b")),
        ("percent_2e_2e_segment", s("https://example.org/a/%2E%2e/b")),
        ("dot_segment", s("https://example.org/a/./b")),
        ("dot_dot_segment", s("https://example.org/a/../b")),
        ("dot_dot_above_root", s("https://example.org/../../etc")),
        ("dots_inside_segment", s("https://example.org/a.../..b")),
        ("dot_segment_in_query", s("https://example.org/?a/../b")),
        // Ports.
        ("port", s("https://example.org:8443/x")),
        ("default_port_https", s("https://example.org:443/")),
        ("default_port_http", s("http://example.org:80/a")),
        ("http_on_443", s("http://example.org:443/")),
        ("https_on_80", s("https://example.org:80/")),
        ("port_leading_zeros", s("https://example.org:0080/")),
        ("port_zero", s("https://example.org:0/")),
        ("port_max", s("https://example.org:65535/")),
        ("port_too_big", s("https://example.org:65536/")),
        ("port_empty", s("https://example.org:/")),
        ("port_letters", s("https://example.org:8o/")),
        ("port_many_zeros", s("https://example.org:00000000000443/")),
        // Schemes.
        ("javascript", s("javascript:alert(1)")),
        ("javascript_upper", s("JAVASCRIPT:alert(1)")),
        (
            "javascript_slashes",
            s("javascript://example.org/%0aalert(1)"),
        ),
        ("data", s("data:text/html,<script>alert(1)</script>")),
        ("data_base64", s("data:text/html;base64,PHNjcmlwdD4=")),
        ("file", s("file:///etc/passwd")),
        ("file_host", s("file://localhost/etc/passwd")),
        ("intent", s("intent://x#Intent;scheme=http;end")),
        (
            "intent_opaque",
            s("intent:#Intent;action=android.intent.action.VIEW;end"),
        ),
        ("ftp", s("ftp://example.org/")),
        ("ws", s("ws://example.org/")),
        ("ssh", s("ssh://host")),
        ("mailto", s("mailto:a@example.org")),
        ("tel", s("tel:+15551234567")),
        ("blob", s("blob:https://example.org/uuid")),
        ("content", s("content://com.example/x")),
        ("market", s("market://details?id=x")),
        ("vbscript", s("vbscript:msgbox")),
        ("about_blank", s("about:blank")),
        ("view_source", s("view-source:https://example.org/")),
        ("httpx", s("httpx://example.org/")),
        ("https_no_colon", s("https//example.org/")),
        ("scheme_only", s("https:")),
        ("one_letter_scheme", s("a:b")),
        ("scheme_starts_digit", s("1http://example.org/")),
        ("no_scheme", s("example.org/x")),
        ("protocol_relative", s("//example.org/")),
        ("empty", s("")),
        // Special-scheme shapes the url crate repairs.
        ("no_slashes", s("https:example.org")),
        ("one_slash", s("https:/example.org")),
        ("three_slashes", s("https:///example.org/path")),
        ("backslashes", s("https:\\\\example.org\\a")),
        ("backslash_in_path", s("https://example.org\\a\\b")),
        ("backslash_in_query", s("https://example.org/?a\\b")),
        ("mixed_slashes", s("https:/\\example.org/")),
        // Hosts.
        ("empty_host", s("https://")),
        ("empty_host_port", s("https://:80/")),
        ("empty_host_query", s("https://?x")),
        ("empty_label", s("https://a..b/")),
        ("leading_dot_host", s("https://.example.org/")),
        ("underscore_host", s("https://my_host.example.org/")),
        ("host_lt", s("https://exa<mple.org/")),
        ("host_pipe", s("https://a|b.org/")),
        ("localhost", s("http://localhost:3000/")),
        ("localhost_upper", s("http://LOCALHOST/")),
        ("sub_localhost", s("http://app.localhost/")),
        ("dot_local", s("http://printer.local/")),
        ("dot_local_trailing", s("http://printer.local./")),
        ("localhost_lookalike", s("http://localhost.example.org/")),
        // IDN and punycode.
        ("idn_cyrillic_a", s("https://\u{0430}pple.com/")),
        ("idn_mixed_script", s("https://p\u{0430}yp\u{0430}l.com/")),
        ("idn_german", s("https://m\u{00fc}nchen.de/")),
        ("idn_fullwidth", s("https://\u{ff45}xample.org/")),
        ("idn_fullwidth_dot", s("https://example\u{3002}org/")),
        ("punycode_valid", s("https://xn--pple-43d.com/")),
        ("punycode_upper", s("https://XN--PPLE-43D.com/")),
        ("punycode_invalid", s("https://xn--a.com/")),
        ("punycode_ascii_only", s("https://xn--abc-.com/")),
        ("non_ascii_path", s("https://example.org/caf\u{00e9}")),
        ("non_ascii_query", s("https://example.org/?q=\u{00e9}")),
        ("non_ascii_fragment", s("https://example.org/#\u{00e9}")),
        ("emoji_path", s("https://example.org/\u{1F600}")),
        // IP literals.
        ("ipv4", s("http://93.184.216.34/")),
        ("ipv4_loopback", s("http://127.0.0.1:8080/")),
        ("ipv4_private_10", s("http://10.1.2.3/")),
        ("ipv4_private_172", s("http://172.16.0.1/")),
        ("ipv4_172_outside", s("http://172.32.0.1/")),
        ("ipv4_private_192", s("http://192.168.1.1/")),
        (
            "ipv4_link_local",
            s("http://169.254.169.254/latest/meta-data"),
        ),
        ("ipv4_unspecified", s("http://0.0.0.0/")),
        ("ipv4_broadcast", s("http://255.255.255.255/")),
        ("ipv4_integer", s("http://2130706433/")),
        ("ipv4_hex", s("http://0x7f.1/")),
        ("ipv4_hex_upper", s("http://0X7F.0.0.1/")),
        ("ipv4_octal", s("http://0177.0.0.1/")),
        ("ipv4_two_parts", s("http://127.1/")),
        ("ipv4_three_parts", s("http://10.0.258/")),
        ("ipv4_hex_empty", s("http://0x/")),
        ("ipv4_trailing_dot", s("http://127.0.0.1./")),
        ("ipv4_part_too_big", s("http://256.0.0.1/")),
        ("ipv4_last_too_big", s("http://1.2.3.256/")),
        ("ipv4_five_parts", s("http://1.2.3.4.5/")),
        ("ipv4_bad_octal", s("http://08.0.0.1/")),
        ("ipv4_overflow", s("http://4294967296/")),
        ("ipv4_max_integer", s("http://4294967295/")),
        ("ipv4_bad_hex", s("http://0x1g/")),
        ("ipv4_last_label_numeric", s("http://example.123/")),
        ("ipv4_last_label_hex", s("http://example.0x1/")),
        ("ipv4_dash", s("http://1.2.3-4/")),
        ("ipv6_loopback", s("http://[::1]/")),
        ("ipv6_port", s("http://[::1]:8080/x")),
        ("ipv6_unspecified", s("http://[::]/")),
        (
            "ipv6_full",
            s("http://[2001:0DB8:0000:0000:0000:0000:0000:0001]/"),
        ),
        (
            "ipv6_compress_first_longest",
            s("http://[1:0:0:2:0:0:0:3]/"),
        ),
        ("ipv6_compress_tie", s("http://[1:0:0:2:0:0:3:4]/")),
        ("ipv6_lone_zero", s("http://[1:0:2:3:4:5:6:7]/")),
        ("ipv6_trailing_compress", s("http://[1::]/")),
        ("ipv6_ula", s("http://[fd00::1]/")),
        ("ipv6_link_local", s("http://[fe80::1]/")),
        ("ipv6_fec0", s("http://[fec0::1]/")),
        ("ipv6_global", s("http://[2606:4700::1111]/")),
        ("ipv6_v4_mapped", s("http://[::ffff:127.0.0.1]/")),
        ("ipv6_v4_embedded_hex", s("http://[::ffff:7f00:1]/")),
        ("ipv6_zone", s("http://[fe80::1%25eth0]/")),
        ("ipv6_too_many", s("http://[1:2:3:4:5:6:7:8:9]/")),
        ("ipv6_two_compress", s("http://[1::2::3]/")),
        ("ipv6_single_colon_start", s("http://[:1]/")),
        ("ipv6_unclosed", s("http://[::1/")),
        ("ipv6_long_piece", s("http://[12345::1]/")),
        ("ipv6_empty", s("http://[]/")),
        ("ipv6_trailing_colon", s("http://[1:2:3:4:5:6:7:]/")),
        ("ipv6_eight_with_compress", s("http://[1:2:3:4::5:6:7:8]/")),
        // User names and @-tricks.
        ("userinfo_trick", s("https://good.com@evil.com/")),
        ("userinfo_password", s("https://a:b@example.org/")),
        ("userinfo_user", s("https://user@example.org/")),
        ("userinfo_password_only", s("https://:pw@example.org/")),
        ("userinfo_empty", s("https://@example.org/")),
        ("userinfo_colon_only", s("https://:@example.org/")),
        ("userinfo_two_at", s("https://a@b@evil.com/")),
        ("userinfo_slash_trick", s("https://good.com%2f@evil.com/")),
        ("at_in_path", s("https://example.org/@evil.com")),
        ("at_in_query", s("https://example.org/?u=a@b")),
        ("userinfo_no_host", s("https://user@/")),
        // Hidden characters (all refused before parsing).
        ("tab_inside", s("https://exam\tple.org/")),
        ("newline_inside", s("https://example.org/a\nb")),
        ("cr_inside", s("https://example.org/a\rb")),
        ("leading_space", s(" https://example.org/")),
        ("trailing_space", s("https://example.org/ ")),
        ("space_inside", s("https://example.org/a b")),
        ("nul", s("https://example.org/\0")),
        ("del", s("https://example.org/\u{7f}")),
        ("c1_nel", s("https://example.org/\u{85}")),
        ("nbsp", s("https://example.org/\u{a0}")),
        ("ideographic_space", s("https://example.org/\u{3000}")),
        ("rlo", s("https://example.org/\u{202E}gpj.exe")),
        ("lri", s("https://example.org/\u{2066}")),
        ("lrm", s("https://example.org/\u{200E}")),
        ("zwsp_host", s("https://exa\u{200B}mple.org/")),
        ("bom", s("\u{FEFF}https://example.org/")),
        ("soft_hyphen", s("https://exam\u{AD}ple.org/")),
        ("private_use", s("https://example.org/\u{E000}")),
        ("tag_char", s("https://example.org/\u{E0041}")),
        // Characters the url crate encodes.
        ("quote_in_path", s("https://example.org/a\"b")),
        ("lt_gt_in_path", s("https://example.org/<b>")),
        ("backtick_in_path", s("https://example.org/a`b")),
        ("braces_in_path", s("https://example.org/{a}")),
        ("caret_in_path", s("https://example.org/a^b")),
        ("pipe_in_path", s("https://example.org/a|b")),
        ("brackets_in_path", s("https://example.org/[a]")),
        ("quote_in_query", s("https://example.org/?a\"b")),
        ("lt_in_fragment", s("https://example.org/#<a>")),
        ("backtick_in_fragment", s("https://example.org/#a`b")),
        ("hash_in_fragment", s("https://example.org/#a#b")),
    ];
    // Lengths: Rust counts characters, before and after normalising.
    let fill = |n: usize| format!("{base}{}", "a".repeat(n - base.len()));
    v.push(("length_exact", fill(MAX_LINK_CHARS)));
    v.push(("length_one_over", fill(MAX_LINK_CHARS + 1)));
    v.push((
        "length_exact_grows_by_slash",
        format!("https://{}", "a".repeat(MAX_LINK_CHARS - 8)),
    ));
    v.push((
        "length_exact_shrinks_by_port",
        format!(
            "https://example.org:443/{}",
            "a".repeat(MAX_LINK_CHARS - 24)
        ),
    ));
    v.push((
        "length_exact_grows_by_encoding",
        format!(
            "{base}{}\u{00e9}",
            "a".repeat(MAX_LINK_CHARS - base.len() - 1)
        ),
    ));
    v.push((
        "length_exact_javascript",
        format!("javascript:{}", "a".repeat(MAX_LINK_CHARS - 11)),
    ));
    v.push(("length_very_long", fill(100_000)));
    v
}

/// The scripted prompt runs: each step is applied to a real `LinkPrompt`
/// and a real `Abilities`, and what came back is recorded.
fn prompt_scripts() -> Vec<Value> {
    let link = "https://example.org/a?b=c";
    let scripts: Vec<(&str, Vec<Value>)> = vec![
        (
            "allow_opens_once",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "decide", "answers": 1, "allow": true}),
                json!({"op": "decide", "answers": 1, "allow": true}),
            ],
        ),
        (
            "deny_opens_nothing",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "decide", "answers": 1, "allow": false}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "http://LOCALHOST:80/x"}),
                json!({"op": "decide", "answers": 3, "allow": true}),
            ],
        ),
        (
            "not_granted",
            vec![
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "grant", "device": "other"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
            ],
        ),
        (
            "one_at_a_time",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "grant", "device": "other"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "offer", "device": "other", "name": "Tablet", "link": "https://example.com/"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "javascript:alert(1)"}),
                json!({"op": "decide", "answers": 2, "allow": true}),
                json!({"op": "offer", "device": "other", "name": "Tablet", "link": "https://example.com/"}),
            ],
        ),
        (
            "grant_checked_before_busy",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "offer", "device": "nobody", "name": "Phone", "link": link}),
            ],
        ),
        (
            "busy_before_name_and_link",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "offer", "device": "dev", "name": "", "link": "file:///etc/passwd"}),
            ],
        ),
        (
            "bad_name_then_bad_link",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "", "link": link}),
                json!({"op": "offer", "device": "dev", "name": "Bad\u{202E}Name", "link": "javascript:x"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "javascript:alert(1)"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "https://a@b.org/"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "https://exa\u{200B}mple.org/"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
            ],
        ),
        (
            "stop_between_offer_and_allow",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "stop", "device": "dev"}),
                json!({"op": "decide", "answers": 1, "allow": true}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
            ],
        ),
        (
            "cancel",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "cancel", "answers": 1}),
                json!({"op": "cancel", "answers": 1}),
                json!({"op": "decide", "answers": 1, "allow": true}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "decide", "answers": 1, "allow": true}),
                json!({"op": "decide", "answers": 5, "allow": true}),
            ],
        ),
        (
            "end_session_only_its_own",
            vec![
                json!({"op": "grant", "device": "dev"}),
                json!({"op": "grant", "device": "other"}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": link}),
                json!({"op": "end_session", "device": "other"}),
                json!({"op": "end_session", "device": "dev"}),
                json!({"op": "decide", "answers": 2, "allow": true}),
            ],
        ),
        (
            "warnings",
            vec![
                json!({"op": "grant", "device": "dev"}),
                // The look-alike (`xn--`) warning is pinned in `links`
                // (punycode_valid, idn_*): the Kotlin port refuses those hosts.
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "http://127.1/"}),
                json!({"op": "decide", "answers": 1, "allow": false}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "http://192.168.1.1:8080/"}),
                json!({"op": "decide", "answers": 3, "allow": false}),
                json!({"op": "offer", "device": "dev", "name": "Laptop", "link": "http://[fe80::1]/"}),
            ],
        ),
    ];
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    scripts
        .into_iter()
        .map(|(name, steps)| {
            let mut abilities = Abilities::new(PairedStore::new(PathBuf::from(
                "/nonexistent/openplay-pickup-fixtures.json",
            )));
            let mut prompt = LinkPrompt::new();
            let opener = FakeUrlOpener::default();
            let mut ids: Vec<Option<LinkPromptId>> = Vec::new();
            let mut out = Vec::new();
            for step in steps {
                let op = step["op"].as_str().unwrap();
                let device = step["device"].as_str().unwrap_or("");
                let mut id = None;
                let result = match op {
                    "grant" => {
                        let pid = abilities
                            .request(device, "Device", Ability::Link, Scope::Session)
                            .unwrap()
                            .id();
                        abilities.decide(pid, true);
                        Value::Null
                    }
                    "stop" => json!(abilities.stop(device, Ability::Link)),
                    "offer" => {
                        let r = prompt.offer(
                            &abilities,
                            device,
                            step["name"].as_str().unwrap(),
                            step["link"].as_str().unwrap(),
                        );
                        match r {
                            Ok(o) => {
                                id = Some(o.id);
                                json!({"offer": {
                                    "text": o.text,
                                    "url": o.url,
                                    "look_alike_warning": o.look_alike_warning,
                                    "local_network_warning": o.local_network_warning,
                                }})
                            }
                            Err(OfferError::Busy) => json!({"error": "busy"}),
                            Err(OfferError::NotGranted) => json!({"error": "not_granted"}),
                            Err(OfferError::InvalidName) => json!({"error": "invalid_name"}),
                            Err(OfferError::InvalidLink(e)) => {
                                json!({"error": "invalid_link", "link_error": error_name(e)})
                            }
                        }
                    }
                    "decide" => {
                        let at = step["answers"].as_u64().unwrap() as usize;
                        let pid = ids[at].expect("answers an offer that made a prompt");
                        let allow = step["allow"].as_bool().unwrap();
                        let outcome = rt.block_on(prompt.decide(&abilities, &opener, pid, allow));
                        json!(match outcome {
                            LinkOutcome::Opened => "opened",
                            LinkOutcome::OpenFailed(_) => "open_failed",
                            LinkOutcome::Dismissed => "dismissed",
                            LinkOutcome::Stale => "stale",
                        })
                    }
                    "cancel" => {
                        let at = step["answers"].as_u64().unwrap() as usize;
                        json!(prompt.cancel(ids[at].expect("answers an offer")))
                    }
                    "end_session" => {
                        prompt.end_session(device);
                        Value::Null
                    }
                    other => panic!("unknown op {other}"),
                };
                ids.push(id);
                let mut step = step;
                step["result"] = result;
                step["pending"] = json!(prompt.is_pending());
                step["opened"] = json!(opener
                    .opened()
                    .iter()
                    .map(|u| u.as_str().to_string())
                    .collect::<Vec<_>>());
                out.push(step);
            }
            json!({"name": name, "steps": out})
        })
        .collect()
}

#[test]
fn pickup_fixtures() {
    let inputs = inputs();
    let mut names = std::collections::HashSet::new();
    for (name, _) in &inputs {
        assert!(names.insert(*name), "duplicate case name {name}");
    }
    let links: Vec<Value> = inputs
        .iter()
        .map(|(name, raw)| json!({"name": name, "input": raw, "expect": verdict(raw)}))
        .collect();
    write_or_compare(json!({
        "about": "Pick Up (crates/abilities/openplay-abilities/src/link.rs). `links`: validate_link(input) gives `ok` \
                  (the normalised url to open, the host as shown with its port, is_idn, is_local) or `error`. \
                  `prompts`: scripted runs of LinkPrompt with real grants of the `link` ability. Steps: grant (a session grant), \
                  stop, offer, decide (answers = index of the offer step), cancel, end_session. After each step: `result`, \
                  `pending`, and every url the opener was given so far.",
        "max_link_chars": MAX_LINK_CHARS,
        "links": links,
        "prompts": prompt_scripts(),
    }));
}
