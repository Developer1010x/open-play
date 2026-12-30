//! IPP messages: encode and decode, in the shapes of RFC 8010.
//!
//! A message is an 8-byte header (version, operation or status, request id),
//! then attribute groups, then the end-of-attributes tag; the document, if
//! any, follows and is never looked at here. Every number in this file (tags,
//! operations, status codes) is written from memory of RFC 8010 and RFC 8011
//! and was not checked online.
//!
//! Decoding is bounded: [`MAX_SECTION`] bytes and [`MAX_ATTRIBUTES`] values.
//! A collection is kept flat: its begin, member-name and end records become
//! further values of the attribute that opened it, which is enough to skip it.

use std::fmt;

use thiserror::Error;

/// Longest header plus attribute section accepted, in bytes.
pub const MAX_SECTION: usize = 64 * 1024;
/// Most records accepted in one message: values (first and additional ones)
/// and group tags together, so that a message of nothing but group tags
/// cannot make 64 KiB of empty groups.
pub const MAX_ATTRIBUTES: usize = 256;

const HEADER: usize = 8;

/// Delimiter and value tags.
pub mod tag {
    pub const OPERATION: u8 = 0x01;
    pub const JOB: u8 = 0x02;
    pub const END: u8 = 0x03;
    pub const PRINTER: u8 = 0x04;
    pub const UNSUPPORTED: u8 = 0x05;

    pub const NO_VALUE: u8 = 0x13;
    pub const INTEGER: u8 = 0x21;
    pub const BOOLEAN: u8 = 0x22;
    pub const ENUM: u8 = 0x23;
    pub const RESOLUTION: u8 = 0x32;
    pub const RANGE: u8 = 0x33;
    pub const TEXT_WITH_LANGUAGE: u8 = 0x35;
    pub const NAME_WITH_LANGUAGE: u8 = 0x36;
    pub const TEXT: u8 = 0x41;
    pub const NAME: u8 = 0x42;
    pub const KEYWORD: u8 = 0x44;
    pub const URI: u8 = 0x45;
    pub const URI_SCHEME: u8 = 0x46;
    pub const CHARSET: u8 = 0x47;
    pub const LANGUAGE: u8 = 0x48;
    pub const MIME: u8 = 0x49;
    /// "The real tag is in the next four bytes". Refused.
    pub const EXTENSION: u8 = 0x7f;
}

/// Operation ids.
pub mod op {
    pub const PRINT_JOB: u16 = 0x0002;
    pub const VALIDATE_JOB: u16 = 0x0004;
    pub const CREATE_JOB: u16 = 0x0005;
    pub const SEND_DOCUMENT: u16 = 0x0006;
    pub const CANCEL_JOB: u16 = 0x0008;
    pub const GET_JOB_ATTRIBUTES: u16 = 0x0009;
    pub const GET_JOBS: u16 = 0x000a;
    pub const GET_PRINTER_ATTRIBUTES: u16 = 0x000b;

    /// The name of an operation this crate knows, for a log or the probe.
    pub fn name(code: u16) -> Option<&'static str> {
        Some(match code {
            PRINT_JOB => "Print-Job",
            0x0003 => "Print-URI",
            VALIDATE_JOB => "Validate-Job",
            CREATE_JOB => "Create-Job",
            SEND_DOCUMENT => "Send-Document",
            0x0007 => "Send-URI",
            CANCEL_JOB => "Cancel-Job",
            GET_JOB_ATTRIBUTES => "Get-Job-Attributes",
            GET_JOBS => "Get-Jobs",
            GET_PRINTER_ATTRIBUTES => "Get-Printer-Attributes",
            _ => return None,
        })
    }
}

