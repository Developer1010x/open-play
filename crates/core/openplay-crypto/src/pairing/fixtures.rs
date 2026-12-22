//! Shared pairing vectors in `fixtures/crypto/`, which the Kotlin port must
//! also pass (see `fixtures/README.md`).
//!
//! The SPAKE2 randomness is a seeded `StdRng` passed through the private
//! `CodeExchange::start_with_rng`; production always uses `OsRng`. Each test
//! builds its file from what the code does now and compares it with the saved
//! one, so a change to `pairing.rs` without new fixtures fails here.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-crypto fixtures` writes
//! the files instead.

use super::*;
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{json, Value};

// ── Writing and comparing ──────────────────────────────────────────────────────

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = format!(
        "OPENPLAY_WRITE_FIXTURES=1 cargo test -p {} fixtures",
        env!("CARGO_PKG_NAME")
    );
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
    let detail = match (0..).find(|&i| saved_cases.get(i) != fresh_cases.get(i)) {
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

// ── Inputs ────────────────────────────────────────────────────────────────────

const SENDER_SEED: u64 = 1;
const RECEIVER_SEED: u64 = 2;

/// A real-looking fingerprint, in the form `certificate_fingerprint` gives.
fn fingerprint() -> String {
    crate::certificate_fingerprint(b"openplay fixture certificate")
}

fn other_fingerprint() -> String {
    crate::certificate_fingerprint(b"a relay's own certificate")
}

/// The 64 bytes the exchange draws from `seed`, reduced mod the Ed25519 group
/// order (little-endian) to make the SPAKE2 scalar.
fn rng_bytes(seed: u64) -> String {
    let mut bytes = [0u8; 64];
    StdRng::seed_from_u64(seed).fill_bytes(&mut bytes);
    to_hex(&bytes)
}

fn seeded_hex(seed: u64) -> String {
    let mut bytes = [0u8; 32];
    StdRng::seed_from_u64(seed).fill_bytes(&mut bytes);
    to_hex(&bytes)
}

fn side_input(side: Side, code: &str, fp: &str, seed: u64) -> Value {
    json!({
        "code": code,
        "fingerprint_given": fp,
        "seed": seed,
        "rng_bytes": rng_bytes(seed),
        "spake2_role": match side { Side::Sender => "A (start_a)", Side::Receiver => "B (start_b)" },
    })
}

// ── code_exchange.json ────────────────────────────────────────────────────────

struct Exchange {
    case: Value,
    receiver_accepts: bool,
    sender_accepts: bool,
}

/// One whole code exchange, as `gate.rs` and `handshake.rs` run it.
fn exchange(name: &str, codes: (&str, &str), fingerprints: (&str, &str)) -> Exchange {
    let (sender_code, receiver_code) = codes;
    let (sender_fp, receiver_fp) = fingerprints;
    let (sender, sender_message) = CodeExchange::start_with_rng(
        Side::Sender,
        sender_code,
        sender_fp,
        StdRng::seed_from_u64(SENDER_SEED),
    );
    let (receiver, receiver_message) = CodeExchange::start_with_rng(
        Side::Receiver,
        receiver_code,
        receiver_fp,
        StdRng::seed_from_u64(RECEIVER_SEED),
    );
    let sender_key = sender.finish(&receiver_message).unwrap();
    let receiver_key = receiver.finish(&sender_message).unwrap();
    let pin_proof = sender_key.proof(Side::Sender);
    let confirm = receiver_key.proof(Side::Receiver);
    let receiver_accepts = receiver_key.verify(Side::Sender, &pin_proof);
    let sender_accepts = sender_key.verify(Side::Receiver, &confirm);
    let mut case = json!({
        "name": name,
        "sender": side_input(Side::Sender, sender_code, sender_fp, SENDER_SEED),
        "receiver": side_input(Side::Receiver, receiver_code, receiver_fp, RECEIVER_SEED),
        "sender_identity": "openplay-sender",
        "receiver_identity_seen_by_sender": format!("openplay-receiver:{}", normalise(sender_fp)),
        "receiver_identity_seen_by_receiver": format!("openplay-receiver:{}", normalise(receiver_fp)),
        "receiver_pub_ecdh": receiver_message,
        "sender_pub_ecdh": sender_message,
        "sender_key": to_hex(&sender_key.key),
        "receiver_key": to_hex(&receiver_key.key),
        "pin_proof": pin_proof,
        "receiver_accepts_pin_proof": receiver_accepts,
        "confirm": confirm,
        "sender_accepts_confirm": sender_accepts,
    });
    if receiver_accepts {
        assert_eq!(
            sender_key.remembered_secret(),
            receiver_key.remembered_secret()
        );
        case["remembered_secret"] = json!(sender_key.remembered_secret());
        case["proof_checks"] = proof_checks(&receiver_key, &sender_key, &pin_proof);
    }
    Exchange {
        case,
        receiver_accepts,
        sender_accepts,
    }
}

/// How `SessionKey::verify` reads proofs that are not the one it expects.
fn proof_checks(receiver_key: &SessionKey, sender_key: &SessionKey, pin_proof: &str) -> Value {
    let check = |what: &str, by: &SessionKey, side: Side, proof: &str| {
        json!({
            "what": what,
            "verifier": if std::ptr::eq(by, receiver_key) { "receiver" } else { "sender" },
            "claimed_side": match side { Side::Sender => "sender", Side::Receiver => "receiver" },
            "proof": proof,
            "accepted": by.verify(side, proof),
        })
    };
    let mut flipped = from_hex(pin_proof).unwrap();
    flipped[0] ^= 1;
    json!([
        check("the pin_proof", receiver_key, Side::Sender, pin_proof),
        check(
            "pin_proof in upper case",
            receiver_key,
            Side::Sender,
            &pin_proof.to_uppercase()
        ),
        check(
            "pin_proof reflected back to the sender as a confirm",
            sender_key,
            Side::Receiver,
            pin_proof
        ),
        check(
            "pin_proof with one bit flipped",
            receiver_key,
            Side::Sender,
            &to_hex(&flipped)
        ),
        check(
            "pin_proof missing its last byte",
            receiver_key,
            Side::Sender,
            &pin_proof[..pin_proof.len() - 2]
        ),
        check(
            "pin_proof with an odd length",
            receiver_key,
            Side::Sender,
            &pin_proof[..pin_proof.len() - 1]
        ),
        check(
            "pin_proof with a non-hex character",
            receiver_key,
            Side::Sender,
            &format!("g{}", &pin_proof[1..])
        ),
        check("empty proof", receiver_key, Side::Sender, ""),
    ])
}

/// Peer messages `CodeExchange::finish` must refuse (the receiver then answers `wrong_code`).
fn malformed_peer_messages(sender_message: &str, receiver_message: &str) -> Value {
    let cases = [
        ("empty", String::new()),
        ("not hex", "zz".repeat(33)),
        ("odd length", receiver_message[1..].to_string()),
        (
            "one byte short",
            receiver_message[..receiver_message.len() - 2].to_string(),
        ),
        ("one byte long", format!("{receiver_message}00")),
        (
            "the sender's own message reflected (side byte 0x41)",
            sender_message.to_string(),
        ),
    ];
    let checked: Vec<Value> = cases
        .into_iter()
        .map(|(what, peer)| {
            let (sender, _) = CodeExchange::start_with_rng(
                Side::Sender,
                "123456",
                &fingerprint(),
                StdRng::seed_from_u64(SENDER_SEED),
            );
            let refused = sender.finish(&peer).is_err();
            assert!(
                refused,
                "finish() accepted a malformed peer message: {what}"
            );
            json!({ "what": what, "receiver_pub_ecdh": peer, "finish_refuses": refused })
        })
        .collect();
    json!(checked)
}

#[test]
fn pairing_code_exchange_fixtures() {
    let fp = fingerprint();
    let bare = normalise(&fp);
    let right = exchange("right_code", ("123456", "123456"), (&fp, &bare));
    let zero = exchange("code_with_leading_zeros", ("000042", "000042"), (&fp, &fp));
    let wrong = exchange("wrong_code", ("123456", "654321"), (&fp, &fp));
    let relay = exchange(
        "right_code_over_a_relays_certificate",
        ("123456", "123456"),
        (&other_fingerprint(), &fp),
    );
    // The point of the exchange: only the right code over the right certificate passes.
    assert!(right.receiver_accepts && right.sender_accepts);
    assert!(zero.receiver_accepts && zero.sender_accepts);
    assert!(!wrong.receiver_accepts && !wrong.sender_accepts);
    assert!(!relay.receiver_accepts && !relay.sender_accepts);

    let malformed = malformed_peer_messages(
        right.case["sender_pub_ecdh"].as_str().unwrap(),
        right.case["receiver_pub_ecdh"].as_str().unwrap(),
    );
    check_fixture(
        "crypto/code_exchange.json",
        json!({
            "about": "SPAKE2 (Ed25519 group) code exchange from pairing.rs, with fixed randomness. \
                      Receiver sends pairing_challenge{receiver_pub_ecdh}; sender answers \
                      pairing_response{sender_pub_ecdh, pin_proof}; receiver answers \
                      pairing_confirm{confirm} only if the pin_proof verifies, else \
                      session_reject{wrong_code}. Keys and proofs are lower-case hex.",
            "code_digits": CODE_DIGITS,
            "cases": [right.case, zero.case, wrong.case, relay.case],
            "malformed_peer_messages": malformed,
        }),
    );
}

// ── remembered.json ───────────────────────────────────────────────────────────

#[test]
fn pairing_remembered_device_fixtures() {
    let fp = fingerprint();
    let (sender, _) = CodeExchange::start_with_rng(
        Side::Sender,
        "123456",
        &fp,
        StdRng::seed_from_u64(SENDER_SEED),
    );
    let (_, receiver_message) = CodeExchange::start_with_rng(
        Side::Receiver,
        "123456",
        &fp,
        StdRng::seed_from_u64(RECEIVER_SEED),
    );
    let secret = sender
        .finish(&receiver_message)
        .unwrap()
        .remembered_secret();
    let receiver_nonce = seeded_hex(3);
    let sender_nonce = seeded_hex(4);

    let sender_proof = auth_proof(&secret, Side::Sender, &receiver_nonce, &sender_nonce, &fp);
    let receiver_proof = auth_proof(&secret, Side::Receiver, &receiver_nonce, &sender_nonce, &fp);
    let check = |what: &str,
                 secret: &str,
                 side: Side,
                 nonces: (&str, &str),
                 fp: &str,
                 proof: &str| {
        json!({
            "what": what,
            "secret": secret,
            "claimed_side": match side { Side::Sender => "sender", Side::Receiver => "receiver" },
            "receiver_nonce": nonces.0,
            "sender_nonce": nonces.1,
            "fingerprint": fp,
            "proof": proof,
            "accepted": verify_auth_proof(secret, side, nonces.0, nonces.1, fp, proof),
        })
    };
    let nonces = (receiver_nonce.as_str(), sender_nonce.as_str());
    let swapped = (sender_nonce.as_str(), receiver_nonce.as_str());
    let checks = json!([
        check(
            "the sender's proof",
            &secret,
            Side::Sender,
            nonces,
            &fp,
            &sender_proof
        ),
        check(
            "the receiver's proof",
            &secret,
            Side::Receiver,
            nonces,
            &fp,
            &receiver_proof
        ),
        check(
            "fingerprint without colons, lower case",
            &secret,
            Side::Sender,
            nonces,
            &normalise(&fp),
            &sender_proof
        ),
        check(
            "proof in upper case",
            &secret,
            Side::Sender,
            nonces,
            &fp,
            &sender_proof.to_uppercase()
        ),
        check(
            "the sender's proof sent back as the receiver's",
            &secret,
            Side::Receiver,
            nonces,
            &fp,
            &sender_proof
        ),
        check(
            "nonces swapped",
            &secret,
            Side::Sender,
            swapped,
            &fp,
            &sender_proof
        ),
        check(
            "a fresh receiver nonce (replay)",
            &secret,
            Side::Sender,
            (&seeded_hex(5), &sender_nonce),
            &fp,
            &sender_proof
        ),
        check(
            "another certificate",
            &secret,
            Side::Sender,
            nonces,
            &other_fingerprint(),
            &sender_proof
        ),
        check(
            "another secret",
            &seeded_hex(6),
            Side::Sender,
            nonces,
            &fp,
            &sender_proof
        ),
        check(
            "secret in upper case (it is HMAC key bytes, not hex-decoded)",
            &secret.to_uppercase(),
            Side::Sender,
            nonces,
            &fp,
            &sender_proof
        ),
    ]);
    for (i, accepted) in [
        true, true, true, true, false, false, false, false, false, false,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            checks[i]["accepted"],
            json!(accepted),
            "{}",
            checks[i]["what"]
        );
    }

    let install_id = "fixture-install-id";
    let sender_ids = json!([
        { "install_id": install_id, "fingerprint": fp, "sender_id": sender_id_for(install_id, &fp) },
        { "install_id": install_id, "fingerprint": normalise(&fp), "sender_id": sender_id_for(install_id, &normalise(&fp)) },
        { "install_id": install_id, "fingerprint": other_fingerprint(), "sender_id": sender_id_for(install_id, &other_fingerprint()) },
    ]);
    let normalised: Vec<Value> = [
        fp.as_str(),
        "AB:CD:EF",
        "abcdef",
        "ab cd-ef",
        "AbCdEf:",
        "xyz:12",
    ]
    .into_iter()
    .map(|given| json!({ "given": given, "normalised": normalise(given) }))
    .collect();

    check_fixture(
        "crypto/remembered.json",
        json!({
            "about": "A remembered device skips the code, never Allow. Receiver sends \
                      auth_challenge{nonce: receiver_nonce}; sender answers \
                      auth_response{nonce: sender_nonce, proof: sender_proof}; receiver \
                      answers auth_confirm{proof: receiver_proof}. The secret is the \
                      remembered_secret of code_exchange.json's right_code case.",
            "secret": secret,
            "receiver_nonce": receiver_nonce,
            "sender_nonce": sender_nonce,
            "fingerprint": fp,
            "sender_proof": sender_proof,
            "receiver_proof": receiver_proof,
            "cases": checks,
            "sender_ids": sender_ids,
            "fingerprint_normalisation": normalised,
        }),
    );
}
