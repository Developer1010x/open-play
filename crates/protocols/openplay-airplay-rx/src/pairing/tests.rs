//! Pairing against UxPlay's own C (`tools/uxplay-ref`) and an independent
//! client. Tests that need the C return early, saying so, where OpenSSL's
//! headers were not found when it was built.

use ed25519_dalek::SigningKey;
use num_bigint::BigUint;
use num_traits::One;
use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};

use super::pin::{client_open_step3, client_step3, PinError, PinSetup};
use super::srp::{self, client, SrpError};
use super::verify::{self, PairVerify, VerifyError};
use super::*;

fn c() -> Option<uxplay_ref::Crypto> {
    let c = uxplay_ref::crypto();
    if c.is_none() {
        eprintln!("SKIPPED: UxPlay's pairing C is not built here (no OpenSSL headers, or Windows)");
    }
    c
}

fn random<const N: usize>(r: &mut StdRng) -> [u8; N] {
    let mut b = [0u8; N];
    r.fill_bytes(&mut b);
    b
}

fn user(r: &mut StdRng) -> String {
    // What an iPhone sends: a device id like "A1:B2:C3:D4:E5:F6".
    (0..6)
        .map(|_| format!("{:02X}", r.gen::<u8>()))
        .collect::<Vec<_>>()
        .join(":")
}

/// Miller-Rabin with random bases; 40 rounds.
fn probably_prime(n: &BigUint, r: &mut StdRng) -> bool {
    let one = BigUint::one();
    let two = &one + &one;
    let n1 = n - &one;
    let mut d = n1.clone();
    let mut s = 0;
    while (&d % &two).bits() == 0 {
        d /= &two;
        s += 1;
    }
    'outer: for _ in 0..40 {
        let a = BigUint::from_bytes_be(&random::<255>(r)) % (n - &two - &two) + &two;
        let mut x = a.modpow(&d, n);
        if x == one || x == n1 {
            continue;
        }
        for _ in 0..s - 1 {
            x = x.modpow(&two, n);
            if x == n1 {
                continue 'outer;
            }
        }
        return false;
    }
    true
}

/// The group copied from srp.c is a 2048-bit safe prime with g = 2. A round
/// trip alone would pass with a wrong N shared by client and server; this
/// and the comparisons with the C below would not.
#[test]
fn srp_group_is_a_2048_bit_safe_prime() {
    let mut r = StdRng::seed_from_u64(20);
    let g = srp::group();
    assert_eq!(g.n.bits(), 2048);
    assert_eq!(g.len, 256);
    assert_eq!(g.g, BigUint::from(2u32));
    assert!(probably_prime(&g.n, &mut r), "N is not prime");
    let q = (&g.n - BigUint::one()) >> 1;
    assert!(probably_prime(&q, &mut r), "(N-1)/2 is not prime");
    // The order of g divides N-1 = 2q with q prime, so it is 2, q or 2q.
    // g^2 != 1 and g^q = N-1 (2 is a non-residue: N = 3 mod 8), so the order
    // is 2q = N-1: g generates the whole group, not only its order-q half.
    let n1 = &g.n - BigUint::one();
    assert_ne!(g.g.modpow(&BigUint::from(2u32), &g.n), BigUint::one());
    assert_eq!(g.g.modpow(&q, &g.n), n1, "g^((N-1)/2) mod N");
    assert_eq!(&g.n % 8u32, BigUint::from(3u32));
}

#[test]
fn verifier_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(21);
    // Keep going until the C has drawn salts with a zero top byte too (about
    // 1 in 256). The C returns those a byte short (BN_bn2bin), which is the
    // case patch 0003 draws again for; the verifier must still agree.
    let (mut n, mut zero_led) = (0, 0);
    while n < 50 || zero_led < 2 {
        assert!(n < 20_000, "no salt with a leading zero in {n} draws");
        let u = user(&mut r);
        let pin = format!("{:04}", r.gen_range(0..10000));
        let (salt, v) = c.srp_salted_verifier(&u, pin.as_bytes());
        assert!(salt.len() <= 16 && salt.first() != Some(&0));
        let short = salt.len() < 16;
        zero_led += usize::from(short);
        // The Rust side is slow in a debug build: every short salt, and the
        // first 50 of the rest.
        if short || n < 50 {
            assert_eq!(srp::verifier(&salt, &u, pin.as_bytes()), v);
        }
        n += 1;
    }
}