/// Status codes.
pub mod status {
    pub const OK: u16 = 0x0000;
    pub const BAD_REQUEST: u16 = 0x0400;
    pub const NOT_POSSIBLE: u16 = 0x0404;
    pub const NOT_FOUND: u16 = 0x0406;
    pub const FORMAT_NOT_SUPPORTED: u16 = 0x040a;
    pub const COMPRESSION_NOT_SUPPORTED: u16 = 0x040f;
    pub const INTERNAL_ERROR: u16 = 0x0500;
    pub const OPERATION_NOT_SUPPORTED: u16 = 0x0501;
    pub const VERSION_NOT_SUPPORTED: u16 = 0x0503;
    pub const NOT_ACCEPTING_JOBS: u16 = 0x0506;
    pub const BUSY: u16 = 0x0507;
    pub const JOB_CANCELED: u16 = 0x0508;
}

/// Why a message was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AttrError {
    #[error("the attribute section is longer than {MAX_SECTION} bytes")]
    TooLong,
    #[error("more than {MAX_ATTRIBUTES} attribute values and groups")]
    TooMany,
    #[error("the attribute section ends early")]
    Truncated,
    #[error("a reserved or extension tag")]
    BadTag,
    #[error("an attribute outside a group, or a further value with no attribute")]
    Misplaced,
    #[error("an attribute name that is not printable ASCII")]
    BadName,
}

/// One value: its tag and its bytes as sent.
#[derive(Clone, PartialEq, Eq)]
pub struct Value {
    pub tag: u8,
    pub data: Vec<u8>,
}

/// A number, a boolean, a keyword, a URI, a charset, a language or a MIME
/// type is shown. Anything else, a name or a text above all, is shown as its
/// tag and length only: a job name or a user name must not reach a log or a
/// panic message through `{:?}`.
impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = match self.tag {
            tag::INTEGER | tag::ENUM => self.as_i32().map(|n| n.to_string()),
            tag::BOOLEAN => self.data.first().map(|b| (*b != 0).to_string()),
            tag::KEYWORD
            | tag::URI
            | tag::URI_SCHEME
            | tag::CHARSET
            | tag::LANGUAGE
            | tag::MIME => self.as_str().map(|s| format!("{s:?}")),
            _ => None,
        };
        match shown {
            Some(shown) => f.write_str(&shown),
            None => write!(f, "<tag 0x{:02x}, {} bytes>", self.tag, self.data.len()),
        }
    }
}

impl Value {
    fn bytes(tag: u8, data: &[u8]) -> Self {
        Self {
            tag,
            data: data.to_vec(),
        }
    }

    pub fn integer(n: i32) -> Self {
        Self::bytes(tag::INTEGER, &n.to_be_bytes())
    }

    pub fn enumeration(n: i32) -> Self {
        Self::bytes(tag::ENUM, &n.to_be_bytes())
    }

    pub fn boolean(b: bool) -> Self {
        Self::bytes(tag::BOOLEAN, &[u8::from(b)])
    }

    pub fn range(low: i32, high: i32) -> Self {
        let mut data = low.to_be_bytes().to_vec();
        data.extend_from_slice(&high.to_be_bytes());
        Self {
            tag: tag::RANGE,
            data,
        }
    }

    /// Dots per inch, the same across and along the feed.
    pub fn resolution_dpi(dpi: i32) -> Self {
        let mut data = dpi.to_be_bytes().to_vec();
        data.extend_from_slice(&dpi.to_be_bytes());
        data.push(3); // units: dots per inch
        Self {
            tag: tag::RESOLUTION,
            data,
        }
    }

    pub fn no_value() -> Self {
        Self::bytes(tag::NO_VALUE, &[])
    }

    pub fn text(s: &str) -> Self {
        Self::bytes(tag::TEXT, s.as_bytes())
    }

    pub fn name(s: &str) -> Self {
        Self::bytes(tag::NAME, s.as_bytes())
    }

    pub fn keyword(s: &str) -> Self {
        Self::bytes(tag::KEYWORD, s.as_bytes())
    }

    pub fn uri(s: &str) -> Self {
        Self::bytes(tag::URI, s.as_bytes())
    }

    pub fn uri_scheme(s: &str) -> Self {
        Self::bytes(tag::URI_SCHEME, s.as_bytes())
    }

