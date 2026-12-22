//! Shared live-caption vectors in `fixtures/captions/`, which the Kotlin port
//! (`android/core-captions`, #194) must also pass (see `fixtures/README.md`).
//!
//! Captions have no wire format (they never leave the device), so these pin
//! rules, not bytes: what `sanitise_caption` shows, what `Committer` treats as
//! new, and how `AudioQueue` and `is_silent` behave. Each test builds its file
//! from what the Rust code does now and fails if the saved one differs.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-captions --test fixtures`
//! writes the files instead.
//!
//! Every text below is made up for the test; none is a real caption.

use openplay_captions::{is_silent, sanitise_caption, AudioQueue, CaptionLimits, Committer};
use serde_json::{json, Value};
use std::path::PathBuf;

const REGENERATE: &str =
    "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-captions --test fixtures";

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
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
            panic!("cannot read fixtures/{name} ({e}). Write it with: {REGENERATE}")
        });
    let (s, f) = (&saved["cases"], &fresh["cases"]);
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    if let Some(i) = (0..len(s).max(len(f))).find(|&i| s.get(i) != f.get(i)) {
        panic!(
            "fixtures/{name} case {i} no longer matches the Rust code.\n  saved: {}\n  now:   {}\n\
             If intended, regenerate with\n  {REGENERATE}\nand change the Kotlin port to match.",
            s.get(i).unwrap_or(&Value::Null),
            f.get(i).unwrap_or(&Value::Null)
        );
    }
    assert!(
        saved == fresh,
        "fixtures/{name} differs outside \"cases\"; regenerate with {REGENERATE}"
    );
}

fn lim(max_line_chars: usize, max_lines: usize) -> CaptionLimits {
    CaptionLimits {
        max_line_chars,
        max_lines,
    }
}

#[test]
fn fixtures_text() {
    // Every code point Rust's `char::is_whitespace` accepts (Unicode
    // White_Space), so a port cannot use a narrower rule (Java's
    // `Character.isWhitespace` leaves out U+00A0, U+2007, U+202F and U+0085).
    let white: String = (0u32..=0x3000)
        .filter_map(char::from_u32)
        .filter(|c| c.is_whitespace())
        .collect();
    let long_word = "x".repeat(25);
    let huge = "word ".repeat(2_000);
    let inputs: Vec<(String, CaptionLimits)> = vec![
        ("hello world".into(), CaptionLimits::default()),
        ("".into(), CaptionLimits::default()),
        ("   \n\t ".into(), CaptionLimits::default()),
        (
            "he\u{202E}llo\u{200B} wor\u{0007}ld\u{FEFF}\u{2066}!".into(),
            lim(40, 2),
        ),
        ("a\n\nb\tc\u{2028}d\u{2029}e".into(), lim(40, 2)),
        (format!("a{white}b"), lim(40, 2)),
        (
            "one\u{00A0}two\u{2007}three\u{202F}four\u{0085}five".into(),
            lim(40, 2),
        ),
        ("\u{202E}\u{200B}  \n".into(), lim(10, 2)),
        (long_word.clone(), lim(10, 5)),
        ("aaa bbb ccc ddd".into(), lim(7, 5)),
        ("one two three four five six".into(), lim(8, 2)),
        ("one two three four five six".into(), lim(8, 1)),
        ("abc".into(), lim(0, 0)),
        // Astral characters count as one each, not two UTF-16 units.
        (
            "\u{1F600}\u{1F600}\u{1F600}\u{1F600} \u{1D11E}x".into(),
            lim(4, 3),
        ),
        (
            "caf\u{00E9} na\u{0131}ve \u{0130}stanbul \u{03A3}\u{03A3}".into(),
            lim(42, 2),
        ),
        // Combining marks stay; tag characters and variation selectors go if hidden.
        (
            "e\u{0301}t\u{0065}\u{0301} \u{E0041}x\u{FE0F}".into(),
            lim(42, 2),
        ),
        (
            "\u{061C}rtl\u{200F} \u{200E}ltr \u{2067}\u{2069}".into(),
            lim(42, 2),
        ),
        ("\u{00AD}soft\u{034F}hy \u{180E}mongol".into(), lim(42, 2)),
        ("\u{0000}nul \u{001B}[31mred\u{009B}".into(), lim(42, 2)),
        // The work bound keeps only the newest part of a huge input.
        (huge, CaptionLimits::default()),
        (format!("start {} end", "y".repeat(400)), lim(20, 2)),
    ];
    let cases: Vec<Value> = inputs
        .iter()
        .map(|(raw, l)| {
            let out = sanitise_caption(raw, *l).map(|t| t.lines().to_vec());
            json!({
                "raw": raw,
                "max_line_chars": l.max_line_chars,
                "max_lines": l.max_lines,
                "lines": out,
            })
        })
        .collect();
    let d = CaptionLimits::default();
    check_fixture(
        "captions/text.json",
        json!({
            "defaults": {"max_line_chars": d.max_line_chars, "max_lines": d.max_lines},
            "cases": cases,
        }),
    );
}

