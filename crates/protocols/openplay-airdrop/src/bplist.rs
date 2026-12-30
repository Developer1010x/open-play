//! Our own reader for the binary property list of `/Ask`, written from the
//! format's public description (the comment at the top of Apple's open
//! `CFBinaryPList.c`). It exists because the body comes from a stranger
//! before any consent: a few kilobytes whose arrays name the same object
//! again and again would unfold into gigabytes in a reader that builds the
//! whole tree. Here every object visited, however it was reached, counts
//! against a fixed budget, and so do the bytes of every string copied.
//!
//! Only what `/Ask` needs is kept: dictionaries, lists, strings and flags.
//! Numbers, data and dates are stepped over without being copied.

/// Objects one body may unfold into, counted each time one is reached.
pub const MAX_NODES: usize = 4096;
/// Lists and dictionaries inside one another.
pub const MAX_DEPTH: usize = 8;

/// The body is not a binary property list this reader takes. Holds nothing
/// of the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

/// One object of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dict(Vec<(String, Node)>),
    Array(Vec<Node>),
    String(String),
    Bool(bool),
    /// A number, data, a date or another thing `/Ask` does not use.
    Other,
}

impl Node {
    /// The value of `key`, if this is a dictionary that has it.
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Node::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Node]> {
        match self {
            Node::Array(a) => Some(a),
            _ => None,
        }
    }
}

struct Reader<'a> {
    body: &'a [u8],
    offset_size: usize,
    ref_size: usize,
    objects: usize,
    table: usize,
    /// Objects that may still be visited.
    nodes: usize,
    /// String bytes that may still be copied.
    bytes: usize,
}

fn be(bytes: &[u8]) -> Result<usize, Malformed> {
    if bytes.len() > 8 {
        return Err(Malformed);
    }
    let mut n: u64 = 0;
    for b in bytes {
        n = (n << 8) | u64::from(*b);
    }
    usize::try_from(n).map_err(|_| Malformed)
}

impl<'a> Reader<'a> {
    fn slice(&self, start: usize, len: usize) -> Result<&'a [u8], Malformed> {
        let end = start.checked_add(len).ok_or(Malformed)?;
        // Objects live between the header and the offset table.
        if start < 8 || end > self.table {
            return Err(Malformed);
        }
        Ok(&self.body[start..end])
    }

    /// The length of the object at `at` and where its content starts. A
    /// length of 15 or more is written as an integer object after the marker.
    fn length(&self, at: usize, low: u8) -> Result<(usize, usize), Malformed> {
        if low != 0x0f {
            return Ok((usize::from(low), at + 1));
        }
        let marker = self.slice(at + 1, 1)?[0];
        if marker >> 4 != 0x1 || marker & 0x0f > 3 {
            return Err(Malformed);
        }
        let size = 1usize << (marker & 0x0f);
        Ok((be(self.slice(at + 2, size)?)?, at + 2 + size))
    }

    /// The numbers of the `count` objects listed from `start`.
    fn refs(&self, start: usize, count: usize) -> Result<Vec<usize>, Malformed> {
        let len = count.checked_mul(self.ref_size).ok_or(Malformed)?;
        self.slice(start, len)?
            .chunks(self.ref_size)
            .map(be)
            .collect()
    }

    fn object(&mut self, index: usize, depth: usize) -> Result<Node, Malformed> {
        if index >= self.objects || depth > MAX_DEPTH || self.nodes == 0 {
            return Err(Malformed);
        }
        self.nodes -= 1;
        let entry = self.table + index * self.offset_size;
        let at = be(&self.body[entry..entry + self.offset_size])?;
        let marker = self.slice(at, 1)?[0];
        let low = marker & 0x0f;
        match marker >> 4 {
            0x0 => Ok(match low {
                0x8 => Node::Bool(false),
                0x9 => Node::Bool(true),
                _ => Node::Other,
            }),
            // Integer, real, date, data, UID: not used, not copied.
            0x1 | 0x2 | 0x3 | 0x4 | 0x8 => Ok(Node::Other),
            0x5 => {
                let (len, start) = self.length(at, low)?;
                let text = self.slice(start, len)?;
                self.bytes = self.bytes.checked_sub(len).ok_or(Malformed)?;
                if !text.is_ascii() {
                    return Err(Malformed);
                }
                Ok(Node::String(String::from_utf8_lossy(text).into_owned()))
            }
            0x6 => {
                let (len, start) = self.length(at, low)?;
                let raw = self.slice(start, len.checked_mul(2).ok_or(Malformed)?)?;
                self.bytes = self.bytes.checked_sub(raw.len()).ok_or(Malformed)?;
                let units = raw.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]]));
                char::decode_utf16(units)
                    .collect::<Result<String, _>>()
                    .map(Node::String)
                    .map_err(|_| Malformed)
            }
            0xa => {
                let (len, start) = self.length(at, low)?;
                if len > self.nodes {
                    return Err(Malformed);
                }
                let mut items = Vec::with_capacity(len);
                for r in self.refs(start, len)? {
                    items.push(self.object(r, depth + 1)?);
                }
                Ok(Node::Array(items))
            }
            0xd => {
                let (len, start) = self.length(at, low)?;
                if len > self.nodes / 2 {
                    return Err(Malformed);
                }
                let keys = self.refs(start, len)?;
                let values = self.refs(start + len * self.ref_size, len)?;
                let mut pairs = Vec::with_capacity(len);
                for (k, v) in keys.into_iter().zip(values) {
                    let Node::String(key) = self.object(k, depth + 1)? else {
                        return Err(Malformed);
                    };
                    pairs.push((key, self.object(v, depth + 1)?));
                }
                Ok(Node::Dict(pairs))
            }
            _ => Err(Malformed),
        }
    }
}

