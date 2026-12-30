//! NekoDrop's side: the lines it writes to the plugin's stdin, the events the
//! plugin writes to its stdout, and a reader that never keeps more of a line
//! than it may.
//!
//! Written from NekoDrop's plugin documentation (`PLUGINS.md`, "The bridge
//! protocol"). Fields that the documentation does not give a type for (the
//! `id` of a send) are taken as they come and given back unchanged.

use std::io::{self, BufRead, Write};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use openplay_local_send::SendState;

/// Longest line read from NekoDrop. A longer one is skipped whole.
pub const MAX_HOST_LINE: usize = 4 * 1024 * 1024;

/// Longest `id` of a send that is kept, in bytes.
const MAX_SEND_ID: usize = 128;

/// What the device list of NekoDrop gets as `model` for every receiver.
const MODEL: &str = "OpenPlay";

/// NekoDrop's name for one send: text or a whole number, given back in every
/// event about that send exactly as it came.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Value")]
pub struct SendId(Value);

impl TryFrom<Value> for SendId {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        let fits = match &value {
            Value::String(text) => text.len() <= MAX_SEND_ID,
            Value::Number(number) => number.is_u64() || number.is_i64(),
            _ => false,
        };
        fits.then_some(Self(value)).ok_or("not an id")
    }
}

/// One line from NekoDrop. Fields this plugin has no use for are not read.
// No `Debug`: a `config` line holds the token and a `send` line the paths,
// and neither may reach a log by way of `{:?}`.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum HostLine {
    /// The settings of the plugin. The first line, by the documentation.
    Config {
        #[serde(default)]
        values: Map<String, Value>,
    },
    /// A panel of NekoDrop is open, or the last one closed.
    Look {
        on: bool,
    },
    /// NekoDrop's user picked files for one of the receivers this plugin
    /// listed. `peer` and `files` are checked later, so that a send with an id always gets an answer.
    Send {
        id: SendId,
        #[serde(default)]
        peer: Value,
        #[serde(default)]
        files: Value,
    },
    Cancel {
        id: SendId,
    },
    Quit,
    /// `reply` (this plugin makes no call), `answer` (it receives nothing),
    /// and whatever a later NekoDrop adds.
    #[serde(other)]
    Other,
}

impl HostLine {
    /// The line, or `None` if it is not one of NekoDrop's.
    pub fn parse(line: &[u8]) -> Option<Self> {
        serde_json::from_slice(line).ok()
    }
}

/// The plugin's stdout: events, one JSON object per line, and nothing else.
pub struct Events<W> {
    out: W,
    /// NekoDrop no longer reads.
    pub closed: bool,
}

impl<W: Write> Events<W> {
    pub fn new(out: W) -> Self {
        Self { out, closed: false }
    }

    fn write(&mut self, event: &Value) {
        let mut line = event.to_string().into_bytes();
        line.push(b'\n');
        if self
            .out
            .write_all(&line)
            .and_then(|()| self.out.flush())
            .is_err()
        {
            self.closed = true;
        }
    }

    /// A receiver to show, or a new name for it.
    pub fn peer(&mut self, id: &str, name: &str) {
        self.write(&json!({"event": "peer", "id": id, "name": name, "model": MODEL}));
    }

    pub fn peer_gone(&mut self, id: &str) {
        self.write(&json!({"event": "peer_gone", "id": id}));
    }

    /// Where a send stands. `reason` is a sentence for the user.
    pub fn send(&mut self, id: &SendId, state: SendState, done: u64, total: u64, reason: &str) {
        let mut event = json!({
            "event": "send", "id": id.0, "state": state, "done": done, "total": total,
        });
        if !reason.is_empty() {
            event["reason"] = reason.into();
        }
        self.write(&event);
    }
}

/// What [`read_line`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// A whole line is in the buffer, without its line end.
    Line,
    /// A line longer than allowed went by. None of it was kept.
    TooLong,
    /// The input ended. A last line without a line end is not a line.
    End,
}

