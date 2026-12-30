//! Property lists from a receiver, bounded before they are parsed.
//!
//! The reply to `GET /info` comes from whatever device answered at the address
//! the user picked, before any pairing. The `plist` crate rejects reference
//! cycles only: a binary plist may refer to one object many times, so a few
//! kilobytes can expand to gigabytes. [`parse`] looks at the bytes first,
//! without building anything, and refuses a body over [`MAX_BODY`]; for a
//! binary plist a container referred to twice, nesting deeper than
//! [`MAX_DEPTH`], more than [`MAX_OBJECTS`] objects, or more than
//! [`MAX_EXPANDED`] bytes once every reference is counted. An XML plist has no
//! references, so its size bounds what it can hold; what is left is nesting,
//! and it is refused over [`MAX_XML_CONTAINERS`] arrays and dictionaries.
//! Anything else, the old ASCII format included, is refused. Only then is the
//! `plist` crate given the bytes.
//!
//! The binary walk is the one `openplay-airplay-rx` uses for what an Apple
//! device sends it (`bplist.rs` there), with the same limits. The one recorded
//! `/info` reply of a real receiver was 1157 bytes (`docs/airplay-receiver-design.md`).

use std::io::Cursor;

/// Largest reply that is looked at: more than 50 times the recorded one.
pub(crate) const MAX_BODY: usize = 64 * 1024;
/// A `/info` reply nests three or four deep (`displays` holds dictionaries).
pub(crate) const MAX_DEPTH: usize = 8;
/// Objects in the table of a binary plist.
pub(crate) const MAX_OBJECTS: usize = 4096;
/// Bytes of a binary plist once every reference is followed.
pub(crate) const MAX_EXPANDED: usize = 256 * 1024;

/// Arrays and dictionaries in an XML plist, which is also the deepest it can
/// nest. The reply `openplay-airplay-rx` gives has six.
pub(crate) const MAX_XML_CONTAINERS: usize = 256;

/// Why a property list was refused. The text is ours, never the receiver's.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("refused property list: {0}")]
pub(crate) struct PlistRefused(&'static str);

/// Check the shape, then parse.
pub(crate) fn parse(data: &[u8]) -> Result<plist::Value, PlistRefused> {
    if data.len() > MAX_BODY {
        return Err(PlistRefused("too large"));
    }
    // Exactly the magic the `plist` crate takes as binary; all else goes to
    // the XML reader, never to the ASCII one.
    if data.starts_with(b"bplist00") {
        check_binary(data)?;
        plist::Value::from_reader(Cursor::new(data)).map_err(|_| PlistRefused("malformed"))
    } else {
        check_xml(data)?;
        plist::Value::from_reader_xml(data).map_err(|_| PlistRefused("malformed"))
    }
}

/// Counts the opening tags of arrays and dictionaries. The count is taken
/// from the bytes, not from a parse: text that only looks like a tag (in a
/// comment or a string) is counted too, so the count is never too low, and no
/// closing tag lowers it. The `plist` crate reads XML as UTF-8 only.
fn check_xml(data: &[u8]) -> Result<(), PlistRefused> {
    let opened = |tag: &[u8]| data.windows(tag.len()).filter(|w| *w == tag).count();
    if opened(b"<array") + opened(b"<dict") > MAX_XML_CONTAINERS {
        return Err(PlistRefused("too many containers"));
    }
    Ok(())
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, &x| (a << 8) | u64::from(x))
}

struct Table<'a> {
    data: &'a [u8],
    offsets: Vec<usize>,
    ref_size: usize,
}

/// One object: its own bytes, or the objects it refers to.
enum Obj {
    Scalar(usize),
    Container(Vec<usize>),
}