#[test]
fn server_public_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(22);
    for _ in 0..100 {
        let v = (BigUint::from_bytes_be(&random::<256>(&mut r)) % &srp::group().n).to_bytes_be();
        let b: [u8; 32] = random(&mut r);
        assert_eq!(srp::server_public(&v, &b), c.srp_server_public(&v, &b));
    }
}

/// Same salt, verifier, `b` and `A` in the C's verifier and ours: same `B`,
/// same 40-byte key, same proof check, same server proof.
#[test]
fn srp_verify_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(23);
    for i in 0..60 {
        let u = user(&mut r);
        let pin = format!("{:04}", r.gen_range(0..10000));
        let salt: [u8; 16] = random(&mut r);
        let v = srp::verifier(&salt, &u, pin.as_bytes());
        let b: [u8; 32] = random(&mut r);
        let big_b = srp::server_public(&v, &b);
        let a: [u8; 32] = random(&mut r);
        // Half the time the client knows the code, half the time not.
        let typed = if i % 2 == 0 {
            pin.clone()
        } else {
            format!("{:04}", (pin.parse::<u32>().unwrap() + 1) % 10000)
        };
        let cl = client::respond(&u, typed.as_bytes(), &salt, &big_b, &a);

        let (c_b, c_key, c_hamk) = c
            .srp_verify(&u, &salt, &v, &cl.a_pub, &b, &cl.proof)
            .expect("C took A");
        assert_eq!(c_b, big_b);
        let ours = srp::verify(&u, &salt, &v, &b, &cl.a_pub, &cl.proof);
        if i % 2 == 0 {
            let ours = ours.expect("right code");
            assert_eq!(c_key, ours.session_key.to_vec());
            assert_eq!(ours.session_key, cl.session_key);
            assert_eq!(c_hamk, Some(ours.server_proof));
            assert_eq!(ours.server_proof, cl.expected_server_proof);
        } else {
            assert_eq!(c_hamk, None);
            assert_eq!(ours.err(), Some(SrpError::WrongProof));
        }
    }
}

/// UxPlay's whole pair-setup-pin against our client, then our server against
/// the same client: if both accept it, they agree.
#[test]
fn pin_pairing_c_server_and_ours_accept_the_same_client() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(24);
    let server = c.server("AA:BB:CC:DD:EE:FF");
    for i in 0..20 {
        let u = user(&mut r);
        let pin = format!("{:04}", r.gen_range(0..10000));
        let device = SigningKey::from_bytes(&random(&mut r));
        let device_pk = device.verifying_key().to_bytes();
        let a: [u8; 32] = random(&mut r);

        // C server. Unpatched srp_new_user fails ~1 in 128 (short salt or
        // verifier, fixed in patch 0003): try again, as 0003 does.
        let mut sess = server.session();
        let (salt, big_b) = loop {
            match sess.pin_step1(&u, &pin) {
                Ok(v) => break v,
                Err(-3) => continue,
                Err(e) => panic!("srp_new_user {e}"),
            }
        };
        let typed = if i == 7 {
            "0000x".to_string()
        } else {
            pin.clone()
        };
        let cl = client::respond(&u, typed.as_bytes(), &salt, &big_b, &a);
        let c_proof = sess.pin_step2(&cl.a_pub, &cl.proof);
        if i == 7 {
            assert_eq!(c_proof, None, "C accepted a wrong code");
            continue;
        }
        assert_eq!(c_proof, Some(cl.expected_server_proof));
        let (epk, tag) = client_step3(&cl.session_key, &device_pk);
        let (s_epk, s_tag) = sess.pin_step3(&epk, &tag).expect("C step 3");
        assert_eq!(
            client_open_step3(&cl.session_key, &s_epk, &s_tag),
            Some(server.public_key())
        );

        // Ours, same client.
        let id = Identity::from_secret(random(&mut r));
        let mut ps = PinSetup::new();
        let reply = loop {
            match ps.step1_with(&u, &pin, random(&mut r), random(&mut r)) {
                Err(PinError::BadPublic) => continue,
                other => break other.expect("step 1"),
            }
        };
        let cl = client::respond(&u, pin.as_bytes(), &reply.salt, &reply.server_public, &a);
        assert_eq!(ps.step2(&cl.a_pub, &cl.proof), Ok(cl.expected_server_proof));
        let (epk, tag) = client_step3(&cl.session_key, &device_pk);
        let out = ps.step3(&id, &epk, &tag).expect("step 3");
        assert_eq!(out.device_key, device_pk);
        assert_eq!(
            client_open_step3(&cl.session_key, &out.epk, &out.auth_tag),
            Some(id.public())
        );
    }
}