/// Reads one line into `line`, and holds at most `max` bytes of it.
pub fn read_line<R: BufRead>(input: &mut R, max: usize, line: &mut Vec<u8>) -> io::Result<Read> {
    line.clear();
    let mut too_long = false;
    loop {
        let buffer = match input.fill_buf() {
            Ok(buffer) => buffer,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buffer.is_empty() {
            return Ok(Read::End);
        }
        let end = buffer.iter().position(|&byte| byte == b'\n');
        let part = &buffer[..end.unwrap_or(buffer.len())];
        if !too_long && line.len() + part.len() <= max {
            line.extend_from_slice(part);
        } else {
            too_long = true;
            line.clear();
        }
        let used = part.len() + usize::from(end.is_some());
        input.consume(used);
        if end.is_some() {
            return Ok(if too_long { Read::TooLong } else { Read::Line });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_never_kept_beyond_its_limit() {
        let mut text = Vec::new();
        text.extend_from_slice(b"abc\n");
        text.extend_from_slice(&[b'x'; 100]);
        text.extend_from_slice(b"\n12345678\n123456789\n\nno end");
        // A small buffer, so that lines come in pieces.
        let mut input = io::BufReader::with_capacity(7, &text[..]);
        let mut line = Vec::new();
        let mut next = |line: &mut Vec<u8>| {
            let read = read_line(&mut input, 8, line).unwrap();
            assert!(line.capacity() <= 64, "{} bytes were kept", line.capacity());
            (read, String::from_utf8(line.clone()).unwrap())
        };
        assert_eq!(next(&mut line), (Read::Line, "abc".into()));
        assert_eq!(next(&mut line), (Read::TooLong, String::new()));
        assert_eq!(next(&mut line), (Read::Line, "12345678".into()));
        assert_eq!(next(&mut line), (Read::TooLong, String::new()));
        assert_eq!(next(&mut line), (Read::Line, String::new()));
        assert_eq!(next(&mut line).0, Read::End);
    }

    #[test]
    fn only_the_lines_of_the_documentation_are_read() {
        let line = |text: &str| HostLine::parse(text.as_bytes());
        assert!(matches!(
            line(r#"{"do":"look","on":true}"#),
            Some(HostLine::Look { on: true })
        ));
        assert!(matches!(line(r#"{"do":"quit"}"#), Some(HostLine::Quit)));
        for other in [
            r#"{"do":"reply","seq":1,"ok":true}"#,
            r#"{"do":"answer","id":"a","accept":true}"#,
            r#"{"do":"ble","address":"x"}"#,
            r#"{"do":"something new","x":[1,2]}"#,
        ] {
            assert!(matches!(line(other), Some(HostLine::Other)), "{other}");
        }
        // A send is read whatever its `peer` and `files` are, so it can be answered.
        assert!(matches!(
            line(r#"{"do":"send","id":7}"#),
            Some(HostLine::Send { .. })
        ));
        for bad in [
            "",
            "look",
            "[]",
            "7",
            "{}",
            r#"{"do":7}"#,
            r#"{"do":"look"}"#,
            r#"{"do":"look","on":"yes"}"#,
            r#"{"do":"send","id":{"a":1}}"#,
            r#"{"do":"send","id":1.5}"#,
            r#"{"do":"cancel"}"#,
            r#"{"do":"config","values":7}"#,
        ] {
            assert!(line(bad).is_none(), "{bad}");
        }
        assert!(line(&format!(r#"{{"do":"cancel","id":"{}"}}"#, "a".repeat(129))).is_none());
        assert!(HostLine::parse(&[0xff, 0xfe, b'{', b'}']).is_none());
        assert!(HostLine::parse("[".repeat(100_000).as_bytes()).is_none());
    }

    #[test]
    fn an_event_is_one_line_and_gives_the_id_back_as_it_came() {
        let mut events = Events::new(Vec::new());
        let id: SendId = serde_json::from_str(r#""a\nb""#).unwrap();
        events.send(&id, SendState::Failed, 0, 5, "why");
        let number: SendId = serde_json::from_str("-3").unwrap();
        events.send(&number, SendState::Sending, 2, 5, "");
        events.peer("p\n1", "Board");
        events.peer_gone("p\n1");
        let text = String::from_utf8(events.out).unwrap();
        assert_eq!(
            text,
            concat!(
                r#"{"done":0,"event":"send","id":"a\nb","reason":"why","state":"failed","total":5}"#,
                "\n",
                r#"{"done":2,"event":"send","id":-3,"state":"sending","total":5}"#,
                "\n",
                r#"{"event":"peer","id":"p\n1","model":"OpenPlay","name":"Board"}"#,
                "\n",
                r#"{"event":"peer_gone","id":"p\n1"}"#,
                "\n",
            )
        );
    }
}