impl Table<'_> {
    /// The length in the marker's low nibble, or in the int object after it.
    fn len_at(&self, at: usize) -> Result<(usize, usize), PlistRefused> {
        let m = *self.data.get(at).ok_or(PlistRefused("offset"))?;
        let n = (m & 0x0f) as usize;
        if n != 0x0f {
            return Ok((n, at + 1));
        }
        let im = *self.data.get(at + 1).ok_or(PlistRefused("length"))?;
        if im >> 4 != 1 {
            return Err(PlistRefused("length"));
        }
        let w = 1usize << (im & 0x0f);
        if w > 8 {
            return Err(PlistRefused("length"));
        }
        let b = self
            .data
            .get(at + 2..at + 2 + w)
            .ok_or(PlistRefused("length"))?;
        let n = usize::try_from(be(b)).map_err(|_| PlistRefused("length"))?;
        Ok((n, at + 2 + w))
    }

    fn object(&self, idx: usize) -> Result<Obj, PlistRefused> {
        let at = *self.offsets.get(idx).ok_or(PlistRefused("reference"))?;
        let m = *self.data.get(at).ok_or(PlistRefused("offset"))?;
        let fixed = |n: usize| -> Result<Obj, PlistRefused> {
            self.data.get(at..at + n).ok_or(PlistRefused("truncated"))?;
            Ok(Obj::Scalar(n))
        };
        match m >> 4 {
            0x0 => fixed(1),
            0x1 | 0x2 => fixed(1 + (1usize << (m & 0x0f).min(4))),
            0x3 => fixed(9),
            0x8 => fixed(2 + (m & 0x0f) as usize),
            0x4..=0x6 => {
                let (n, start) = self.len_at(at)?;
                let bytes = if m >> 4 == 0x6 {
                    n.checked_mul(2)
                } else {
                    Some(n)
                }
                .ok_or(PlistRefused("length"))?;
                let end = start.checked_add(bytes).ok_or(PlistRefused("length"))?;
                self.data.get(start..end).ok_or(PlistRefused("truncated"))?;
                Ok(Obj::Scalar(end - at))
            }
            0xa | 0xc | 0xd => {
                let (n, start) = self.len_at(at)?;
                let count = if m >> 4 == 0xd {
                    n.checked_mul(2)
                } else {
                    Some(n)
                }
                .ok_or(PlistRefused("length"))?;
                if count > MAX_OBJECTS {
                    return Err(PlistRefused("too many entries"));
                }
                let mut refs = Vec::with_capacity(count);
                for i in 0..count {
                    let p = start + i * self.ref_size;
                    let b = self
                        .data
                        .get(p..p + self.ref_size)
                        .ok_or(PlistRefused("truncated"))?;
                    refs.push(usize::try_from(be(b)).map_err(|_| PlistRefused("reference"))?);
                }
                Ok(Obj::Container(refs))
            }
            _ => Err(PlistRefused("unknown object type")),
        }
    }
}

