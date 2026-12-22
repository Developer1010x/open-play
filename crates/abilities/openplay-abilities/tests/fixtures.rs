//! Shared vectors in `fixtures/abilities/`, which the Kotlin port
//! (`android/core-abilities`) must also pass (see `fixtures/README.md`).
//!
//! The test builds the file from what `Ability` and `Abilities` do now and
//! compares it with the saved one, so a change to the grant or prompt rules
//! without new fixtures fails here, and the new fixtures then fail the Kotlin
//! test until the port matches. `OPENPLAY_WRITE_FIXTURES=1 cargo test -p
//! openplay-abilities fixtures` writes the file instead.

use std::path::PathBuf;

use openplay_abilities::{
    Abilities, Ability, ConsentPrompt, Outcome, PromptId, RequestError, Scope,
};
use openplay_crypto::pairing::PairedStore;
use serde_json::{json, Value};

mod common;
use common::{LAPTOP, PHONE};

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
    assert!(
        saved == fresh,
        "fixtures/{name} no longer matches what the Rust code does.\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         then change the Kotlin port (android/core-abilities) to match.\n\
         now: {}",
        serde_json::to_string_pretty(&fresh).unwrap()
    );
}

fn wire<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value).unwrap() {
        Value::String(s) => s,
        other => panic!("not a string: {other}"),
    }
}

fn ability_named(name: &str) -> Ability {
    serde_json::from_value(json!(name)).unwrap()
}

fn scope_named(name: &str) -> Scope {
    serde_json::from_value(json!(name)).unwrap()
}

// ── Ability names, "always" and prompt text ──────────────────────────────────

#[test]
fn ability_fixtures() {
    let abilities: Vec<Value> = Ability::ALL
        .iter()
        .map(|a| {
            json!({
                "wire": wire(a),
                "allows_always": a.allows_always(),
                "prompt_text": a.prompt_text(),
            })
        })
        .collect();
    let scopes: Vec<String> = [Scope::Session, Scope::Always].iter().map(wire).collect();
    // Names that are not an ability: a peer one release ahead, or a typo.
    let not_abilities: Vec<Value> = [
        "keyboard",
        "Cast",
        "remoteView",
        "remote-view",
        "",
        "files ",
    ]
    .iter()
    .map(|name| {
        assert!(serde_json::from_value::<Ability>(json!(name)).is_err());
        json!(name)
    })
    .collect();
    // The sentence on the prompt, for every ability, and for names that show
    // it is taken as given (no trimming, no rewriting).
    let mut prompt_text = Vec::new();
    for name in ["Laptop", "Bhavana's laptop", "  spaced  ", "日本語の電話"] {
        for ability in Ability::ALL {
            let mut a = Abilities::new(PairedStore::new(PathBuf::new()));
            let text = a
                .request(LAPTOP, name, ability, Scope::Session)
                .unwrap()
                .text();
            prompt_text
                .push(json!({"display_name": name, "ability": wire(&ability), "text": text}));
        }
    }
    check_fixture(
        "abilities/abilities.json",
        json!({
            "abilities": abilities,
            "default_scope": wire(&Scope::default()),
            "scopes": scopes,
            "not_abilities": not_abilities,
            "prompt_text": prompt_text,
        }),
    );
}

// ── The grant and prompt decision table ──────────────────────────────────────

/// One step of a scenario, as written in the fixture. The Kotlin test reads
/// the same `do` and must get the same `expect`, `prompt` and `grants`.
struct Runner {
    /// Kept so the directory outlives the store.
    _dir: tempfile::TempDir,
    paired: PairedStore,
    abilities: Abilities,
    /// The prompt each step opened, by step index, so a later step can answer it.
    prompts: Vec<Option<PromptId>>,
}