/// UxPlay's pair-verify and ours, against the same client.
#[test]
fn pair_verify_c_server_and_ours_accept_the_same_client() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(25);
    let server = c.server("11:22:33:44:55:66");
    for _ in 0..50 {
        let device = SigningKey::from_bytes(&random(&mut r));
        let x: [u8; 32] = random(&mut r);
        let hello = verify::client::hello(&x, &device);
        let h = verify::parse(&hello).unwrap().unwrap();

        let mut sess = server.session();
        let reply = sess.verify_step1(&h.x25519, &h.ed25519);
        let (body, secret) = verify::client::finish(&x, &device, &server.public_key(), &reply)
            .expect("C signature verifies");
        assert!(sess.verify_step2(verify::step2_signature(&body).unwrap()));
        assert_eq!(sess.ecdh_secret(), Some(secret));

        let id = Identity::from_secret(random(&mut r));
        let (pv, reply) = PairVerify::step1_with(&id, h, random(&mut r)).unwrap();
        assert_eq!(pv.device_key(), device.verifying_key().to_bytes());
        let (body, secret) = verify::client::finish(&x, &device, &id.public(), &reply)
            .expect("our signature verifies");
        assert_eq!(
            pv.step2(verify::step2_signature(&body).unwrap()),
            Ok(secret)
        );
    }
}

/// A tampered step 2 fails in the C and in ours.
#[test]
fn pair_verify_tampered_signature_fails_in_both() {
    let Some(c) = c() else { return };
    let mut r = StdRng::seed_from_u64(26);
    let server = c.server("11:22:33:44:55:66");
    for _ in 0..20 {
        let device = SigningKey::from_bytes(&random(&mut r));
        let x: [u8; 32] = random(&mut r);
        let hello = verify::client::hello(&x, &device);
        let h = verify::parse(&hello).unwrap().unwrap();
        let flip = r.gen_range(4..68);

        let mut sess = server.session();
        let reply = sess.verify_step1(&h.x25519, &h.ed25519);
        let (mut body, _) =
            verify::client::finish(&x, &device, &server.public_key(), &reply).unwrap();
        body[flip] ^= 1 << r.gen_range(0..8);
        assert!(!sess.verify_step2(verify::step2_signature(&body).unwrap()));

        let id = Identity::from_secret(random(&mut r));
        let (pv, reply) = PairVerify::step1_with(&id, h, random(&mut r)).unwrap();
        let (mut body, _) = verify::client::finish(&x, &device, &id.public(), &reply).unwrap();
        body[flip] ^= 1 << r.gen_range(0..8);
        assert_eq!(
            pv.step2(verify::step2_signature(&body).unwrap()),
            Err(VerifyError::BadSignature)
        );
    }
}

