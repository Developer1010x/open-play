//! The property lists of `/Discover` and `/Ask`: what is read from a sender
//! and what is answered. Every key name here is FROM MEMORY of the public
//! descriptions of the protocol and unconfirmed against an Apple device
//! (see the crate README).

use openplay_abilities::quick_send::sanitize_file_name;
use openplay_protocol::check_name;
use plist::{Dictionary, Value};

use crate::bplist::{self, Node};

/// Why a body was refused. Never holds what the sender sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MessageError {
    #[error("the body is not a binary property list with a dictionary")]
    NotAPlist,
    #[error("the sender's name is not one that can be shown")]
    BadSenderName,
    #[error("the offer names no file")]
    NoFiles,
    #[error("the offer names too many files")]
    TooManyFiles,
    #[error("a file entry is not a dictionary with a name")]
    BadFileEntry,
    #[error("a file name is not a plain file name")]
    BadFileName,
    #[error("two files of the offer have the same name")]
    DuplicateFileName,
}

/// One file or folder of an offer. The name went through Quick Send's
/// `sanitize_file_name`, so it is one plain file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedFile {
    pub name: String,
    pub is_folder: bool,
}

/// What `/Ask` announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The name the sender gave itself, checked with `check_name`. `None`
    /// when it sent none. Nothing proves it: show it as the sender's claim.
    pub sender_name: Option<String>,
    pub files: Vec<OfferedFile>,
}

/// The body of `/Ask` as a dictionary. It is read by our own bounded reader
/// (`bplist.rs`), never by one that builds whatever the body describes: the
/// body comes from a stranger, before any consent. XML and the other forms
/// of a property list are refused: the protocol does not use them.
fn dictionary(body: &[u8]) -> Result<Node, MessageError> {
    match bplist::parse(body) {
        Ok(node @ Node::Dict(_)) => Ok(node),
        _ => Err(MessageError::NotAPlist),
    }
}

/// One file or folder name from a sender, as it will be used on disk:
/// Quick Send's `sanitize_file_name`, and no name that starts with a dot.
/// A dot name is hidden on Unix and is how a shell, a login or a program is
/// configured; nobody sees it arrive, so none is taken.
pub(crate) fn plain_name(raw: &str) -> Option<String> {
    sanitize_file_name(raw).ok().filter(|n| !n.starts_with('.'))
}

/// Reads the body of `/Ask`. `max_files` bounds the list before any name is
/// looked at.
pub fn parse_ask(body: &[u8], max_files: usize) -> Result<Offer, MessageError> {
    let dict = dictionary(body)?;
    let sender_name = match dict.get("SenderComputerName") {
        None => None,
        Some(v) => {
            let name = v.as_str().ok_or(MessageError::BadSenderName)?;
            check_name("SenderComputerName", name).map_err(|_| MessageError::BadSenderName)?;
            Some(name.to_string())
        }
    };
    let list = match dict.get("Files") {
        None => return Err(MessageError::NoFiles),
        Some(v) => v.as_array().ok_or(MessageError::BadFileEntry)?,
    };
    if list.is_empty() {
        return Err(MessageError::NoFiles);
    }
    if list.len() > max_files {
        return Err(MessageError::TooManyFiles);
    }
    let mut files: Vec<OfferedFile> = Vec::with_capacity(list.len());
    for entry in list {
        if !matches!(entry, Node::Dict(_)) {
            return Err(MessageError::BadFileEntry);
        }
        // The path in the archive when there is one, else the shown name.
        let raw = match entry.get("FileBomPath").or_else(|| entry.get("FileName")) {
            Some(v) => v.as_str().ok_or(MessageError::BadFileEntry)?,
            None => return Err(MessageError::BadFileEntry),
        };
        let raw = raw.strip_prefix("./").unwrap_or(raw);
        let name = plain_name(raw).ok_or(MessageError::BadFileName)?;
        if files.iter().any(|f| f.name == name) {
            return Err(MessageError::DuplicateFileName);
        }
        let is_folder = match entry.get("FileIsDirectory") {
            None => false,
            Some(v) => v.as_bool().ok_or(MessageError::BadFileEntry)?,
        };
        files.push(OfferedFile { name, is_folder });
    }
    Ok(Offer { sender_name, files })
}

