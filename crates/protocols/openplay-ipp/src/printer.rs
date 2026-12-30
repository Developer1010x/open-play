//! What the printer says about itself and about a job: the attributes of
//! Get-Printer-Attributes and of a job, and the mDNS TXT record.
//!
//! Which of these an iPhone, iPad or Mac needs before it lists a printer is
//! written from memory and was not checked online; none of it was tried with
//! an Apple device.

use thiserror::Error;

use crate::attr::{op, tag, Attr, Message, Value};

/// The one path the printer serves.
pub const PATH: &str = "/ipp/print";
pub const PDF: &str = "application/pdf";
pub const JPEG: &str = "image/jpeg";
/// "Look at the bytes": what a client sends when it names no format.
pub const ANY_FORMAT: &str = "application/octet-stream";

const MODEL: &str = "OpenPlay Print Inbox";

/// The name cannot be shown as a printer name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the printer name must be 1 to 63 bytes with no control character")]
pub struct BadName;

/// The printer's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    name: String,
    uuid: [u8; 16],
    port: u16,
    formats: Vec<String>,
}

impl Printer {
    /// `name` is what the phone lists (for example "OpenPlay on Den"); it is
    /// also the mDNS instance name, hence the 63 bytes. `uuid` is random,
    /// made once by the caller and kept, so the phone knows the printer
    /// again. `formats` are the MIME types offered.
    pub fn new(name: &str, uuid: [u8; 16], port: u16, formats: &[&str]) -> Result<Self, BadName> {
        if name.is_empty() || name.len() > 63 || name.chars().any(char::is_control) {
            return Err(BadName);
        }
        Ok(Self {
            name: name.to_string(),
            uuid,
            port,
            formats: formats.iter().map(|f| (*f).to_string()).collect(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn formats(&self) -> &[String] {
        &self.formats
    }

    /// The mDNS host name, without a final dot: the name the phone connects
    /// to, and the only name accepted in a `Host` header.
    pub fn host(&self) -> String {
        let id: String = self.uuid[..6].iter().map(|b| format!("{b:02x}")).collect();
        format!("openplay-print-{id}.local")
    }

    /// The UUID as `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
    pub fn uuid_text(&self) -> String {
        let hex: String = self.uuid.iter().map(|b| format!("{b:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
    }

    pub fn uri(&self) -> String {
        format!("ipp://{}:{}{PATH}", self.host(), self.port)
    }

    /// The mDNS TXT record.
    pub fn txt(&self) -> Vec<(&'static str, String)> {
        vec![
            ("txtvers", "1".to_string()),
            ("qtotal", "1".to_string()),
            ("rp", PATH.trim_start_matches('/').to_string()),
            ("ty", MODEL.to_string()),
            ("pdl", self.formats.join(",")),
            ("UUID", self.uuid_text()),
            ("Color", "T".to_string()),
            ("Duplex", "F".to_string()),
            ("kind", "document,photo".to_string()),
        ]
    }

    /// Every printer attribute. `accepting` is false while a job is being
    /// received or waits for its answer; `up_seconds` is the time since start.
    pub fn attributes(&self, accepting: bool, up_seconds: i32) -> Vec<Attr> {
        let keywords = |name: &str, words: &[&str]| {
            Attr::many(name, words.iter().map(|w| Value::keyword(w)).collect())
        };
        let mut formats: Vec<Value> = self.formats.iter().map(|f| Value::mime(f)).collect();
        formats.push(Value::mime(ANY_FORMAT));
        let operations = [
            op::PRINT_JOB,
            op::VALIDATE_JOB,
            op::CREATE_JOB,
            op::SEND_DOCUMENT,
            op::CANCEL_JOB,
            op::GET_JOB_ATTRIBUTES,
            op::GET_JOBS,
            op::GET_PRINTER_ATTRIBUTES,
        ];
        vec![
            Attr::new("charset-configured", Value::charset("utf-8")),
            Attr::new("charset-supported", Value::charset("utf-8")),
            Attr::new("natural-language-configured", Value::language("en")),
            Attr::new(
                "generated-natural-language-supported",
                Value::language("en"),
            ),
            Attr::new("printer-uri-supported", Value::uri(&self.uri())),
            keywords("uri-security-supported", &["none"]),
            keywords("uri-authentication-supported", &["none"]),
            Attr::new("printer-name", Value::name(&self.name)),
            Attr::new("printer-info", Value::text(&self.name)),
            Attr::new("printer-make-and-model", Value::text(MODEL)),
            Attr::new(
                "printer-uuid",
                Value::uri(&format!("urn:uuid:{}", self.uuid_text())),
            ),
            Attr::new(
                "printer-state",
                Value::enumeration(if accepting { 3 } else { 4 }),
            ),
            keywords("printer-state-reasons", &["none"]),
            Attr::new("printer-is-accepting-jobs", Value::boolean(accepting)),
            Attr::new("queued-job-count", Value::integer(i32::from(!accepting))),
            Attr::new("printer-up-time", Value::integer(up_seconds.max(1))),
            keywords("ipp-versions-supported", &["1.1", "2.0"]),
            Attr::many(
                "operations-supported",
                operations
                    .iter()
                    .map(|o| Value::enumeration(i32::from(*o)))
                    .collect(),
            ),
            Attr::many("document-format-supported", formats),
            Attr::new("document-format-default", Value::mime(ANY_FORMAT)),
            keywords("compression-supported", &["none"]),
            keywords("pdl-override-supported", &["not-attempted"]),
            Attr::new("multiple-document-jobs-supported", Value::boolean(false)),
            Attr::new("multiple-operation-time-out", Value::integer(30)),
            Attr::new("copies-supported", Value::range(1, 1)),
            Attr::new("copies-default", Value::integer(1)),
            keywords("sides-supported", &["one-sided"]),
            keywords("sides-default", &["one-sided"]),
            Attr::new("color-supported", Value::boolean(true)),
            keywords(
                "print-color-mode-supported",
                &["auto", "color", "monochrome"],
            ),
            keywords("print-color-mode-default", &["auto"]),
            keywords(
                "media-supported",
                &["iso_a4_210x297mm", "na_letter_8.5x11in"],
            ),
            keywords("media-default", &["iso_a4_210x297mm"]),
            Attr::new("printer-resolution-supported", Value::resolution_dpi(300)),
            Attr::new("printer-resolution-default", Value::resolution_dpi(300)),
        ]
    }

    /// The attributes of one job, for a response. `state` is the IPP
    /// job-state number and `reason` its job-state-reasons keyword.
    pub fn job_attributes(&self, id: i32, state: i32, reason: &str) -> Vec<Attr> {
        vec![
            Attr::new("job-id", Value::integer(id)),
            Attr::new("job-uri", Value::uri(&format!("{}/{id}", self.uri()))),
            Attr::new("job-printer-uri", Value::uri(&self.uri())),
            Attr::new("job-state", Value::enumeration(state)),
            Attr::new("job-state-reasons", Value::keyword(reason)),
        ]
    }
}

/// The attributes of `all` that `request` asked for with
/// `requested-attributes`: everything if it did not ask, or asked for `all`
/// or for a whole group.
pub fn requested(request: &Message, all: Vec<Attr>) -> Vec<Attr> {
    let Some(wanted) = request.get(tag::OPERATION, "requested-attributes") else {
        return all;
    };
    let wanted: Vec<&str> = wanted.values.iter().filter_map(Value::as_str).collect();
    let group = |w: &&str| {
        matches!(
            *w,
            "all" | "printer-description" | "job-template" | "job-description"
        )
    };
    if wanted.iter().any(group) {
        return all;
    }
    all.into_iter()
        .filter(|a| wanted.contains(&a.name.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> Printer {
        let uuid = [
            0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f, 0x60, 0x71, 0x82, 0x93, 0xa4, 0xb5, 0xc6, 0xd7,
            0xe8, 0xf9,
        ];
        Printer::new("OpenPlay on Den", uuid, 8631, &[PDF, JPEG]).unwrap()
    }

    #[test]
    fn names_and_uris_come_from_the_uuid_and_port() {
        let p = printer();
        assert_eq!(p.host(), "openplay-print-0a1b2c3d4e5f.local");
        assert_eq!(p.uuid_text(), "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9");
        assert_eq!(
            p.uri(),
            "ipp://openplay-print-0a1b2c3d4e5f.local:8631/ipp/print"
        );
    }

    #[test]
    fn a_name_that_cannot_be_shown_is_refused() {
        for bad in ["", "a\nb", "a\u{7}", &"x".repeat(64)] {
            assert_eq!(Printer::new(bad, [0; 16], 1, &[PDF]), Err(BadName));
        }
        assert!(Printer::new(&"x".repeat(63), [0; 16], 1, &[PDF]).is_ok());
    }

    #[test]
    fn only_the_given_formats_are_offered() {
        let p = printer();
        let txt = p.txt();
        let pdl = txt.iter().find(|(k, _)| *k == "pdl").unwrap();
        assert_eq!(pdl.1, "application/pdf,image/jpeg");
        assert!(!txt.iter().any(|(k, _)| *k == "URF"));
        let attrs = p.attributes(true, 5);
        let formats = attrs
            .iter()
            .find(|a| a.name == "document-format-supported")
            .unwrap();
        let formats: Vec<_> = formats.values.iter().filter_map(Value::as_str).collect();
        assert_eq!(formats, [PDF, JPEG, ANY_FORMAT]);
    }

    #[test]
    fn the_answer_is_cut_to_what_was_asked_for() {
        let p = printer();
        let mut request = Message::new([2, 0], op::GET_PRINTER_ATTRIBUTES, 1);
        assert_eq!(
            requested(&request, p.attributes(true, 1)),
            p.attributes(true, 1)
        );
        request.push(Attr::many(
            "requested-attributes",
            vec![Value::keyword("printer-state"), Value::keyword("no-such")],
        ));
        let cut = requested(&request, p.attributes(false, 1));
        assert_eq!(cut, [Attr::new("printer-state", Value::enumeration(4))]);
        request.push(Attr::new("requested-attributes", Value::keyword("all")));
        let mut all = Message::new([2, 0], op::GET_PRINTER_ATTRIBUTES, 1);
        all.push(Attr::new("requested-attributes", Value::keyword("all")));
        assert_eq!(
            requested(&all, p.attributes(true, 1)).len(),
            p.attributes(true, 1).len()
        );
    }

    #[test]
    fn the_whole_answer_fits_the_decoder() {
        let mut response = Message::new([2, 0], 0, 1);
        response.group(tag::PRINTER, printer().attributes(true, 1));
        response.group(
            tag::JOB,
            printer().job_attributes(3, 4, "job-hold-until-specified"),
        );
        assert_eq!(Message::decode(&response.encode()).unwrap(), response);
    }
}