impl Runner {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paired = PairedStore::new(dir.path().join("paired.json"));
        let abilities = Abilities::new(paired.clone());
        Self {
            _dir: dir,
            paired,
            abilities,
            prompts: Vec::new(),
        }
    }

    fn run(&mut self, step: &Value) -> Value {
        let s = |k: &str| step[k].as_str().unwrap_or_else(|| panic!("{k} in {step}"));
        let mut opened = None;
        let expect = match s("do") {
            "request" => {
                match self.abilities.request(
                    s("device"),
                    s("name"),
                    ability_named(s("ability")),
                    scope_named(s("scope")),
                ) {
                    Ok(p) => {
                        opened = Some(p.id());
                        json!("prompt")
                    }
                    Err(RequestError::Busy) => json!("busy"),
                    Err(RequestError::Invalid(e)) => json!(format!("invalid: {e}")),
                    Err(RequestError::AlwaysNotOffered(a)) => {
                        assert_eq!(wire(&a), s("ability"));
                        json!("always_not_offered")
                    }
                    Err(RequestError::NotRemembered) => json!("not_remembered"),
                    Err(RequestError::AlreadyGranted) => json!("already_granted"),
                }
            }
            "decide" => {
                let index = step["prompt_of_step"].as_u64().unwrap() as usize;
                let id = self.prompts[index].expect("that step opened no prompt");
                match self.abilities.decide(id, step["allow"].as_bool().unwrap()) {
                    Outcome::Granted(g) => json!(format!("granted: {}", wire(&g.scope))),
                    Outcome::Denied { device_id, ability } => {
                        json!(format!("denied: {device_id} {}", wire(&ability)))
                    }
                    Outcome::Stale => json!("stale"),
                }
            }
            "withdraw" => json!(self.abilities.withdraw(s("device"))),
            "stop" => json!(self
                .abilities
                .stop(s("device"), ability_named(s("ability")))),
            "end_session" => {
                self.abilities.end_session(s("device"));
                Value::Null
            }
            "forget_device" => {
                self.abilities.forget_device(s("device"));
                Value::Null
            }
            "remember" => {
                self.paired.remember(s("device"), "secret").unwrap();
                Value::Null
            }
            "unremember" => {
                self.paired.forget(s("device")).unwrap();
                Value::Null
            }
            "is_granted" => json!(self
                .abilities
                .is_granted(s("device"), ability_named(s("ability")))),
            other => panic!("unknown step {other}"),
        };
        self.prompts.push(opened);
        let mut out = step.clone();
        out["expect"] = expect;
        out["prompt"] = self.abilities.prompt().map_or(Value::Null, prompt_json);
        out["grants"] = self
            .abilities
            .grants()
            .map(|g| json!([g.device_id, wire(&g.ability), wire(&g.scope)]))
            .collect();
        out
    }
}

fn prompt_json(p: &ConsentPrompt) -> Value {
    json!({
        "device": p.device_id(),
        "name": p.display_name(),
        "ability": wire(&p.ability()),
        "scope": wire(&p.scope()),
        "text": p.text(),
    })
}

fn req(device: &str, name: &str, ability: &str, scope: &str) -> Value {
    json!({"do": "request", "device": device, "name": name, "ability": ability, "scope": scope})
}
fn decide(step: usize, allow: bool) -> Value {
    json!({"do": "decide", "prompt_of_step": step, "allow": allow})
}
fn on(what: &str, device: &str) -> Value {
    json!({"do": what, "device": device})
}
fn on_ability(what: &str, device: &str, ability: &str) -> Value {
    json!({"do": what, "device": device, "ability": ability})
}