    pub fn charset(s: &str) -> Self {
        Self::bytes(tag::CHARSET, s.as_bytes())
    }

    pub fn language(s: &str) -> Self {
        Self::bytes(tag::LANGUAGE, s.as_bytes())
    }

    pub fn mime(s: &str) -> Self {
        Self::bytes(tag::MIME, s.as_bytes())
    }

    /// The value of an integer or an enum.
    pub fn as_i32(&self) -> Option<i32> {
        if !matches!(self.tag, tag::INTEGER | tag::ENUM) {
            return None;
        }
        Some(i32::from_be_bytes(self.data.as_slice().try_into().ok()?))
    }

    /// The text of a string value (text, name, keyword, URI, charset,
    /// language, MIME type), if it is UTF-8. For the "with language" forms,
    /// the text part.
    pub fn as_str(&self) -> Option<&str> {
        let bytes = match self.tag {
            tag::TEXT..=tag::MIME => self.data.as_slice(),
            tag::TEXT_WITH_LANGUAGE | tag::NAME_WITH_LANGUAGE => {
                // language length, language, text length, text
                let d = self.data.as_slice();
                let lang = usize::from(u16::from_be_bytes([*d.first()?, *d.get(1)?]));
                let at = 2 + lang;
                let len = usize::from(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]));
                d.get(at + 2..at + 2 + len)?
            }
            _ => return None,
        };
        std::str::from_utf8(bytes).ok()
    }
}

/// A named attribute with one or more values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub values: Vec<Value>,
}

impl Attr {
    pub fn new(name: &str, value: Value) -> Self {
        Self::many(name, vec![value])
    }

    /// `values` must not be empty: an attribute with no value cannot be sent.
    pub fn many(name: &str, values: Vec<Value>) -> Self {
        debug_assert!(!values.is_empty());
        Self {
            name: name.to_string(),
            values,
        }
    }
}

/// A group of attributes under one delimiter tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub tag: u8,
    pub attrs: Vec<Attr>,
}

/// A request or a response, without its document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub version: [u8; 2],
    /// The operation id of a request, the status code of a response.
    pub code: u16,
    pub request_id: u32,
    pub groups: Vec<Group>,
}

impl Message {
    /// A request or response with only the two attributes every message
    /// starts with: UTF-8 and English.
    pub fn new(version: [u8; 2], code: u16, request_id: u32) -> Self {
        Self {
            version,
            code,
            request_id,
            groups: vec![Group {
                tag: tag::OPERATION,
                attrs: vec![
                    Attr::new("attributes-charset", Value::charset("utf-8")),
                    Attr::new("attributes-natural-language", Value::language("en")),
                ],
            }],
        }
    }

    /// Adds an attribute to the last group.
    pub fn push(&mut self, attr: Attr) {
        if let Some(group) = self.groups.last_mut() {
            group.attrs.push(attr);
        }
    }

    /// Starts a new group.
    pub fn group(&mut self, tag: u8, attrs: Vec<Attr>) {
        self.groups.push(Group { tag, attrs });
    }

    /// The first attribute called `name` in a group with `group_tag`.
    pub fn get(&self, group_tag: u8, name: &str) -> Option<&Attr> {
        self.groups
            .iter()
            .filter(|g| g.tag == group_tag)
            .flat_map(|g| &g.attrs)
            .find(|a| a.name == name)
    }

    /// The first value of an operation attribute, as text.
    pub fn op_str(&self, name: &str) -> Option<&str> {
        self.get(tag::OPERATION, name)?.values.first()?.as_str()
    }

    /// The first value of an operation attribute, as a number.
    pub fn op_i32(&self, name: &str) -> Option<i32> {
        self.get(tag::OPERATION, name)?.values.first()?.as_i32()
    }

