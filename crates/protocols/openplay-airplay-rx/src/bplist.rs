//! Binary plists from the network, bounded.
//!
//! The `plist` crate rejects reference cycles, but a binary plist may refer
//! to one object many times, so a few kilobytes can expand to gigabytes, and
//! dropping a deeply nested value recurses. [`parse`] walks the object table
//! first, without building anything, and refuses: a container referred to
//! twice, nesting deeper than [`MAX_DEPTH`], more than [`MAX_OBJECTS`]
//! objects, or more than [`MAX_EXPANDED`] bytes once every reference is
//! counted. Only then is the `plist` crate given the bytes.

use std::io::Cursor;

/// Bodies we parse are never larger than this.
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_DEPTH: usize = 8;
pub const MAX_OBJECTS: usize = 4096;
pub const MAX_EXPANDED: usize = 256 * 1024;

/// Why a binary plist was refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("refused binary plist: {0}")]
pub struct BplistError(&'static str);

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, &x| (a << 8) | u64::from(x))
}

struct Table<'a> {
    data: &'a [u8],
    offsets: Vec<usize>,
    ref_size: usize,
}

/// Kind and extent of one object: (`is_container`, child refs, own bytes).
enum Obj {
    Scalar(usize),
    Container(Vec<usize>),
}

impl Table<'_> {
    /// `marker` low nibble length, or the following int object.
    fn len_at(&self, at: usize) -> Result<(usize, usize), BplistError> {
        let m = *self.data.get(at).ok_or(BplistError("offset"))?;
        let n = (m & 0x0f) as usize;
        if n != 0x0f {
            return Ok((n, at + 1));
        }
        let im = *self.data.get(at + 1).ok_or(BplistError("length"))?;
        if im >> 4 != 1 {
            return Err(BplistError("length"));
        }
        let w = 1usize << (im & 0x0f);
        if w > 8 {
            return Err(BplistError("length"));
        }
        let b = self
            .data
            .get(at + 2..at + 2 + w)
            .ok_or(BplistError("length"))?;
        let n = usize::try_from(be(b)).map_err(|_| BplistError("length"))?;
        Ok((n, at + 2 + w))
    }

    fn object(&self, idx: usize) -> Result<Obj, BplistError> {
        let at = *self.offsets.get(idx).ok_or(BplistError("reference"))?;
        let m = *self.data.get(at).ok_or(BplistError("offset"))?;
        let fixed = |n: usize| -> Result<Obj, BplistError> {
            self.data.get(at..at + n).ok_or(BplistError("truncated"))?;
            Ok(Obj::Scalar(n))
        };
        match m >> 4 {
            0x0 => fixed(1),
            0x1 => fixed(1 + (1usize << (m & 0x0f).min(4))),
            0x2 => fixed(1 + (1usize << (m & 0x0f).min(4))),
            0x3 => fixed(9),
            0x8 => fixed(2 + (m & 0x0f) as usize),
            0x4..=0x6 => {
                let (n, start) = self.len_at(at)?;
                let bytes = if m >> 4 == 0x6 {
                    n.checked_mul(2)
                } else {
                    Some(n)
                }
                .ok_or(BplistError("length"))?;
                let end = start.checked_add(bytes).ok_or(BplistError("length"))?;
                self.data.get(start..end).ok_or(BplistError("truncated"))?;
                Ok(Obj::Scalar(end - at))
            }
            0xa | 0xc | 0xd => {
                let (n, start) = self.len_at(at)?;
                let count = if m >> 4 == 0xd {
                    n.checked_mul(2)
                } else {
                    Some(n)
                }
                .ok_or(BplistError("length"))?;
                if count > MAX_OBJECTS {
                    return Err(BplistError("too many entries"));
                }
                let mut refs = Vec::with_capacity(count);
                for i in 0..count {
                    let p = start + i * self.ref_size;
                    let b = self
                        .data
                        .get(p..p + self.ref_size)
                        .ok_or(BplistError("truncated"))?;
                    refs.push(usize::try_from(be(b)).map_err(|_| BplistError("reference"))?);
                }
                Ok(Obj::Container(refs))
            }
            _ => Err(BplistError("unknown object type")),
        }
    }
}

/// Check the shape, then parse.
pub fn parse(data: &[u8]) -> Result<plist::Value, BplistError> {
    check(data)?;
    plist::Value::from_reader(Cursor::new(data)).map_err(|_| BplistError("malformed"))
}

