//! FairPlay against UxPlay's own C (`tools/uxplay-ref`), byte for byte.
//!
//! Every test that needs the C says so and returns early where it is not built
//! (Windows only; elsewhere the build fails if the C does not compile).

use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};

use super::*;
use super::{garble::garble, md5::modified_md5, omg_hax, sap_hash::sap_hash, tables};

fn c() -> Option<uxplay_ref::Playfair> {
    let c = uxplay_ref::playfair();
    if c.is_none() {
        eprintln!("SKIPPED: UxPlay's C is not built on this platform");
    }
    c
}

fn rng(seed: u64) -> StdRng {
    StdRng::seed_from_u64(seed)
}

fn random<const N: usize>(r: &mut StdRng) -> [u8; N] {
    let mut b = [0u8; N];
    r.fill_bytes(&mut b);
    b
}

/// A random 164-byte second fp-setup message with a mode the C can take.
fn message(r: &mut StdRng) -> [u8; 164] {
    let mut m = random::<164>(r);
    m[12] = r.gen_range(0..4);
    m
}

fn bytes_u8(t: &[u8]) -> Vec<u8> {
    t.to_vec()
}

fn bytes_u8_2d<const N: usize>(t: &[[u8; N]]) -> Vec<u8> {
    t.iter().flatten().copied().collect()
}

/// Element values of a C table, whatever the C element width (unsigned long
/// is 8 bytes on LP64, uint32_t and int are 4).
fn c_values(t: &uxplay_ref::CTable) -> Vec<u64> {
    t.bytes
        .chunks_exact(t.elem)
        .map(|ch| {
            let mut v = [0u8; 8];
            v[..ch.len()].copy_from_slice(ch);
            u64::from_le_bytes(v)
        })
        .collect()
}

#[test]
fn every_table_matches_the_c_byte_for_byte() {
    let Some(c) = c() else { return };
    let byte_tables: Vec<(&str, Vec<u8>)> = vec![
        ("message_key", bytes_u8_2d(&tables::MESSAGE_KEY)),
        ("message_iv", bytes_u8_2d(&tables::MESSAGE_IV)),
        ("z_key", bytes_u8(&tables::Z_KEY)),
        ("x_key", bytes_u8(&tables::X_KEY)),
        ("t_key", bytes_u8(&tables::T_KEY)),
        ("table_s1", bytes_u8(&tables::TABLE_S1)),
        ("table_s2", bytes_u8(&tables::TABLE_S2)),
        ("table_s3", bytes_u8(&tables::TABLE_S3)),
        ("table_s4", bytes_u8(&tables::TABLE_S4)),
        ("table_s10", bytes_u8(&tables::TABLE_S10)),
        ("index_mangle", bytes_u8(&tables::INDEX_MANGLE)),
        (
            "initial_session_key",
            bytes_u8(&tables::INITIAL_SESSION_KEY),
        ),
        ("static_source_1", bytes_u8(&tables::STATIC_SOURCE_1)),
        ("static_source_2", bytes_u8(&tables::STATIC_SOURCE_2)),
        ("default_sap", bytes_u8(&tables::DEFAULT_SAP)),
        ("reply_message", bytes_u8_2d(&tables::REPLY_MESSAGE)),
        ("fp_header", bytes_u8(&tables::FP_HEADER)),
    ];
    for (name, ours) in byte_tables {
        let theirs = c
            .table(name)
            .unwrap_or_else(|| panic!("{name} not in the C"));
        assert_eq!(
            theirs.bytes.len(),
            ours.len(),
            "{name}: size differs from the C"
        );
        assert!(theirs.bytes == ours, "{name}: a byte differs from the C");
    }
    let word_tables: Vec<(&str, Vec<u64>)> = vec![
        (
            "table_s5",
            tables::TABLE_S5.iter().map(|&v| v as u64).collect(),
        ),
        (
            "table_s6",
            tables::TABLE_S6.iter().map(|&v| v as u64).collect(),
        ),
        (
            "table_s7",
            tables::TABLE_S7.iter().map(|&v| v as u64).collect(),
        ),
        (
            "table_s8",
            tables::TABLE_S8.iter().map(|&v| v as u64).collect(),
        ),
        (
            "table_s9",
            tables::TABLE_S9.iter().map(|&v| v as u64).collect(),
        ),
        (
            "shift",
            tables::MD5_SHIFT.iter().map(|&v| v as u64).collect(),
        ),
    ];
    for (name, ours) in word_tables {
        let theirs = c_values(
            &c.table(name)
                .unwrap_or_else(|| panic!("{name} not in the C")),
        );
        assert_eq!(
            theirs.len(),
            ours.len(),
            "{name}: length differs from the C"
        );
        assert!(theirs == ours, "{name}: a value differs from the C");
    }
}

