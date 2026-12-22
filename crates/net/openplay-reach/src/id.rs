//! The Reach ID: 10 random characters and a check character.

use rand::{rngs::OsRng, Rng};
use std::fmt;
use std::str::FromStr;

/// Crockford's base 32. It has no I, L, O and U. The first three are still
/// understood when typed, as 1, 1 and 0, so nobody has to ask "zero or oh?".
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const RANDOM_CHARS: usize = 10;
const GROUP: usize = 4;

/// Names one parked receiver at a relay, for one sender, for a few minutes.
///
/// It has 50 random bits. That is enough against guessing through a relay which
/// counts failures, but it is not a password: it only allows to ask.
///
/// `Debug` shows just the first two characters, so that an ID cannot get into a
/// log by accident. There is no `Display` for the same reason, use
/// [`Self::to_text`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ReachId([u8; RANDOM_CHARS]);

/// The text is not a Reach ID. Most often a typing mistake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("This is not a valid Reach ID. Check it for a typing mistake")]
pub struct InvalidReachId;

impl ReachId {
    /// A new random ID, from the random source of the operating system. Only the
    /// relay makes IDs.
    pub fn random() -> Self {
        Self(std::array::from_fn(|_| OsRng.gen_range(0..32)))
    }

    /// The form to show and to send: `XXXX-XXXX-XXX`.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (i, value) in self.0.iter().chain([&check(&self.0)]).enumerate() {
            if i > 0 && i % GROUP == 0 {
                text.push('-');
            }
            text.push(char::from(ALPHABET[usize::from(*value)]));
        }
        text
    }
}

impl FromStr for ReachId {
    type Err = InvalidReachId;

    /// Ignores case, spaces and dashes.
    fn from_str(text: &str) -> Result<Self, InvalidReachId> {
        let mut typed = text.chars().filter(|c| !c.is_whitespace() && *c != '-');
        let mut next = || typed.next().and_then(value_of).ok_or(InvalidReachId);

        let mut id = [0; RANDOM_CHARS];
        for value in &mut id {
            *value = next()?;
        }
        if next()? != check(&id) || typed.next().is_some() {
            return Err(InvalidReachId);
        }
        Ok(Self(id))
    }
}

impl fmt::Debug for ReachId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ReachId({}…)", &self.to_text()[..2])
    }
}

fn value_of(c: char) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' => '1',
        c => c,
    };
    let at = ALPHABET.iter().position(|a| char::from(*a) == c)?;
    u8::try_from(at).ok()
}

/// The check character: a polynomial over GF(32), so each position has a different
/// weight. It catches every single wrong character and every swap of two.
fn check(id: &[u8; RANDOM_CHARS]) -> u8 {
    id.iter().fold(0, |sum, value| times_two(sum ^ value))
}

/// Multiplies by x, modulo x^5 + x^2 + 1.
fn times_two(value: u8) -> u8 {
    let shifted = value << 1;
    if shifted & 0b10_0000 != 0 {
        shifted ^ 0b10_0101
    } else {
        shifted
    }
}

/// Writes or checks `fixtures/reach/`. A child of this module, to see the values.
#[cfg(test)]
mod fixtures;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn an_id_has_the_documented_shape_and_survives_a_round_trip() {
        for _ in 0..200 {
            let id = ReachId::random();
            let text = id.to_text();
            let groups: Vec<_> = text.split('-').map(str::len).collect();
            assert_eq!(groups, [4, 4, 3], "{text}");
            assert!(
                !text.contains(['I', 'L', 'O', 'U']),
                "{text} has a character people confuse"
            );
            assert_eq!(text.parse(), Ok(id));
        }
    }

    /// Fixed values, so that a changed alphabet or check fails here. An old relay
    /// and a new app must agree on them.
    #[test]
    fn the_format_does_not_change() {
        assert_eq!(ReachId([0; 10]).to_text(), "0000-0000-000");
        assert_eq!(
            ReachId([0, 0, 0, 0, 0, 0, 0, 0, 0, 1]).to_text(),
            "0000-0000-012"
        );
        assert_eq!(
            ReachId([0, 0, 0, 0, 0, 0, 0, 0, 0, 16]).to_text(),
            "0000-0000-0G5"
        );
    }

    #[test]
    fn typing_is_forgiving() {
        let id = ReachId([0, 1, 10, 11, 0, 1, 12, 13, 0, 1]);
        let text = id.to_text();
        assert!(text.starts_with("01AB-01CD-01"), "{text}");
        let typed = format!(" oi ab{} ", text[4..].to_lowercase().replace('1', "l"));
        assert_eq!(typed.parse(), Ok(id), "{typed}");
    }

    #[test]
    fn every_single_wrong_character_and_every_swap_is_caught() {
        for _ in 0..20 {
            let text: Vec<char> = ReachId::random()
                .to_text()
                .replace('-', "")
                .chars()
                .collect();
            for at in 0..text.len() {
                for other in ALPHABET.iter().map(|c| char::from(*c)) {
                    let mut wrong = text.clone();
                    wrong[at] = other;
                    let wrong: String = wrong.into_iter().collect();
                    assert_eq!(wrong.parse::<ReachId>().is_ok(), other == text[at]);
                }
                for with in 0..at {
                    let mut wrong = text.clone();
                    wrong.swap(at, with);
                    let wrong: String = wrong.into_iter().collect();
                    assert_eq!(wrong.parse::<ReachId>().is_ok(), text[at] == text[with]);
                }
            }
        }
    }

    #[test]
    fn text_which_is_no_id_is_refused() {
        let good = ReachId::random().to_text();
        for bad in [
            "",
            "-",
            "UUUU-UUUU-UUU",
            "0000-0000-00",
            "éééé-éééé-ééé",
            &format!("{good}0"),
            &good[1..],
        ] {
            assert_eq!(bad.parse::<ReachId>(), Err(InvalidReachId), "{bad}");
        }
    }

    #[test]
    fn ids_do_not_repeat_and_use_the_whole_alphabet() {
        let ids: HashSet<_> = (0..2000).map(|_| ReachId::random()).collect();
        assert_eq!(ids.len(), 2000);
        let used: HashSet<_> = ids.iter().flat_map(|id| id.0).collect();
        assert_eq!(used.len(), 32);
    }

    #[test]
    fn debug_does_not_show_the_id() {
        let id = ReachId::random();
        let debug = format!("{id:?}");
        assert_eq!(debug, format!("ReachId({}…)", &id.to_text()[..2]));
    }
}