/// A device that names someone else's key cannot finish pair-verify.
#[test]
fn pair_verify_refuses_a_borrowed_key() {
    let mut r = StdRng::seed_from_u64(27);
    let id = Identity::from_secret(random(&mut r));
    let owner = SigningKey::from_bytes(&random(&mut r));
    let thief = SigningKey::from_bytes(&random(&mut r));
    let x: [u8; 32] = random(&mut r);
    let mut hello = verify::client::hello(&x, &thief);
    hello[36..68].copy_from_slice(&owner.verifying_key().to_bytes());
    let h = verify::parse(&hello).unwrap().unwrap();
    let (pv, reply) = PairVerify::step1_with(&id, h, random(&mut r)).unwrap();
    let (body, _) = verify::client::finish(&x, &thief, &id.public(), &reply).unwrap();
    assert_eq!(
        pv.step2(verify::step2_signature(&body).unwrap()),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn pair_verify_refuses_low_order_points() {
    let id = Identity::from_secret([7; 32]);
    let ed = SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes();
    // The all-zero point and the point of order 2 (u = 1)... and 0 again in
    // non-canonical form (u = 2^255 - 19).
    let mut p = [0xffu8; 32];
    p[0] = 0xed;
    p[31] = 0x7f;
    let mut one = [0u8; 32];
    one[0] = 1;
    for bad in [[0u8; 32], one, p] {
        let h = verify::Hello {
            x25519: bad,
            ed25519: ed,
        };
        assert_eq!(
            PairVerify::step1_with(&id, h, [3; 32]).err(),
            Some(VerifyError::KeyAgreement)
        );
    }
}

#[test]
fn pin_steps_out_of_order_are_refused() {
    let mut r = StdRng::seed_from_u64(28);
    let id = Identity::from_secret(random(&mut r));
    let mut ps = PinSetup::new();
    assert_eq!(ps.step2(&[2], &[0; 20]), Err(PinError::OutOfOrder));
    assert_eq!(
        ps.step3(&id, &[0; 32], &[0; 16]).err(),
        Some(PinError::OutOfOrder)
    );

    // Step 3 right after step 1, with a tag made from an all-zero key (what
    // the unpatched C would have used): refused.
    let reply = loop {
        match ps.step1_with("dev", "1234", random(&mut r), random(&mut r)) {
            Err(PinError::BadPublic) => continue,
            other => break other.unwrap(),
        }
    };
    let (epk, tag) = client_step3(&[0u8; 40], &[1; 32]);
    assert_eq!(ps.step3(&id, &epk, &tag).err(), Some(PinError::OutOfOrder));

    // A wrong code ends the attempt: step 3 cannot follow, nor a second try.
    let _ = loop {
        match ps.step1_with("dev", "1234", random(&mut r), random(&mut r)) {
            Err(PinError::BadPublic) => continue,
            other => break other.unwrap(),
        }
    };
    let a: [u8; 32] = random(&mut r);
    let wrong = client::respond("dev", b"4321", &reply.salt, &reply.server_public, &a);
    assert_eq!(
        ps.step2(&wrong.a_pub, &wrong.proof),
        Err(PinError::WrongCode)
    );
    assert_eq!(
        ps.step2(&wrong.a_pub, &wrong.proof),
        Err(PinError::OutOfOrder)
    );
    let (epk, tag) = client_step3(&wrong.session_key, &[1; 32]);
    assert_eq!(ps.step3(&id, &epk, &tag).err(), Some(PinError::OutOfOrder));
}

#[test]
fn pin_step3_works_once_and_checks_its_tag() {
    let mut r = StdRng::seed_from_u64(29);
    let id = Identity::from_secret(random(&mut r));
    let mut ps = PinSetup::new();
    let reply = loop {
        match ps.step1_with("dev", "0042", random(&mut r), random(&mut r)) {
            Err(PinError::BadPublic) => continue,
            other => break other.unwrap(),
        }
    };
    let cl = client::respond(
        "dev",
        b"0042",
        &reply.salt,
        &reply.server_public,
        &random::<32>(&mut r),
    );
    ps.step2(&cl.a_pub, &cl.proof).unwrap();
    let (epk, mut tag) = client_step3(&cl.session_key, &[5; 32]);
    tag[0] ^= 1;
    assert_eq!(ps.step3(&id, &epk, &tag).err(), Some(PinError::BadTag));
    tag[0] ^= 1;
    // The failed step 3 used up the proof.
    assert_eq!(ps.step3(&id, &epk, &tag).err(), Some(PinError::OutOfOrder));
}

#[test]
fn pin_hostile_values_are_refused() {
    let mut r = StdRng::seed_from_u64(30);
    let mut ps = PinSetup::new();
    assert_eq!(
        ps.step1("a".repeat(25).as_str(), "1234").err(),
        Some(PinError::BadUser)
    );
    assert_eq!(ps.step1("a\0b", "1234").err(), Some(PinError::BadUser));
    let n = srp::group().n.to_bytes_be();
    let mut n2 = n.clone();
    n2.insert(0, 0); // N with a leading zero: same number
    for a in [
        vec![],
        vec![0u8; 256],
        n.clone(),
        n2,
        vec![0xff; 257],
        vec![1; 4096],
    ] {
        let _ = loop {
            match ps.step1_with("dev", "1234", random(&mut r), random(&mut r)) {
                Err(PinError::BadPublic) => continue,
                other => break other.unwrap(),
            }
        };
        assert_eq!(
            ps.step2(&a, &[0; 20]),
            Err(PinError::BadPublic),
            "A of {} bytes",
            a.len()
        );
    }
    let _ = loop {
        match ps.step1_with("dev", "1234", random(&mut r), random(&mut r)) {
            Err(PinError::BadPublic) => continue,
            other => break other.unwrap(),
        }
    };
    // A 64-byte proof (what unpatched UxPlay wanted) is the wrong length.
    assert_eq!(ps.step2(&[2], &[0; 64]), Err(PinError::WrongCode));
}

#[test]
fn step1_draws_again_on_a_short_salt_or_verifier() {
    let mut ps = PinSetup::new();
    let mut salt = [1u8; 16];
    salt[0] = 0;
    assert_eq!(
        ps.step1_with("dev", "1234", salt, [1; 32]).err(),
        Some(PinError::BadPublic)
    );
    for _ in 0..20 {
        let reply = ps.step1("dev", "1234").expect("drawn again");
        assert_ne!(reply.salt[0], 0);
    }
}

#[test]
fn pair_verify_parse_takes_only_the_two_shapes() {
    let mut r = StdRng::seed_from_u64(31);
    for len in 0..200 {
        let mut b = vec![0u8; len];
        r.fill_bytes(&mut b);
        let res = verify::parse(&b);
        match (b.first(), len) {
            (Some(1), 68) => assert!(matches!(res, Ok(Some(_)))),
            (Some(0), 68) => assert!(matches!(res, Ok(None))),
            _ => assert_eq!(res, Err(VerifyError::Malformed)),
        }
    }
}

#[test]
fn stream_key_hashes_only_with_a_secret() {
    let k = [3u8; 16];
    assert_eq!(stream_key(&k, None), k);
    let s = [4u8; 32];
    assert_eq!(stream_key(&k, Some(&s)), sha512_16(&[&k, &s]));
    assert_ne!(stream_key(&k, Some(&s)), k);
}

// RFC 5054 Appendix A (1024-bit group) and Appendix B test vectors,
// extracted from https://www.rfc-editor.org/rfc/rfc5054.txt by a script.
const RFC_N: &str = "EEAF0AB9ADB38DD69C33F80AFA8FC5E86072618775FF3C0B9EA2314C9C256576D674DF7496EA81D3383B4813D692C6E0E0D5D8E250B98BE48E495C1D6089DAD15DC7D7B46154D6B6CE8EF4AD69B15D4982559B297BCF1885C529F566660E57EC68EDBC3C05726CC02FD4CBF4976EAA9AFD5138FE8376435B9FC61D2FC0EB06E3";
const RFC_G: u32 = 2;
const RFC_S: &str = "BEB25379D1A8581EB5A727673A2441EE";
const RFC_K: &str = "7556AA045AEF2CDD07ABAF0F665C3E818913186F";
const RFC_X: &str = "94B7555AABE9127CC58CCF4993DB6CF84D16C124";
const RFC_V: &str = "7E273DE8696FFC4F4E337D05B4B375BEB0DDE1569E8FA00A9886D8129BADA1F1822223CA1A605B530E379BA4729FDC59F105B4787E5186F5C671085A1447B52A48CF1970B4FB6F8400BBF4CEBFBB168152E08AB5EA53D15C1AFF87B2B9DA6E04E058AD51CC72BFC9033B564E26480D78E955A5E29E7AB245DB2BE315E2099AFB";
const RFC_PRIV_A: &str = "60975527035CF2AD1989806F0407210BC81EDC04E2762A56AFD529DDDA2D4393";
const RFC_PRIV_B: &str = "E487CB59D31AC550471E81F00F6928E01DDA08E974A004F49E61F5D105284D20";
const RFC_PUB_A: &str = "61D5E490F6F1B79547B0704C436F523DD0E560F0C64115BB72557EC44352E8903211C04692272D8B2D1A5358A2CF1B6E0BFCF99F921530EC8E39356179EAE45E42BA92AEACED825171E1E8B9AF6D9C03E1327F44BE087EF06530E69F66615261EEF54073CA11CF5858F0EDFDFE15EFEAB349EF5D76988A3672FAC47B0769447B";
const RFC_PUB_B: &str = "BD0C61512C692C0CB6D041FA01BB152D4916A1E77AF46AE105393011BAF38964DC46A0670DD125B95A981652236F99D9B681CBF87837EC996C6DA04453728610D0C6DDB58B318885D7D82C7F8DEB75CE7BD4FBAA37089E6F9C6059F388838E7A00030B331EB76840910440B1B27AAEAEEB4012B7D7665238A8E3FB004B117B58";
const RFC_U: &str = "CE38B9593487DA98554ED47D70A7AE5F462EF019";
const RFC_PREMASTER: &str = "B0DC82BABCF30674AE450C0287745E7990A3381F63B387AAF271A10D233861E359B48220F7C4693C9AE12B0A6F67809F0876E2D013800D6C41BB59B6D5979B5C00A172B4A2A5903A0BDCAF8A709585EB2AFAFA8F3499B200210DCC1F10EB33943CD67FC88A2F39A4BE5BEC4EC0A3212DC346D7E474B29EDE8A469FFECA686E5A";

/// RFC 5054 Appendix B: k, x, v, A, B, u and the premaster secret S, with
/// the 1024-bit group of Appendix A. UxPlay's Apple variant computes these
/// the RFC way (rfc5054_compat = 1); it differs only after S (the 40-byte
/// session key and the proof M), which the comparisons with UxPlay's C
/// above cover. The group is the only difference from the 2048-bit code
/// path: the same functions run.
#[test]
fn rfc5054_appendix_b_known_answers() {
    let h = |s: &str| BigUint::parse_bytes(s.as_bytes(), 16).expect("hex");
    let n = h(RFC_N);
    let grp = srp::Group {
        len: n.to_bytes_be().len(),
        n,
        g: BigUint::from(RFC_G),
    };
    assert_eq!(grp.len, 128);
    let salt = h(RFC_S).to_bytes_be();
    assert_eq!(srp::k(&grp), h(RFC_K), "k");
    assert_eq!(srp::x(&salt, "alice", b"password123"), h(RFC_X), "x");
    let v = BigUint::from_bytes_be(&srp::verifier_in(&grp, &salt, "alice", b"password123"));
    assert_eq!(v, h(RFC_V), "v");
    let a_pub = grp.g.modpow(&h(RFC_PRIV_A), &grp.n);
    assert_eq!(a_pub, h(RFC_PUB_A), "A");
    let b_pub = srp::server_public_in(&grp, &v, &h(RFC_PRIV_B));
    assert_eq!(b_pub, h(RFC_PUB_B), "B");
    let (u, s) = srp::premaster_in(&grp, &v, &h(RFC_PRIV_B), &a_pub, &b_pub).expect("A fits");
    assert_eq!(u, h(RFC_U), "u");
    assert_eq!(s, h(RFC_PREMASTER), "S");
}