/// Reads a whole `bplist00` body. The work and the memory are bounded by
/// [`MAX_NODES`] and by twice the body's own length, whatever the body says.
pub fn parse(body: &[u8]) -> Result<Node, Malformed> {
    if body.len() < 8 + 32 || !body.starts_with(b"bplist00") {
        return Err(Malformed);
    }
    // The last 32 bytes: 6 unused, the size of an offset, the size of an
    // object number, then three 8-byte numbers: how many objects, which one
    // is the top, where the offset table starts.
    let trailer = &body[body.len() - 32..];
    let offset_size = usize::from(trailer[6]);
    let ref_size = usize::from(trailer[7]);
    let objects = be(&trailer[8..16])?;
    let top = be(&trailer[16..24])?;
    let table = be(&trailer[24..32])?;
    if !(1..=8).contains(&offset_size) || !(1..=8).contains(&ref_size) {
        return Err(Malformed);
    }
    let table_len = objects.checked_mul(offset_size).ok_or(Malformed)?;
    let table_end = table.checked_add(table_len).ok_or(Malformed)?;
    if table < 8 || table_end > body.len() - 32 {
        return Err(Malformed);
    }
    Reader {
        body,
        offset_size,
        ref_size,
        objects,
        table,
        nodes: MAX_NODES,
        bytes: body.len() * 2,
    }
    .object(top, 0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A body of a few kilobytes that names the same list again and again:
    /// `levels` lists of `n` entries inside one another, `n` to the power of
    /// `levels` strings in all once unfolded.
    pub(crate) fn bomb(levels: usize, n: usize) -> Vec<u8> {
        let mut out = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        // Object 0: a dictionary { "k": list 1 }. The key is the last object.
        offsets.push(out.len());
        out.push(0xd1);
        out.extend_from_slice(&((levels + 1) as u16).to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        for level in 1..=levels {
            offsets.push(out.len());
            out.extend_from_slice(&[0xaf, 0x11]);
            out.extend_from_slice(&(n as u16).to_be_bytes());
            for _ in 0..n {
                out.extend_from_slice(&((level + 1) as u16).to_be_bytes());
            }
        }
        offsets.push(out.len());
        out.extend_from_slice(&[0x51, b'k']);
        let table = out.len();
        for o in &offsets {
            out.extend_from_slice(&(*o as u32).to_be_bytes());
        }
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 4, 2]);
        out.extend_from_slice(&(offsets.len() as u64).to_be_bytes());
        out.extend_from_slice(&0u64.to_be_bytes());
        out.extend_from_slice(&(table as u64).to_be_bytes());
        out
    }

    fn written(value: plist::Value) -> Vec<u8> {
        let mut out = Vec::new();
        value.to_writer_binary(&mut out).unwrap();
        out
    }

    #[test]
    fn it_reads_what_the_plist_crate_writes() {
        let mut inner = plist::Dictionary::new();
        inner.insert("flag".into(), plist::Value::Boolean(true));
        inner.insert("off".into(), plist::Value::Boolean(false));
        inner.insert("n".into(), plist::Value::Integer(7.into()));
        inner.insert("d".into(), plist::Value::Data(vec![1, 2, 3]));
        let long = "x".repeat(300);
        let mut top = plist::Dictionary::new();
        top.insert("ascii".into(), plist::Value::String("plain".into()));
        top.insert("wide".into(), plist::Value::String("Zoë's 📱".into()));
        top.insert("long".into(), plist::Value::String(long.clone()));
        top.insert(
            "list".into(),
            plist::Value::Array(vec![
                plist::Value::Dictionary(inner),
                plist::Value::String("two".into()),
            ]),
        );
        let node = parse(&written(plist::Value::Dictionary(top))).unwrap();
        assert_eq!(node.get("ascii").and_then(Node::as_str), Some("plain"));
        assert_eq!(node.get("wide").and_then(Node::as_str), Some("Zoë's 📱"));
        assert_eq!(node.get("long").and_then(Node::as_str), Some(&long[..]));
        let list = node.get("list").and_then(Node::as_array).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].get("flag").and_then(Node::as_bool), Some(true));
        assert_eq!(list[0].get("off").and_then(Node::as_bool), Some(false));
        assert_eq!(list[0].get("n"), Some(&Node::Other));
        assert_eq!(list[0].get("d"), Some(&Node::Other));
        assert_eq!(list[1].as_str(), Some("two"));
        assert_eq!(node.get("missing"), None);
    }

    #[test]
    fn a_body_that_unfolds_is_refused_within_the_budget() {
        // 400 * 400 * 400 strings from 2.5 kB.
        let body = bomb(3, 400);
        assert!(body.len() < 3000);
        let started = std::time::Instant::now();
        assert_eq!(parse(&body), Err(Malformed));
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        // A small one of the same shape is still read.
        assert!(parse(&bomb(2, 10)).is_ok());
        // Deeper than allowed, though tiny.
        assert_eq!(parse(&bomb(MAX_DEPTH + 1, 1)), Err(Malformed));
    }

    #[test]
    fn a_list_that_holds_itself_is_refused() {
        let mut body = bomb(1, 3);
        // Point the list's entries at the list itself (object 1).
        let at = 8 + 5 + 4;
        for i in 0..3 {
            body[at + i * 2..at + i * 2 + 2].copy_from_slice(&1u16.to_be_bytes());
        }
        assert_eq!(parse(&body), Err(Malformed));
    }

    #[test]
    fn every_cut_and_every_changed_byte_is_an_answer_never_a_panic() {
        let mut top = plist::Dictionary::new();
        top.insert("name".into(), plist::Value::String("Zoë".into()));
        top.insert(
            "list".into(),
            plist::Value::Array(vec![plist::Value::String("a".repeat(20))]),
        );
        let good = written(plist::Value::Dictionary(top));
        assert!(parse(&good).is_ok());
        for cut in 0..good.len() {
            let _ = parse(&good[..cut]);
        }
        for at in 0..good.len() {
            for value in [0x00, 0x0f, 0x5f, 0x6f, 0xaf, 0xdf, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = parse(&bad);
            }
        }
    }
}