/// Walks the object table from the top object, counting every reference.
fn check_binary(data: &[u8]) -> Result<(), PlistRefused> {
    if data.len() < 8 + 32 {
        return Err(PlistRefused("truncated"));
    }
    let t = &data[data.len() - 32..];
    let off_size = t[6] as usize;
    let ref_size = t[7] as usize;
    let n = usize::try_from(be(&t[8..16])).map_err(|_| PlistRefused("object count"))?;
    let top = usize::try_from(be(&t[16..24])).map_err(|_| PlistRefused("top"))?;
    let table_at = usize::try_from(be(&t[24..32])).map_err(|_| PlistRefused("table"))?;
    if !(1..=8).contains(&off_size) || !(1..=8).contains(&ref_size) {
        return Err(PlistRefused("trailer"));
    }
    if n == 0 || n > MAX_OBJECTS || top >= n {
        return Err(PlistRefused("object count"));
    }
    let table_len = n.checked_mul(off_size).ok_or(PlistRefused("table"))?;
    let table_end = table_at
        .checked_add(table_len)
        .ok_or(PlistRefused("table"))?;
    if table_end > data.len() - 32 {
        return Err(PlistRefused("table"));
    }
    let offsets: Vec<usize> = (0..n)
        .map(|i| {
            let p = table_at + i * off_size;
            usize::try_from(be(&data[p..p + off_size])).unwrap_or(usize::MAX)
        })
        .collect();
    let tab = Table {
        data,
        offsets,
        ref_size,
    };

    let mut container_seen = vec![false; n];
    let mut expanded = 0usize;
    let mut stack = vec![(top, 0usize)];
    while let Some((idx, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err(PlistRefused("too deep"));
        }
        match tab.object(idx)? {
            Obj::Scalar(bytes) => expanded = expanded.saturating_add(bytes),
            Obj::Container(refs) => {
                if std::mem::replace(&mut container_seen[idx], true) {
                    return Err(PlistRefused("container referred to twice"));
                }
                expanded = expanded.saturating_add(1 + refs.len());
                for r in refs {
                    stack.push((r, depth + 1));
                }
            }
        }
        if expanded > MAX_EXPANDED {
            return Err(PlistRefused("expands too far"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_session::parse_info_response_pub;
    use plist::{Dictionary, Value};
    use rand::rngs::StdRng;
    use rand::{Rng, RngCore, SeedableRng};

    fn dict(pairs: &[(&str, Value)]) -> Value {
        let mut d = Dictionary::new();
        for (k, v) in pairs {
            d.insert((*k).to_string(), v.clone());
        }
        Value::Dictionary(d)
    }

    fn binary(v: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        v.to_writer_binary(&mut out).unwrap();
        out
    }

    fn xml(v: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        v.to_writer_xml(&mut out).unwrap();
        out
    }

    /// A binary plist from hand-written objects: 4-byte offsets, 2-byte refs.
    fn raw(objs: &[Vec<u8>], top: usize) -> Vec<u8> {
        let mut out = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for o in objs {
            offsets.push(out.len() as u32);
            out.extend_from_slice(o);
        }
        let table_at = out.len() as u64;
        for o in &offsets {
            out.extend_from_slice(&o.to_be_bytes());
        }
        let mut trailer = [0u8; 32];
        trailer[6] = 4;
        trailer[7] = 2;
        trailer[8..16].copy_from_slice(&(objs.len() as u64).to_be_bytes());
        trailer[16..24].copy_from_slice(&(top as u64).to_be_bytes());
        trailer[24..32].copy_from_slice(&table_at.to_be_bytes());
        out.extend_from_slice(&trailer);
        out
    }

    fn string(s: &str) -> Vec<u8> {
        assert!(s.len() < 15);
        let mut o = vec![0x50 | s.len() as u8];
        o.extend_from_slice(s.as_bytes());
        o
    }

    /// An array of `n` references to object `child`.
    fn array_of(child: usize, n: usize) -> Vec<u8> {
        let mut o = vec![0xaf, 0x11];
        o.extend_from_slice(&(n as u16).to_be_bytes());
        for _ in 0..n {
            o.extend_from_slice(&(child as u16).to_be_bytes());
        }
        o
    }

    /// `{model: "bomb", s: [...]}` where each of `levels` arrays refers `n`
    /// times to the next and the last to one string: `n^levels` strings.
    fn bomb(levels: usize, n: usize) -> Vec<u8> {
        // 0 the dictionary, 1..=levels the arrays, then the three strings.
        let (leaf, key_model, key_s) = (levels + 1, levels + 2, levels + 3);
        let mut d = vec![0xd2];
        for r in [key_model, key_s, leaf, 1] {
            d.extend_from_slice(&(r as u16).to_be_bytes());
        }
        let mut objs = vec![d];
        for l in 1..=levels {
            objs.push(array_of(l + 1, n));
        }
        objs.extend([string("bomb"), string("model"), string("s")]);
        raw(&objs, 0)
    }

    /// A reply with the keys a real receiver sends, and some kilobytes of data.
    fn info_reply() -> Value {
        let display = dict(&[
            (
                "uuid",
                Value::String("e0ff8a27-6738-3d56-8a16-cc53aacee925".into()),
            ),
            ("widthPixels", Value::Integer(1920u64.into())),
            ("heightPixels", Value::Integer(1080u64.into())),
            ("features", Value::Integer(14u64.into())),
            ("overscanned", Value::Boolean(false)),
        ]);
        let format = |t: u64| {
            dict(&[
                ("type", Value::Integer(t.into())),
                ("audioInputFormats", Value::Integer(0x3ff_fffcu64.into())),
                ("audioOutputFormats", Value::Integer(0x3ff_fffcu64.into())),
            ])
        };
        dict(&[
            ("model", Value::String("AppleTV6,2".into())),
            ("deviceName", Value::String("Living Room".into())),
            ("sourceVersion", Value::String("950.7.1".into())),
            ("macAddress", Value::String("AA:BB:CC:DD:EE:FF".into())),
            ("features", Value::Integer(0x3817_4FDE_4A7F_CFD5u64.into())),
            ("pk", Value::Data(vec![7; 32])),
            ("psi", Value::Data((0..4096u32).map(|i| i as u8).collect())),
            ("displays", Value::Array(vec![display])),
            ("audioFormats", Value::Array(vec![format(100), format(101)])),
        ])
    }

    #[test]
    fn a_bomb_in_the_info_reply_is_not_expanded() {
        // 439 bytes that expand to 60^3 = 216,000 strings.
        let small = bomb(3, 60);
        assert!(small.len() < 500, "{}", small.len());
        assert_eq!(
            parse(&small),
            Err(PlistRefused("container referred to twice"))
        );
        // An unreadable reply is treated as an empty one: nothing in it is used.
        let info = parse_info_response_pub(&small).unwrap();
        assert_eq!(info.model, "", "the bomb was parsed");

        // 60^6 strings would not fit in memory. Only the check is run on this.
        let large = bomb(6, 60);
        assert!(large.len() < 1024, "{}", large.len());
        assert!(check_binary(&large).is_err());
    }

    #[test]
    fn a_normal_info_reply_still_parses() {
        let v = info_reply();
        for body in [binary(&v), xml(&v)] {
            assert_eq!(parse(&body).unwrap(), v);
            let info = parse_info_response_pub(&body).unwrap();
            assert_eq!(info.model, "AppleTV6,2");
            assert_eq!(info.device_name, "Living Room");
            assert_eq!(info.source_version, "950.7.1");
            assert_eq!(info.mac_address, "AA:BB:CC:DD:EE:FF");
            assert_eq!(info.features.raw(), 0x3817_4FDE_4A7F_CFD5);
        }
    }

    #[test]
    fn a_shared_container_is_refused() {
        // [[x], [x]] written as two references to one array.
        let b = raw(&[array_of(1, 2), array_of(2, 1), string("x")], 0);
        assert_eq!(parse(&b), Err(PlistRefused("container referred to twice")));
        // The same shape with two arrays of its own is fine.
        let ok = raw(
            &[
                vec![0xa2, 0, 1, 0, 2],
                array_of(3, 1),
                array_of(3, 1),
                string("x"),
            ],
            0,
        );
        assert!(parse(&ok).is_ok());
    }

    #[test]
    fn deep_nesting_is_refused() {
        let nested = |levels: usize| {
            let mut v = Value::String("x".into());
            for _ in 0..levels {
                v = Value::Array(vec![v]);
            }
            v
        };
        let ok = nested(MAX_DEPTH);
        assert_eq!(parse(&binary(&ok)).unwrap(), ok);
        assert_eq!(parse(&xml(&ok)).unwrap(), ok);
        let deep = nested(MAX_DEPTH + 2);
        assert_eq!(parse(&binary(&deep)), Err(PlistRefused("too deep")));
        // XML is bounded by its count of containers, closed or not.
        let compact = |levels: usize| {
            format!(
                "<plist>{}<string>x</string>{}</plist>",
                "<array>".repeat(levels),
                "</array>".repeat(levels)
            )
        };
        assert_eq!(
            parse(compact(MAX_XML_CONTAINERS).as_bytes()).unwrap(),
            nested(MAX_XML_CONTAINERS)
        );
        assert_eq!(
            parse(compact(MAX_XML_CONTAINERS + 1).as_bytes()),
            Err(PlistRefused("too many containers"))
        );
        let mut open = "<plist>".to_string();
        open.push_str(&"<array>".repeat(8000));
        assert!(open.len() < MAX_BODY);
        assert_eq!(
            parse(open.as_bytes()),
            Err(PlistRefused("too many containers"))
        );
        // A closing tag in a comment does not hide the nesting.
        let hidden = "<array><!-- </array> -->".repeat(MAX_XML_CONTAINERS + 1);
        assert_eq!(
            parse(format!("<plist>{hidden}").as_bytes()),
            Err(PlistRefused("too many containers"))
        );
    }

    #[test]
    fn too_many_objects_are_refused() {
        let many = |n: u64| Value::Array((0..n).map(|i| Value::Integer(i.into())).collect());
        let ok = many(1000);
        assert_eq!(parse(&binary(&ok)).unwrap(), ok);
        assert_eq!(parse(&xml(&ok)).unwrap(), ok);
        let over = many(MAX_OBJECTS as u64 + 1);
        assert_eq!(parse(&binary(&over)), Err(PlistRefused("object count")));
        // As XML the same list is over the size limit.
        assert_eq!(parse(&xml(&over)), Err(PlistRefused("too large")));
    }

    #[test]
    fn a_scalar_referred_to_often_is_bounded() {
        // One 1000-byte string referred to by each of 1000 entries.
        let mut s = vec![0x5f, 0x11, 0x03, 0xe8];
        s.extend_from_slice(&[b'y'; 1000]);
        let b = raw(&[array_of(1, 1000), s], 0);
        assert_eq!(parse(&b), Err(PlistRefused("expands too far")));
    }

    #[test]
    fn oversized_ascii_and_empty_are_refused() {
        assert_eq!(
            parse(&vec![b' '; MAX_BODY + 1]),
            Err(PlistRefused("too large"))
        );
        assert!(parse(b"{ model = \"AppleTV6,2\"; }").is_err());
        assert!(parse(b"bplist00").is_err());
        assert!(parse(b"bplist01( ( ( x ) ) )").is_err());
        assert!(parse(b"").is_err());
    }

    #[test]
    fn random_and_mutated_input_never_panics() {
        let mut r = StdRng::seed_from_u64(389);
        let good = binary(&info_reply());
        for i in 0..20_000 {
            let mut b = if i % 2 == 0 {
                good.clone()
            } else {
                let mut b = vec![0u8; r.gen_range(0..300)];
                r.fill_bytes(&mut b);
                if b.len() > 8 {
                    b[..8].copy_from_slice(b"bplist00");
                }
                b
            };
            for _ in 0..r.gen_range(1..6) {
                if b.is_empty() {
                    break;
                }
                let at = r.gen_range(0..b.len());
                b[at] = r.gen();
            }
            let _ = parse(&b);
        }
    }
}