/// The generated MD5 constants are what modified_md5.c computes with sin();
/// recomputed here with this platform's sin(), as the C does.
#[test]
fn md5_sines_are_what_the_c_formula_gives() {
    for (i, &v) in tables::MD5_SINES.iter().enumerate() {
        let x = ((1u64 << 32) as f64 * ((i + 1) as f64).sin().abs()) as i64 as u32;
        assert_eq!(v, x, "MD5_SINES[{i}]");
    }
}

#[test]
fn garble_matches_the_c_on_random_buffers() {
    let Some(c) = c() else { return };
    let mut r = rng(1);
    for round in 0..20_000 {
        // The real inputs: sap_hash's fixed buffers 0, 2 and 4, a random 1.
        // Then fully random buffers, which reach every branch of the index
        // arithmetic.
        let (b0, b2, b4) = if round % 2 == 0 {
            (
                tables::SAP_BUFFER0,
                tables::SAP_BUFFER2,
                tables::SAP_BUFFER4,
            )
        } else {
            (random(&mut r), random(&mut r), random(&mut r))
        };
        let b1: [u8; 210] = random(&mut r);
        let b3: [u8; 132] = random(&mut r);
        let (mut o0, mut o1, mut o2, mut o3, mut o4) = (b0, b1, b2, b3, b4);
        let (mut c0, mut c1, mut c2, mut c3, mut c4) = (b0, b1, b2, b3, b4);
        garble(&mut o0, &mut o1, &mut o2, &mut o3, &mut o4);
        c.garble(&mut c0, &mut c1, &mut c2, &mut c3, &mut c4);
        assert_eq!(o0, c0, "buffer0 differs, round {round}");
        assert!(o1 == c1, "buffer1 differs, round {round}");
        assert_eq!(o2, c2, "buffer2 differs, round {round}");
        assert!(o3 == c3, "buffer3 differs, round {round}");
        assert_eq!(o4, c4, "buffer4 differs, round {round}");
    }
}

#[test]
fn modified_md5_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(2);
    for _ in 0..20_000 {
        let block: [u8; 64] = random(&mut r);
        let key: [u8; 16] = random(&mut r);
        assert_eq!(modified_md5(&block, &key), c.modified_md5(&block, &key));
    }
}

#[test]
fn sap_hash_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(3);
    for _ in 0..5_000 {
        let block: [u8; 64] = random(&mut r);
        assert_eq!(sap_hash(&block), c.sap_hash(&block));
    }
}

#[test]
fn key_schedule_and_cycle_match_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(4);
    for _ in 0..20_000 {
        let km: [u8; 16] = random(&mut r);
        let ks = omg_hax::generate_key_schedule(&km);
        assert_eq!(ks, c.generate_key_schedule(&km));
        let block: [u8; 16] = random(&mut r);
        let (mut ours, mut theirs) = (block, block);
        omg_hax::cycle(&mut ours, &ks);
        c.cycle(&mut theirs, &ks);
        assert_eq!(ours, theirs);
    }
}

#[test]
fn decrypt_message_matches_the_c_in_every_mode() {
    let Some(c) = c() else { return };
    let mut r = rng(5);
    for i in 0..4_000 {
        let mut m = message(&mut r);
        m[12] = (i % 4) as u8;
        assert!(omg_hax::decrypt_message(&m).expect("mode 0..=3") == c.decrypt_message(&m));
    }
}

