//! The pinned table must equal the design note, and be well formed.

use openplay_captions::MODELS;
use std::collections::HashSet;

fn with_commas(n: u64) -> String {
    let s = n.to_string();
    let groups: Vec<&str> = s
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    groups.join(",")
}

#[test]
fn table_is_well_formed() {
    let mut names = HashSet::new();
    for m in MODELS {
        assert!(names.insert(m.name), "duplicate {}", m.name);
        assert_eq!(m.sha256.len(), 64, "{}", m.name);
        assert!(
            m.sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{}",
            m.name
        );
        assert!(m.bytes > 0);
        assert!(m.name.ends_with(".bin") && !m.name.contains(['/', '\\']));
    }
    assert_eq!(MODELS.len(), 6);
}

#[test]
fn table_matches_the_design_note_row_for_row() {
    let note = include_str!("../../../../docs/live-captions-design.md");
    for m in MODELS {
        let row = note
            .lines()
            .find(|l| l.trim_start().starts_with('|') && l.contains(&format!("`{}`", m.name)))
            .unwrap_or_else(|| panic!("{} not in the note", m.name));
        assert!(row.contains(&with_commas(m.bytes)), "size of {}", m.name);
        assert!(row.contains(m.sha256), "hash of {}", m.name);
    }
}