    /// The bytes to send. A name or value longer than 65535 bytes is cut
    /// there; nothing this crate sends is that long.
    pub fn encode(&self) -> Vec<u8> {
        fn put(out: &mut Vec<u8>, bytes: &[u8]) {
            let len = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&bytes[..usize::from(len)]);
        }
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(&self.version);
        out.extend_from_slice(&self.code.to_be_bytes());
        out.extend_from_slice(&self.request_id.to_be_bytes());
        for group in &self.groups {
            out.push(group.tag);
            for attr in &group.attrs {
                for (i, value) in attr.values.iter().enumerate() {
                    out.push(value.tag);
                    // A further value of the same attribute has an empty name.
                    put(&mut out, if i == 0 { attr.name.as_bytes() } else { b"" });
                    put(&mut out, &value.data);
                }
            }
        }
        out.push(tag::END);
        out
    }

    /// Decodes a complete header and attribute section: `bytes` must end with
    /// the end-of-attributes tag, as [`Scanner::advance`] reports it.
    pub fn decode(bytes: &[u8]) -> Result<Self, AttrError> {
        let header = bytes.get(..HEADER).ok_or(AttrError::Truncated)?;
        let mut msg = Self {
            version: [header[0], header[1]],
            code: u16::from_be_bytes([header[2], header[3]]),
            request_id: u32::from_be_bytes([header[4], header[5], header[6], header[7]]),
            groups: Vec::new(),
        };
        let mut pos = HEADER;
        let mut count = 0;
        loop {
            match record(bytes, pos)? {
                None => return Err(AttrError::Truncated),
                Some(Record::End) => return Ok(msg),
                Some(Record::Group(tag)) => {
                    count += 1;
                    if count > MAX_ATTRIBUTES {
                        return Err(AttrError::TooMany);
                    }
                    msg.groups.push(Group {
                        tag,
                        attrs: Vec::new(),
                    });
                    pos += 1;
                }
                Some(Record::Value { name, value, next }) => {
                    count += 1;
                    if count > MAX_ATTRIBUTES {
                        return Err(AttrError::TooMany);
                    }
                    let attrs = &mut msg.groups.last_mut().ok_or(AttrError::Misplaced)?.attrs;
                    let value = Value {
                        tag: bytes[pos],
                        data: value.to_vec(),
                    };
                    if name.is_empty() {
                        let last = attrs.last_mut().ok_or(AttrError::Misplaced)?;
                        last.values.push(value);
                    } else {
                        if !name.iter().all(|b| b.is_ascii_graphic()) {
                            return Err(AttrError::BadName);
                        }
                        attrs.push(Attr {
                            name: String::from_utf8_lossy(name).into_owned(),
                            values: vec![value],
                        });
                    }
                    pos = next;
                }
            }
        }
    }
}

enum Record<'a> {
    End,
    Group(u8),
    Value {
        name: &'a [u8],
        value: &'a [u8],
        next: usize,
    },
}

/// The record that starts at `pos`, or `None` if `bytes` ends inside it.
fn record(bytes: &[u8], pos: usize) -> Result<Option<Record<'_>>, AttrError> {
    if pos >= MAX_SECTION {
        return Err(AttrError::TooLong);
    }
    let Some(&tag) = bytes.get(pos) else {
        return Ok(None);
    };
    match tag {
        tag::END => return Ok(Some(Record::End)),
        0x00 | tag::EXTENSION | 0x80.. => return Err(AttrError::BadTag),
        0x01..=0x0f => return Ok(Some(Record::Group(tag))),
        _ => {}
    }
    let len_at = |at: usize| -> Option<usize> {
        let b = bytes.get(at..at + 2)?;
        Some(usize::from(u16::from_be_bytes([b[0], b[1]])))
    };
    // The lengths are checked against the limit before the bytes are there,
    // so a record that could never fit is refused at once.
    let over = |end: usize| end > MAX_SECTION;
    let name_at = pos + 3;
    let Some(name_len) = len_at(pos + 1) else {
        return Ok(None);
    };
    let value_len_at = name_at + name_len;
    if over(value_len_at + 2) {
        return Err(AttrError::TooLong);
    }
    let Some(value_len) = len_at(value_len_at) else {
        return Ok(None);
    };
    let value_at = value_len_at + 2;
    let next = value_at + value_len;
    if over(next) {
        return Err(AttrError::TooLong);
    }
    if bytes.len() < next {
        return Ok(None);
    }
    Ok(Some(Record::Value {
        name: &bytes[name_at..value_len_at],
        value: &bytes[value_at..next],
        next,
    }))
}