#[test]
fn session_key_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(6);
    for i in 0..1_000 {
        let mut m = message(&mut r);
        m[12] = (i % 4) as u8;
        // The real sap, and random ones.
        let sap: [u8; 276] = if i % 2 == 0 {
            tables::DEFAULT_SAP
        } else {
            random(&mut r)
        };
        assert_eq!(
            omg_hax::generate_session_key(&sap, &m).expect("mode 0..=3"),
            c.generate_session_key(&sap, &m)
        );
    }
}

#[test]
fn playfair_decrypt_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(7);
    for i in 0..1_000 {
        let mut m = message(&mut r);
        m[12] = (i % 4) as u8;
        let ekey: [u8; 72] = random(&mut r);
        assert_eq!(
            omg_hax::playfair_decrypt(&m, &ekey).expect("mode 0..=3"),
            c.playfair_decrypt(&m, &ekey)
        );
    }
}

/// The public API end to end, against fairplay_playfair.c's own functions.
#[test]
fn fairplay_session_matches_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(8);
    for i in 0..1_000 {
        let mut setup: [u8; 16] = random(&mut r);
        setup[4] = 3;
        setup[14] = (i % 4) as u8;
        let mut hs = message(&mut r);
        hs[4] = 3;
        let ekey: [u8; 72] = random(&mut r);

        let run = c.fairplay_session(&setup, &hs, &ekey);
        assert_eq!((run.setup.0, run.handshake.0, run.decrypt.0), (0, 0, 0));

        let mut fp = FairPlay::new();
        assert!(fp.setup(&setup).expect("valid") == run.setup.1);
        assert_eq!(fp.handshake(&hs).expect("valid"), run.handshake.1);
        assert_eq!(fp.decrypt(&ekey).expect("valid"), run.decrypt.1);
    }
}

/// Where the C returns an error, so does the port.
#[test]
fn wrong_version_is_refused_like_the_c() {
    let Some(c) = c() else { return };
    let mut r = rng(9);
    for _ in 0..200 {
        let mut setup: [u8; 16] = random(&mut r);
        setup[14] = r.gen_range(0..4);
        let mut hs = message(&mut r);
        let ekey: [u8; 72] = random(&mut r);
        setup[4] = loop {
            let v: u8 = r.gen();
            if v != 3 {
                break v;
            }
        };
        hs[4] = 2;
        let run = c.fairplay_session(&setup, &hs, &ekey);
        assert_eq!((run.setup.0, run.handshake.0, run.decrypt.0), (-1, -1, -1));
        let mut fp = FairPlay::new();
        assert_eq!(fp.setup(&setup), Err(FairPlayError::Version));
        assert_eq!(fp.handshake(&hs), Err(FairPlayError::Version));
        assert_eq!(fp.decrypt(&ekey), Err(FairPlayError::NoHandshake));
    }
}

/// Inputs on which the C reads out of bounds are refused, never a panic.
#[test]
fn hostile_modes_are_refused() {
    let mut r = rng(10);
    for mode in 4..=255u8 {
        let mut setup: [u8; 16] = random(&mut r);
        setup[4] = 3;
        setup[14] = mode;
        let mut fp = FairPlay::new();
        assert_eq!(fp.setup(&setup), Err(FairPlayError::Mode));
        let mut hs = message(&mut r);
        hs[4] = 3;
        hs[12] = mode;
        assert_eq!(fp.handshake(&hs), Err(FairPlayError::Mode));
        assert_eq!(fp.decrypt(&random(&mut r)), Err(FairPlayError::NoHandshake));
        assert!(omg_hax::decrypt_message(&hs).is_none());
    }
}

/// A new first message forgets the second, as `keymsglen = 0` does in the C.
#[test]
fn setup_again_forgets_the_handshake() {
    let mut r = rng(11);
    let mut fp = FairPlay::new();
    let mut setup: [u8; 16] = random(&mut r);
    setup[4] = 3;
    setup[14] = 1;
    let mut hs = message(&mut r);
    hs[4] = 3;
    fp.setup(&setup).unwrap();
    fp.handshake(&hs).unwrap();
    assert!(fp.decrypt(&random(&mut r)).is_ok());
    fp.setup(&setup).unwrap();
    assert_eq!(fp.decrypt(&random(&mut r)), Err(FairPlayError::NoHandshake));
}