fn to_bytes(dict: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    // Writing to a Vec cannot fail, and every value here is a string or data.
    let _ = Value::Dictionary(dict).to_writer_binary(&mut out);
    out
}

fn names(name: &str, model: &str) -> Dictionary {
    let mut dict = Dictionary::new();
    dict.insert("ReceiverComputerName".into(), Value::String(name.into()));
    dict.insert("ReceiverModelName".into(), Value::String(model.into()));
    dict
}

/// The answer to `/Discover`: our name and model, and no identity record
/// (that is what "Everyone" mode means for a receiver).
pub fn discover_answer(name: &str, model: &str) -> Vec<u8> {
    let mut dict = names(name, model);
    dict.insert(
        "ReceiverMediaCapabilities".into(),
        Value::Data(br#"{"Version":1}"#.to_vec()),
    );
    to_bytes(dict)
}

/// The answer to an accepted `/Ask`.
pub fn ask_answer(name: &str, model: &str) -> Vec<u8> {
    to_bytes(names(name, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(sender: Option<&str>, files: &[(&str, Option<&str>, bool)]) -> Vec<u8> {
        let mut dict = Dictionary::new();
        if let Some(s) = sender {
            dict.insert("SenderComputerName".into(), Value::String(s.into()));
        }
        let list = files
            .iter()
            .map(|(name, bom, dir)| {
                let mut f = Dictionary::new();
                f.insert("FileName".into(), Value::String((*name).into()));
                if let Some(b) = bom {
                    f.insert("FileBomPath".into(), Value::String((*b).into()));
                }
                f.insert("FileIsDirectory".into(), Value::Boolean(*dir));
                Value::Dictionary(f)
            })
            .collect();
        dict.insert("Files".into(), Value::Array(list));
        to_bytes(dict)
    }

    #[test]
    fn a_plain_offer_is_read() {
        let body = ask(
            Some("Ann's phone"),
            &[("a.jpg", Some("./a.jpg"), false), ("Trip", None, true)],
        );
        let offer = parse_ask(&body, 100).unwrap();
        assert_eq!(offer.sender_name.as_deref(), Some("Ann's phone"));
        assert_eq!(
            offer.files,
            [
                OfferedFile {
                    name: "a.jpg".into(),
                    is_folder: false
                },
                OfferedFile {
                    name: "Trip".into(),
                    is_folder: true
                },
            ]
        );
        assert_eq!(
            parse_ask(&ask(None, &[("a", None, false)]), 100)
                .unwrap()
                .sender_name,
            None
        );
    }

    #[test]
    fn hostile_names_are_refused_not_repaired() {
        for bad in [
            "../a",
            "/etc/passwd",
            "a/b",
            "..",
            "C:\\x",
            "a\u{202e}gpj.exe",
        ] {
            assert_eq!(
                parse_ask(&ask(Some("x"), &[(bad, None, false)]), 100),
                Err(MessageError::BadFileName),
                "{bad:?}"
            );
            assert_eq!(
                parse_ask(&ask(Some("x"), &[("ok", Some(bad), false)]), 100),
                Err(MessageError::BadFileName),
                "{bad:?}"
            );
        }
        for bad in ["", "a\nb", "a\u{202e}b", &"n".repeat(65)] {
            assert_eq!(
                parse_ask(&ask(Some(bad), &[("a", None, false)]), 100),
                Err(MessageError::BadSenderName),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn names_that_start_with_a_dot_are_refused() {
        for bad in [".bashrc", ".ssh", "..hidden", " .profile"] {
            assert_eq!(
                parse_ask(&ask(Some("x"), &[(bad, None, false)]), 100),
                Err(MessageError::BadFileName),
                "{bad:?}"
            );
        }
        assert!(parse_ask(&ask(Some("x"), &[("a.b", None, false)]), 100).is_ok());
    }

    #[test]
    fn counts_and_duplicates_are_checked() {
        assert_eq!(
            parse_ask(&ask(Some("x"), &[]), 100),
            Err(MessageError::NoFiles)
        );
        let many: Vec<String> = (0..4).map(|i| format!("f{i}")).collect();
        let many: Vec<_> = many.iter().map(|n| (n.as_str(), None, false)).collect();
        assert!(parse_ask(&ask(Some("x"), &many), 4).is_ok());
        assert_eq!(
            parse_ask(&ask(Some("x"), &many), 3),
            Err(MessageError::TooManyFiles)
        );
        assert_eq!(
            parse_ask(
                &ask(Some("x"), &[("a", None, false), ("b", Some("./a"), false)]),
                100
            ),
            Err(MessageError::DuplicateFileName)
        );
    }

    #[test]
    fn malformed_bodies_are_refused() {
        let good = ask(Some("x"), &[("a", None, false)]);
        // Every cut of a good body, and a body that is not a property list.
        for cut in 0..good.len() {
            assert!(parse_ask(&good[..cut], 100).is_err(), "cut at {cut}");
        }
        for bad in [
            &b""[..],
            b"bplist00",
            b"<?xml version=\"1.0\"?><plist><dict/></plist>",
            b"bplist00\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff",
        ] {
            assert_eq!(parse_ask(bad, 100), Err(MessageError::NotAPlist));
        }
        // A list, not a dictionary, at the top.
        let mut list = Vec::new();
        Value::Array(vec![Value::String("x".into())])
            .to_writer_binary(&mut list)
            .unwrap();
        assert_eq!(parse_ask(&list, 100), Err(MessageError::NotAPlist));

        // Wrong types where a string, a list or a flag is expected.
        let mut dict = Dictionary::new();
        dict.insert("SenderComputerName".into(), Value::Integer(7.into()));
        assert_eq!(
            parse_ask(&to_bytes(dict), 100),
            Err(MessageError::BadSenderName)
        );
        let mut dict = Dictionary::new();
        dict.insert("Files".into(), Value::String("a".into()));
        assert_eq!(
            parse_ask(&to_bytes(dict), 100),
            Err(MessageError::BadFileEntry)
        );
        let mut dict = Dictionary::new();
        dict.insert("Files".into(), Value::Array(vec![Value::Boolean(true)]));
        assert_eq!(
            parse_ask(&to_bytes(dict), 100),
            Err(MessageError::BadFileEntry)
        );
    }

    /// A few kilobytes that would unfold into millions of objects are
    /// refused at once, before anything is built from them.
    #[test]
    fn a_body_that_unfolds_is_refused_fast() {
        let body = crate::bplist::tests::bomb(3, BOMB_N);
        let started = std::time::Instant::now();
        assert_eq!(parse_ask(&body, 100), Err(MessageError::NotAPlist));
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "took {:?}",
            started.elapsed()
        );
    }
    const BOMB_N: usize = 400;

    #[test]
    fn answers_are_binary_property_lists_with_no_identity() {
        let d = dictionary(&discover_answer("Den PC", "OpenPlay")).unwrap();
        assert_eq!(
            d.get("ReceiverComputerName").and_then(Node::as_str),
            Some("Den PC")
        );
        assert_eq!(
            d.get("ReceiverModelName").and_then(Node::as_str),
            Some("OpenPlay")
        );
        assert_eq!(d.get("ReceiverRecordData"), None);
        let Node::Dict(pairs) = dictionary(&ask_answer("Den PC", "OpenPlay")).unwrap() else {
            panic!("not a dictionary");
        };
        assert_eq!(pairs.len(), 2);
    }
}