fn check(data: &[u8]) -> Result<(), BplistError> {
    if data.len() > MAX_BODY {
        return Err(BplistError("too large"));
    }
    if data.len() < 8 + 32 || &data[..6] != b"bplist" {
        return Err(BplistError("not a binary plist"));
    }
    let t = &data[data.len() - 32..];
    let off_size = t[6] as usize;
    let ref_size = t[7] as usize;
    let n = usize::try_from(be(&t[8..16])).map_err(|_| BplistError("count"))?;
    let top = usize::try_from(be(&t[16..24])).map_err(|_| BplistError("top"))?;
    let table_at = usize::try_from(be(&t[24..32])).map_err(|_| BplistError("table"))?;
    if !(1..=8).contains(&off_size) || !(1..=8).contains(&ref_size) {
        return Err(BplistError("trailer"));
    }
    if n == 0 || n > MAX_OBJECTS || top >= n {
        return Err(BplistError("object count"));
    }
    let table_len = n.checked_mul(off_size).ok_or(BplistError("table"))?;
    let table_end = table_at
        .checked_add(table_len)
        .ok_or(BplistError("table"))?;
    if table_end > data.len() - 32 {
        return Err(BplistError("table"));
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

    // Iterative walk from the top object, counting every reference.
    let mut container_seen = vec![false; n];
    let mut expanded = 0usize;
    let mut stack = vec![(top, 0usize)];
    while let Some((idx, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err(BplistError("too deep"));
        }
        match tab.object(idx)? {
            Obj::Scalar(bytes) => expanded = expanded.saturating_add(bytes),
            Obj::Container(refs) => {
                if std::mem::replace(&mut container_seen[idx], true) {
                    return Err(BplistError("container referred to twice"));
                }
                expanded = expanded.saturating_add(1 + refs.len());
                for r in refs {
                    stack.push((r, depth + 1));
                }
            }
        }
        if expanded > MAX_EXPANDED {
            return Err(BplistError("expands too far"));
        }
    }
    Ok(())
}

/// Serialise a value we built.
pub fn to_bytes(v: &plist::Value) -> Vec<u8> {
    let mut out = Vec::new();
    v.to_writer_binary(&mut out)
        .expect("writing to a Vec does not fail");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn ordinary_plists_round_trip() {
        let v = dict(&[
            ("method", Value::String("pin".into())),
            ("user", Value::String("AA:BB".into())),
            ("pk", Value::Data(vec![1; 256])),
            (
                "streams",
                Value::Array(vec![dict(&[("type", Value::Integer(110u64.into()))])]),
            ),
        ]);
        assert_eq!(parse(&to_bytes(&v)).unwrap(), v);
    }

    /// Hand-built: an array whose two entries refer to the same array, 20
    /// levels down: 2^20 leaves from a few hundred bytes.
    fn shared_reference_bomb(levels: usize) -> Vec<u8> {
        let mut objs: Vec<Vec<u8>> = vec![vec![0x5f, 0x10, 0x40]];
        objs[0].extend_from_slice(&[b'x'; 64]);
        for i in 1..=levels {
            objs.push(vec![0xa2, (i - 1) as u8, (i - 1) as u8]);
        }
        let mut out = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(out.len() as u16);
            out.extend_from_slice(o);
        }
        let table_at = out.len() as u64;
        for o in &offsets {
            out.extend_from_slice(&o.to_be_bytes());
        }
        let mut trailer = [0u8; 32];
        trailer[6] = 2;
        trailer[7] = 1;
        trailer[8..16].copy_from_slice(&(objs.len() as u64).to_be_bytes());
        trailer[16..24].copy_from_slice(&(levels as u64).to_be_bytes());
        trailer[24..32].copy_from_slice(&table_at.to_be_bytes());
        out.extend_from_slice(&trailer);
        out
    }

    #[test]
    fn shared_containers_are_refused() {
        // Shallow enough that only the sharing is wrong.
        assert_eq!(
            check(&shared_reference_bomb(5)),
            Err(BplistError("container referred to twice"))
        );
        // 2^20 leaves from under 500 bytes: refused one way or the other.
        let b = shared_reference_bomb(20);
        assert!(b.len() < 500);
        assert!(check(&b).is_err());
    }

    #[test]
    fn a_scalar_referred_to_often_is_bounded() {
        // One 1000-byte string referred to by every entry of a big array.
        let mut objs: Vec<Vec<u8>> = vec![{
            let mut s = vec![0x5f, 0x11, 0x03, 0xe8];
            s.extend_from_slice(&[b'y'; 1000]);
            s
        }];
        let mut arr = vec![0xaf, 0x11, 0x03, 0xe8];
        arr.extend_from_slice(&[0u8; 1000]);
        objs.push(arr);
        let mut out = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for o in &objs {
            offsets.push(out.len() as u16);
            out.extend_from_slice(o);
        }
        let table_at = out.len() as u64;
        for o in &offsets {
            out.extend_from_slice(&o.to_be_bytes());
        }
        let mut trailer = [0u8; 32];
        trailer[6] = 2;
        trailer[7] = 1;
        trailer[8..16].copy_from_slice(&2u64.to_be_bytes());
        trailer[16..24].copy_from_slice(&1u64.to_be_bytes());
        trailer[24..32].copy_from_slice(&table_at.to_be_bytes());
        out.extend_from_slice(&trailer);
        assert_eq!(check(&out), Err(BplistError("expands too far")));
    }

    #[test]
    fn deep_nesting_is_refused() {
        let mut v = Value::String("x".into());
        for _ in 0..(MAX_DEPTH + 2) {
            v = Value::Array(vec![v]);
        }
        assert_eq!(parse(&to_bytes(&v)), Err(BplistError("too deep")));
    }

    #[test]
    fn random_and_mutated_input_never_panics() {
        let mut r = StdRng::seed_from_u64(50);
        let good = to_bytes(&dict(&[
            ("epk", Value::Data(vec![3; 32])),
            ("authTag", Value::Data(vec![4; 16])),
            (
                "streams",
                Value::Array(vec![dict(&[("type", Value::Integer(96u64.into()))])]),
            ),
        ]));
        for i in 0..30_000 {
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

    #[test]
    fn oversized_and_non_binary_are_refused() {
        assert!(parse(&vec![0u8; MAX_BODY + 1]).is_err());
        assert!(parse(b"<?xml version=\"1.0\"?><plist></plist>").is_err());
        assert!(parse(b"").is_err());
    }
}