fn scenarios() -> Vec<(&'static str, Vec<Value>)> {
    let mut list = vec![
        (
            "request_prompts_and_grants_nothing_then_deny",
            vec![
                req(LAPTOP, "Bhavana's laptop", "input", "session"),
                on_ability("is_granted", LAPTOP, "input"),
                decide(0, false),
                on_ability("is_granted", LAPTOP, "input"),
                decide(0, true),
            ],
        ),
        (
            "allow_grants_one_ability_for_the_session",
            vec![
                req(LAPTOP, "Laptop", "clipboard", "session"),
                decide(0, true),
                on_ability("is_granted", LAPTOP, "clipboard"),
                on_ability("is_granted", LAPTOP, "files"),
                on_ability("is_granted", PHONE, "clipboard"),
                decide(0, true),
            ],
        ),
        (
            "second_request_while_open_is_busy",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                req(PHONE, "Phone", "clipboard", "session"),
                req(LAPTOP, "Renamed", "clipboard", "session"),
                req(LAPTOP, "Laptop", "input", "session"),
                decide(0, false),
                req(PHONE, "Phone", "clipboard", "session"),
            ],
        ),
        (
            "an_answer_for_another_prompt_is_stale",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                decide(0, false),
                req(PHONE, "Phone", "input", "session"),
                decide(0, true),
                on_ability("is_granted", PHONE, "input"),
                decide(2, true),
            ],
        ),
        (
            "withdraw_and_end_session_free_only_the_askers_prompt",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                on("withdraw", PHONE),
                on("end_session", PHONE),
                on("withdraw", LAPTOP),
                decide(0, true),
                on("withdraw", LAPTOP),
                req(PHONE, "Phone", "input", "session"),
                on("end_session", LAPTOP),
                on("end_session", PHONE),
                req(LAPTOP, "Laptop", "files", "session"),
                on("forget_device", LAPTOP),
            ],
        ),
        (
            "end_session_clears_only_that_devices_session_grants",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                decide(0, true),
                req(PHONE, "Phone", "input", "session"),
                decide(2, true),
                on("end_session", LAPTOP),
            ],
        ),
        (
            "stop_revokes_once",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                decide(0, true),
                req(LAPTOP, "Laptop", "clipboard", "session"),
                decide(2, true),
                on_ability("stop", PHONE, "input"),
                on_ability("stop", LAPTOP, "input"),
                on_ability("stop", LAPTOP, "input"),
                on_ability("stop", LAPTOP, "clipboard"),
                on_ability("stop", LAPTOP, "notices"),
            ],
        ),
        (
            "stop_while_prompt_is_open_leaves_the_prompt",
            vec![
                req(LAPTOP, "Laptop", "files", "session"),
                on_ability("stop", LAPTOP, "files"),
                decide(0, true),
            ],
        ),
        (
            "always_needs_a_remembered_device_and_survives_the_session",
            vec![
                req(LAPTOP, "Laptop", "link", "always"),
                on("remember", LAPTOP),
                req(LAPTOP, "Laptop", "link", "always"),
                decide(2, true),
                on("end_session", LAPTOP),
                on_ability("is_granted", LAPTOP, "link"),
                on_ability("stop", LAPTOP, "link"),
                req(LAPTOP, "Laptop", "files", "always"),
                decide(7, true),
                req(LAPTOP, "Laptop", "link", "session"),
                decide(9, true),
                on("forget_device", LAPTOP),
            ],
        ),
        (
            "always_falls_back_to_session_if_forgotten_mid_prompt",
            vec![
                on("remember", LAPTOP),
                req(LAPTOP, "Laptop", "files", "always"),
                on("unremember", LAPTOP),
                decide(1, true),
                on("end_session", LAPTOP),
            ],
        ),
        (
            "remembered_device_asking_for_the_session_gets_the_session",
            vec![
                on("remember", LAPTOP),
                req(LAPTOP, "Laptop", "files", "session"),
                decide(1, true),
                on("end_session", LAPTOP),
            ],
        ),
        (
            "already_granted_shows_no_prompt_even_when_busy",
            vec![
                req(LAPTOP, "Laptop", "notices", "session"),
                decide(0, true),
                req(LAPTOP, "Laptop", "notices", "session"),
                req(PHONE, "Phone", "cast", "session"),
                req(LAPTOP, "Laptop", "notices", "session"),
            ],
        ),
        (
            "refusals_are_checked_before_busy",
            vec![
                req(LAPTOP, "Laptop", "input", "session"),
                req(PHONE, "", "cast", "session"),
                req(PHONE, "Phone", "input", "always"),
                req(PHONE, "Phone", "files", "always"),
                on("remember", PHONE),
                req(PHONE, "Phone", "files", "always"),
            ],
        ),
        (
            "invalid_device_id_is_checked_after_the_name",
            vec![
                req("", "Laptop", "cast", "session"),
                req("", "", "cast", "session"),
                req("line\nbreak", "Laptop", "cast", "session"),
                req(LAPTOP, "Laptop", "cast", "session"),
            ],
        ),
    ];

    // Names the receiver would refuse get no prompt.
    let long_name = "n".repeat(65);
    let longest = "n".repeat(64);
    let mut names = Vec::new();
    for bad in [
        "",
        "   ",
        "Evil\u{202E}pot",
        "line\nbreak",
        "zero\u{200B}width",
        long_name.as_str(),
        longest.as_str(),
    ] {
        names.push(req(LAPTOP, bad, "cast", "session"));
        names.push(on("withdraw", LAPTOP));
    }
    list.push(("names_the_receiver_would_refuse", names));

    // "Always" for every ability, for a remembered device and not.
    let mut always = vec![];
    for ability in Ability::ALL {
        always.push(req(PHONE, "Phone", &wire(&ability), "always"));
        always.push(on("withdraw", PHONE));
    }
    always.push(on("remember", PHONE));
    for ability in Ability::ALL {
        let at = always.len();
        always.push(req(PHONE, "Phone", &wire(&ability), "always"));
        if ability.allows_always() {
            always.push(decide(at, true));
        }
    }
    always.push(on("end_session", PHONE));
    list.push(("always_for_every_ability", always));

    list
}

#[test]
fn grant_fixtures() {
    let cases: Vec<Value> = scenarios()
        .into_iter()
        .map(|(name, steps)| {
            let mut runner = Runner::new();
            let steps: Vec<Value> = steps.iter().map(|step| runner.run(step)).collect();
            json!({"name": name, "steps": steps})
        })
        .collect();
    check_fixture(
        "abilities/grants.json",
        json!({
            "devices": {"laptop": LAPTOP, "phone": PHONE},
            "cases": cases,
        }),
    );
}