/// Finds where the attribute section ends while its bytes are still arriving,
/// without looking at any byte twice.
#[derive(Debug)]
pub struct Scanner {
    pos: usize,
    count: usize,
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

impl Scanner {
    pub fn new() -> Self {
        Self {
            pos: HEADER,
            count: 0,
        }
    }

    /// `bytes` is everything read so far, from the first byte of the message.
    /// `Some(n)`: the header and attributes are `bytes[..n]` and the document
    /// starts at `n`. `None`: read more and call again.
    pub fn advance(&mut self, bytes: &[u8]) -> Result<Option<usize>, AttrError> {
        if bytes.len() < HEADER {
            return Ok(None);
        }
        loop {
            match record(bytes, self.pos)? {
                None => return Ok(None),
                Some(Record::End) => return Ok(Some(self.pos + 1)),
                Some(Record::Group(_)) => {
                    self.count += 1;
                    if self.count > MAX_ATTRIBUTES {
                        return Err(AttrError::TooMany);
                    }
                    self.pos += 1;
                }
                Some(Record::Value { next, .. }) => {
                    self.count += 1;
                    if self.count > MAX_ATTRIBUTES {
                        return Err(AttrError::TooMany);
                    }
                    self.pos = next;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Message {
        let mut m = Message::new([2, 0], op::PRINT_JOB, 7);
        m.push(Attr::new("printer-uri", Value::uri("ipp://h/ipp/print")));
        m.push(Attr::new("job-name", Value::name("Holiday.pdf")));
        m.push(Attr::many(
            "requested-attributes",
            vec![Value::keyword("all"), Value::keyword("media-col-database")],
        ));
        m.group(
            tag::JOB,
            vec![
                Attr::new("copies", Value::integer(1)),
                Attr::new("fit", Value::boolean(true)),
                Attr::new("sides", Value::keyword("one-sided")),
            ],
        );
        m
    }

    #[test]
    fn a_message_survives_encode_and_decode() {
        let m = sample();
        let bytes = m.encode();
        assert_eq!(Scanner::new().advance(&bytes), Ok(Some(bytes.len())));
        let back = Message::decode(&bytes).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.op_str("job-name"), Some("Holiday.pdf"));
        assert_eq!(
            back.get(tag::JOB, "copies").unwrap().values[0].as_i32(),
            Some(1)
        );
        assert_eq!(back.op_i32("job-name"), None);
    }

    #[test]
    fn the_exact_bytes_of_a_small_request() {
        let mut m = Message {
            version: [1, 1],
            code: op::GET_PRINTER_ATTRIBUTES,
            request_id: 1,
            groups: Vec::new(),
        };
        m.group(tag::OPERATION, vec![Attr::new("a", Value::integer(258))]);
        assert_eq!(
            m.encode(),
            [1, 1, 0, 0x0b, 0, 0, 0, 1, 0x01, 0x21, 0, 1, b'a', 0, 4, 0, 0, 1, 2, 0x03]
        );
    }

    #[test]
    fn the_scanner_finds_the_end_one_byte_at_a_time() {
        let mut bytes = sample().encode();
        let end = bytes.len();
        bytes.extend_from_slice(b"%PDF-1.7 the document");
        let mut scanner = Scanner::new();
        for n in 0..end {
            assert_eq!(scanner.advance(&bytes[..n]), Ok(None), "at {n}");
        }
        assert_eq!(scanner.advance(&bytes[..end]), Ok(Some(end)));
        assert_eq!(Scanner::new().advance(&bytes), Ok(Some(end)));
    }

    #[test]
    fn a_cut_message_is_not_decoded() {
        let bytes = sample().encode();
        for n in 0..bytes.len() {
            assert_eq!(Message::decode(&bytes[..n]), Err(AttrError::Truncated));
        }
    }

    fn with_records(records: &[u8]) -> Vec<u8> {
        let mut bytes = vec![2, 0, 0, 2, 0, 0, 0, 1];
        bytes.extend_from_slice(records);
        bytes
    }

    fn both(bytes: &[u8]) -> (Result<Option<usize>, AttrError>, Result<Message, AttrError>) {
        (Scanner::new().advance(bytes), Message::decode(bytes))
    }

    #[test]
    fn more_values_than_the_limit_are_refused() {
        let mut records = vec![tag::OPERATION];
        for _ in 0..=MAX_ATTRIBUTES {
            records.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 0]);
        }
        records.push(tag::END);
        let (scan, decode) = both(&with_records(&records));
        assert_eq!(scan, Err(AttrError::TooMany));
        assert_eq!(decode, Err(AttrError::TooMany));
    }

    #[test]
    fn further_values_count_towards_the_limit() {
        let mut records = vec![tag::OPERATION, tag::INTEGER, 0, 1, b'a', 0, 0];
        for _ in 0..MAX_ATTRIBUTES {
            records.extend_from_slice(&[tag::INTEGER, 0, 0, 0, 0]);
        }
        records.push(tag::END);
        assert_eq!(both(&with_records(&records)).0, Err(AttrError::TooMany));
    }

    #[test]
    fn a_section_longer_than_the_limit_is_refused() {
        // 65 values of 1000 bytes: over 64 KiB before any end tag.
        let mut records = vec![tag::OPERATION];
        for _ in 0..66 {
            records.extend_from_slice(&[tag::TEXT, 0, 1, b'a', 0x03, 0xe8]);
            records.extend_from_slice(&[b'x'; 1000]);
        }
        records.push(tag::END);
        let (scan, decode) = both(&with_records(&records));
        assert_eq!(scan, Err(AttrError::TooLong));
        assert_eq!(decode, Err(AttrError::TooLong));
    }

    #[test]
    fn a_length_that_cannot_fit_is_refused_before_its_bytes_arrive() {
        let mut records = vec![tag::OPERATION];
        records.extend_from_slice(&[tag::TEXT, 0, 1, b'a', 0xea, 0x60]);
        records.extend_from_slice(&[b'x'; 0xea60]);
        assert_eq!(Scanner::new().advance(&with_records(&records)), Ok(None));
        // Only the start of the second value is here.
        records.extend_from_slice(&[tag::TEXT, 0, 1, b'b', 0xff, 0xff]);
        assert_eq!(
            Scanner::new().advance(&with_records(&records)),
            Err(AttrError::TooLong)
        );
    }

    #[test]
    fn groups_alone_cannot_pass_the_limit() {
        let bytes = with_records(&vec![tag::OPERATION; MAX_SECTION]);
        assert_eq!(Scanner::new().advance(&bytes), Err(AttrError::TooMany));
    }

    #[test]
    fn group_tags_count_towards_the_limit() {
        let mut records = vec![tag::OPERATION; MAX_ATTRIBUTES + 1];
        records.push(tag::END);
        let (scan, decode) = both(&with_records(&records));
        assert_eq!(scan, Err(AttrError::TooMany));
        assert_eq!(decode, Err(AttrError::TooMany));
        // Groups and values together.
        let mut records = Vec::new();
        for _ in 0..=MAX_ATTRIBUTES / 2 {
            records.extend_from_slice(&[tag::OPERATION, tag::INTEGER, 0, 1, b'a', 0, 0]);
        }
        records.push(tag::END);
        assert_eq!(both(&with_records(&records)).0, Err(AttrError::TooMany));
    }

    #[test]
    fn reserved_and_extension_tags_are_refused() {
        for bad in [0x00, tag::EXTENSION, 0x80, 0xff] {
            let records = [tag::OPERATION, bad, 0, 1, b'a', 0, 0, tag::END];
            let (scan, decode) = both(&with_records(&records));
            assert_eq!(scan, Err(AttrError::BadTag), "{bad:#x}");
            assert_eq!(decode, Err(AttrError::BadTag), "{bad:#x}");
        }
    }

    #[test]
    fn a_value_with_no_group_or_no_attribute_is_refused() {
        let no_group = [tag::INTEGER, 0, 1, b'a', 0, 0, tag::END];
        assert_eq!(both(&with_records(&no_group)).1, Err(AttrError::Misplaced));
        let no_attr = [tag::OPERATION, tag::INTEGER, 0, 0, 0, 0, tag::END];
        assert_eq!(both(&with_records(&no_attr)).1, Err(AttrError::Misplaced));
    }

    #[test]
    fn a_name_with_a_control_character_is_refused() {
        for name in [b'\n', b' ', 0x7f, 0xc3] {
            let records = [tag::OPERATION, tag::INTEGER, 0, 1, name, 0, 0, tag::END];
            assert_eq!(both(&with_records(&records)).1, Err(AttrError::BadName));
        }
    }

    #[test]
    fn a_collection_is_kept_flat_and_skipped() {
        let records = [
            tag::JOB,
            0x34,
            0,
            1,
            b'm',
            0,
            0, // begCollection "m"
            0x4a,
            0,
            0,
            0,
            1,
            b'x', // member name
            tag::INTEGER,
            0,
            0,
            0,
            4,
            0,
            0,
            0,
            9, // member value
            0x37,
            0,
            0,
            0,
            0, // endCollection
            tag::INTEGER,
            0,
            1,
            b'n',
            0,
            4,
            0,
            0,
            0,
            1,
            tag::END,
        ];
        let m = Message::decode(&with_records(&records)).unwrap();
        assert_eq!(m.groups[0].attrs.len(), 2);
        assert_eq!(m.groups[0].attrs[0].values.len(), 4);
        assert_eq!(m.get(tag::JOB, "n").unwrap().values[0].as_i32(), Some(1));
    }

    #[test]
    fn debug_output_never_holds_a_name_or_a_text() {
        let mut m = Message::new([2, 0], op::PRINT_JOB, 7);
        m.push(Attr::new("job-name", Value::name("Diagnosis Jane Doe.pdf")));
        m.push(Attr::new("requesting-user-name", Value::name("jane")));
        m.push(Attr::new("document-format", Value::mime("application/pdf")));
        m.push(Attr::new("copies", Value::integer(3)));
        m.push(Attr::new(
            "note",
            Value::bytes(
                tag::TEXT_WITH_LANGUAGE,
                &[0, 2, b'e', b'n', 0, 4, b'j', b'a', b'n', b'e'],
            ),
        ));
        let text = format!("{m:?}");
        assert!(
            !text.contains("Diagnosis") && !text.to_lowercase().contains("jane"),
            "{text}"
        );
        // Names of attributes, and values that are not free text, are there.
        for shown in [
            "job-name",
            "requesting-user-name",
            "application/pdf",
            "copies",
            "3",
        ] {
            assert!(text.contains(shown), "{shown} not in {text}");
        }
    }

    #[test]
    fn values_read_as_the_wrong_kind_give_nothing() {
        assert_eq!(Value::keyword("x").as_i32(), None);
        assert_eq!(Value::integer(1).as_str(), None);
        assert_eq!(Value::bytes(tag::INTEGER, &[1, 2]).as_i32(), None);
        assert_eq!(Value::bytes(tag::NAME, &[0xff]).as_str(), None);
        // nameWithLanguage: "en", "A"; then one cut short.
        let with_lang = Value::bytes(tag::NAME_WITH_LANGUAGE, &[0, 2, b'e', b'n', 0, 1, b'A']);
        assert_eq!(with_lang.as_str(), Some("A"));
        let cut = Value::bytes(tag::NAME_WITH_LANGUAGE, &[0, 2, b'e', b'n', 0, 9, b'A']);
        assert_eq!(cut.as_str(), None);
    }
}