#[test]
fn fixtures_commit() {
    // Each script runs on a fresh Committer; `null` means reset().
    let scripts: Vec<Vec<Option<&str>>> = vec![
        vec![Some("ask not what")],
        vec![
            Some("ask not what your country"),
            Some("What your country can do for you"),
            Some("do for you ask what"),
        ],
        vec![
            Some("so, my fellow Americans"),
            Some("My fellow americans: ask not"),
        ],
        vec![Some("Thank you."), Some("Thank you."), Some("thank you")],
        vec![Some("we will go to the"), Some("the park today")],
        vec![Some("we will go to the park"), Some("park")],
        vec![Some("one two three"), Some("four five six")],
        vec![Some("thank you"), None, Some("thank you")],
        vec![Some(""), Some("   "), Some("a b"), Some("")],
        vec![Some("a  b\tc"), Some("B C d")],
        // Case folding and what counts as a letter or digit.
        vec![
            Some("\u{03A3}OFIA x2 \u{00BD}"),
            Some("\u{03C3}ofia X2 \u{00BD} more"),
        ],
        vec![
            Some("\u{0130}stanbul \u{2167} next"),
            Some("i\u{0307}stanbul \u{2167} next go"),
        ],
        vec![
            Some("\u{0915}\u{093F} word"),
            Some("\u{0915}\u{093F} word new"),
        ],
        vec![Some("!!! ... ---"), Some("??? new")],
        vec![
            Some("\u{1F600} smile now"),
            Some("smile now \u{1F600} later"),
        ],
        // The tail is 40 words: an overlap older than that is not matched.
        vec![
            Some("alpha beta"),
            Some("w1 w2 w3 w4 w5 w6 w7 w8 w9 w10 w11 w12 w13 w14 w15 w16 w17 w18 w19 w20"),
            Some("v1 v2 v3 v4 v5 v6 v7 v8 v9 v10 v11 v12 v13 v14 v15 v16 v17 v18 v19 v20"),
            Some("alpha beta"),
            Some("v19 v20"),
        ],
    ];
    let cases: Vec<Value> = scripts
        .iter()
        .map(|script| {
            let mut c = Committer::new();
            let steps: Vec<Value> = script
                .iter()
                .map(|step| match step {
                    Some(text) => json!({"commit": text, "new": c.commit(text)}),
                    None => {
                        c.reset();
                        json!({"reset": true})
                    }
                })
                .collect();
            json!({ "steps": steps })
        })
        .collect();
    check_fixture(
        "captions/commit.json",
        json!({ "tail_words": 40, "min_overlap": 2, "cases": cases }),
    );
}

#[test]
fn fixtures_queue() {
    // Samples are whole numbers so they are exact in JSON and on the JVM.
    fn ramp(from: i64, n: i64) -> Vec<f32> {
        (from..from + n).map(|i| i as f32).collect()
    }
    enum Op {
        Push(i64, i64),
        Pop(usize),
        Drop(usize),
    }
    let scripts: Vec<(usize, Vec<Op>)> = vec![
        (10, vec![Op::Push(0, 8), Op::Push(8, 6), Op::Pop(100)]),
        (5, vec![Op::Push(0, 12), Op::Pop(5)]),
        (10, vec![Op::Push(0, 6), Op::Pop(2), Op::Pop(2), Op::Pop(0)]),
        (10, vec![Op::Push(0, 6), Op::Drop(4), Op::Pop(10)]),
        (10, vec![Op::Push(0, 3), Op::Drop(9), Op::Pop(10)]),
        (0, vec![Op::Push(0, 3), Op::Pop(3)]),
        (
            7,
            vec![
                Op::Push(0, 3),
                Op::Push(3, 3),
                Op::Push(6, 3),
                Op::Pop(4),
                Op::Push(9, 0),
                Op::Push(9, 7),
                Op::Pop(7),
            ],
        ),
    ];
    let cases: Vec<Value> = scripts
        .into_iter()
        .map(|(capacity, ops)| {
            let mut q = AudioQueue::new(capacity);
            let steps: Vec<Value> = ops
                .iter()
                .map(|op| {
                    let mut step = match *op {
                        Op::Push(from, n) => {
                            q.push(&ramp(from, n));
                            json!({"push": ramp(from, n)})
                        }
                        Op::Pop(n) => json!({"pop": n, "got": q.pop(n)}),
                        Op::Drop(n) => {
                            q.drop_oldest(n);
                            json!({"drop_oldest": n})
                        }
                    };
                    let s = q.stats();
                    step["len"] = json!(q.len());
                    step["pushed"] = json!(s.pushed);
                    step["dropped"] = json!(s.dropped);
                    step["popped"] = json!(s.popped);
                    step
                })
                .collect();
            json!({"capacity": capacity, "steps": steps})
        })
        .collect();
    // The energy gate. Values are exact binary fractions.
    let mut one_click = vec![0.0f32; 1000];
    one_click[0] = 0.125;
    let gates: Vec<(Vec<f32>, f32)> = vec![
        (vec![], 0.01),
        (vec![0.0; 160], 0.01),
        (vec![0.5; 160], 0.01),
        (one_click, 0.01),
        (vec![0.25, -0.25, 0.25, -0.25], 0.25),
        (vec![0.25, -0.25, 0.25, -0.25], 0.2500001),
        (vec![0.00390625; 64], 0.005),
        (vec![0.0078125; 64], 0.005),
    ];
    let silent: Vec<Value> = gates
        .iter()
        .map(|(pcm, t)| json!({"pcm": pcm, "threshold": t, "silent": is_silent(pcm, *t)}))
        .collect();
    check_fixture(
        "captions/queue.json",
        json!({"cases": cases, "is_silent": silent}),
    );
}
