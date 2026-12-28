//! AVTransport control over SOAP.
//!
//! Action names and arguments are from the UPnP AVTransport:1 Service Template
//! 1.01, section 2.4: `SetAVTransportURI(InstanceID, CurrentURI,
//! CurrentURIMetaData)`, `Play(InstanceID, Speed)`, `Pause(InstanceID)`,
//! `Stop(InstanceID)` and `GetTransportInfo(InstanceID)` returning
//! `CurrentTransportState`, `CurrentTransportStatus`, `CurrentSpeed`. The envelope
//! and SOAPACTION header follow UDA 1.0 section 3.2.1, and faults its
//! `UPnPError` / `errorCode` / `errorDescription` shape.

use std::time::Duration;

use url::Url;

use crate::description::Service;
use crate::http::request;
use crate::xml;
use crate::DlnaError;

/// SOAP replies are tiny; this is generous.
const MAX_SOAP_RESPONSE: usize = 64 * 1024;
const SOAP_TIMEOUT: Duration = Duration::from_secs(5);
/// A renderer has one transport, instance 0, unless ConnectionManager's
/// PrepareForConnection made more. We never call that.
const INSTANCE_ID: &str = "0";

/// Escapes text for XML content or a double- or single-quoted attribute, and
/// drops characters XML 1.0 cannot carry at all.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// The SOAP body for `action` on `service_type`. Every argument value is escaped.
pub fn build_envelope(service_type: &str, action: &str, args: &[(&str, &str)]) -> String {
    let mut body = String::new();
    for (name, value) in args {
        body.push_str(&format!("<{name}>{}</{name}>", escape(value)));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><u:{action} xmlns:u=\"{}\">{body}</u:{action}></s:Body></s:Envelope>",
        escape(service_type)
    )
}

/// Minimal DIDL-Lite (ContentDirectory metadata) describing one item: a title,
/// a class and one resource. Some TVs refuse `SetAVTransportURI` with empty
/// metadata, and most use the `protocolInfo` MIME type to pick a decoder.
pub fn didl_lite(title: &str, url: &Url, mime: &str) -> String {
    let class = if mime.starts_with("audio/") {
        "object.item.audioItem.musicTrack"
    } else if mime.starts_with("image/") {
        "object.item.imageItem.photo"
    } else {
        "object.item.videoItem"
    };
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
<item id=\"0\" parentID=\"-1\" restricted=\"1\">\
<dc:title>{}</dc:title><upnp:class>{class}</upnp:class>\
<res protocolInfo=\"http-get:*:{}:*\">{}</res></item></DIDL-Lite>",
        escape(title),
        escape(mime),
        escape(url.as_str()),
    )
}

/// AVTransport `TransportState` values (Table 1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportState {
    Stopped,
    Playing,
    Transitioning,
    PausedPlayback,
    PausedRecording,
    Recording,
    NoMediaPresent,
    /// A vendor value outside the table.
    Other(String),
}

impl TransportState {
    fn parse(s: &str) -> Self {
        match s {
            "STOPPED" => Self::Stopped,
            "PLAYING" => Self::Playing,
            "TRANSITIONING" => Self::Transitioning,
            "PAUSED_PLAYBACK" => Self::PausedPlayback,
            "PAUSED_RECORDING" => Self::PausedRecording,
            "RECORDING" => Self::Recording,
            "NO_MEDIA_PRESENT" => Self::NoMediaPresent,
            other => Self::Other(other.chars().take(32).collect()),
        }
    }
}

/// Output of `GetTransportInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportInfo {
    pub state: TransportState,
    pub status: String,
    pub speed: String,
}

pub(crate) fn parse_transport_info(xml: &str) -> Result<TransportInfo, DlnaError> {
    let root = xml::parse(xml)?;
    let text = |name: &str| root.find(name).map(|e| e.text.trim().to_string());
    let state = text("CurrentTransportState")
        .ok_or_else(|| DlnaError::Xml("no CurrentTransportState".into()))?;
    Ok(TransportInfo {
        state: TransportState::parse(&state),
        status: text("CurrentTransportStatus").unwrap_or_default(),
        speed: text("CurrentSpeed").unwrap_or_default(),
    })
}

/// `(errorCode, errorDescription)` from a SOAP fault, if the body is one.
pub(crate) fn parse_fault(xml: &str) -> Option<(u32, String)> {
    let root = xml::parse(xml).ok()?;
    let err = root.find("UPnPError")?;
    let code = err.child_text("errorCode")?.parse().ok()?;
    let description = err
        .child_text("errorDescription")
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    Some((code, description))
}

/// The AVTransport service of one renderer.
#[derive(Debug, Clone)]
pub struct AvTransport {
    service: Service,
}

impl AvTransport {
    pub fn new(service: Service) -> Self {
        Self { service }
    }

    async fn call(&self, action: &str, args: &[(&str, &str)]) -> Result<String, DlnaError> {
        let body = build_envelope(&self.service.service_type, action, args);
        let soap_action = format!("\"{}#{action}\"", self.service.service_type);
        let resp = request(
            "POST",
            &self.service.control_url,
            &[
                ("Content-Type", "text/xml; charset=\"utf-8\""),
                ("SOAPACTION", &soap_action),
            ],
            body.as_bytes(),
            MAX_SOAP_RESPONSE,
            SOAP_TIMEOUT,
        )
        .await?;
        let text = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status == 200 {
            return Ok(text);
        }
        match parse_fault(&text) {
            Some((code, description)) => Err(DlnaError::Upnp { code, description }),
            None => Err(DlnaError::Http(format!(
                "{action} returned {}",
                resp.status
            ))),
        }
    }

    /// `SetAVTransportURI`: tells the TV what to play.
    pub async fn set_uri(&self, uri: &Url, metadata: &str) -> Result<(), DlnaError> {
        self.call(
            "SetAVTransportURI",
            &[
                ("InstanceID", INSTANCE_ID),
                ("CurrentURI", uri.as_str()),
                ("CurrentURIMetaData", metadata),
            ],
        )
        .await
        .map(drop)
    }

    /// `Play` at normal speed (`"1"`, the only speed the spec requires).
    pub async fn play(&self) -> Result<(), DlnaError> {
        self.call("Play", &[("InstanceID", INSTANCE_ID), ("Speed", "1")])
            .await
            .map(drop)
    }

    /// `Pause` on the renderer.
    pub async fn pause(&self) -> Result<(), DlnaError> {
        self.call("Pause", &[("InstanceID", INSTANCE_ID)])
            .await
            .map(drop)
    }

    /// `Stop` on the renderer.
    pub async fn stop(&self) -> Result<(), DlnaError> {
        self.call("Stop", &[("InstanceID", INSTANCE_ID)])
            .await
            .map(drop)
    }

    /// `GetTransportInfo`: the renderer's transport state.
    pub async fn transport_info(&self) -> Result<TransportInfo, DlnaError> {
        let text = self
            .call("GetTransportInfo", &[("InstanceID", INSTANCE_ID)])
            .await?;
        parse_transport_info(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markup_and_drops_invalid_characters() {
        assert_eq!(
            escape(r#"<a href="x">Tom & 'Jerry'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;Tom &amp; &apos;Jerry&apos;&lt;/a&gt;"
        );
        assert_eq!(escape("a\u{0}b\u{1b}c\td"), "abc\td");
    }

    #[test]
    fn envelope_matches_uda_and_escapes_values() {
        let env = build_envelope(
            "urn:schemas-upnp-org:service:AVTransport:1",
            "Play",
            &[("InstanceID", "0"), ("Speed", "1</Speed><Evil/>")],
        );
        assert!(env.contains(
            "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">"
        ));
        assert!(env.contains(
            "<u:Play xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\"><InstanceID>0</InstanceID>"
        ));
        assert!(env.contains("<Speed>1&lt;/Speed&gt;&lt;Evil/&gt;</Speed>"));
        // It is well-formed and the value round-trips.
        let root = xml::parse(&env).unwrap();
        assert_eq!(root.find("Speed").unwrap().text, "1</Speed><Evil/>");
    }

    #[test]
    fn didl_metadata_survives_double_escaping() {
        let url = Url::parse("http://192.168.1.2:40000/abc/media.mp4?a=1&b=2").unwrap();
        let didl = didl_lite("Holiday <2026> & \"friends\"", &url, "video/mp4");
        let env = build_envelope(
            "urn:schemas-upnp-org:service:AVTransport:1",
            "SetAVTransportURI",
            &[
                ("InstanceID", "0"),
                ("CurrentURI", url.as_str()),
                ("CurrentURIMetaData", &didl),
            ],
        );
        // The TV unescapes the argument once and gets well-formed DIDL-Lite back.
        let root = xml::parse(&env).unwrap();
        let meta = &root.find("CurrentURIMetaData").unwrap().text;
        assert_eq!(meta, &didl);
        let didl_tree = xml::parse(meta).unwrap();
        assert_eq!(
            didl_tree.find("title").unwrap().text,
            "Holiday <2026> & \"friends\""
        );
        assert_eq!(didl_tree.find("res").unwrap().text, url.as_str());
        assert_eq!(
            didl_tree.find("class").unwrap().text,
            "object.item.videoItem"
        );
        assert_eq!(
            root.find("CurrentURI").unwrap().text,
            "http://192.168.1.2:40000/abc/media.mp4?a=1&b=2"
        );
    }

    #[test]
    fn parses_transport_info_and_faults() {
        let ok = r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>
<u:GetTransportInfoResponse xmlns:u="urn:schemas-upnp-org:service:AVTransport:1">
<CurrentTransportState>PAUSED_PLAYBACK</CurrentTransportState>
<CurrentTransportStatus>OK</CurrentTransportStatus><CurrentSpeed>1</CurrentSpeed>
</u:GetTransportInfoResponse></s:Body></s:Envelope>"#;
        let info = parse_transport_info(ok).unwrap();
        assert_eq!(info.state, TransportState::PausedPlayback);
        assert_eq!(info.status, "OK");
        assert_eq!(info.speed, "1");

        let fault = r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><s:Fault>
<faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>
<UPnPError xmlns="urn:schemas-upnp-org:control-1-0"><errorCode>714</errorCode>
<errorDescription>Illegal MIME-type</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"#;
        assert_eq!(parse_fault(fault), Some((714, "Illegal MIME-type".into())));
        assert!(parse_transport_info(fault).is_err());
        assert_eq!(parse_fault(ok), None);
    }

    #[test]
    fn unknown_states_are_kept_short() {
        let s = TransportState::parse(&"X".repeat(1000));
        assert_eq!(s, TransportState::Other("X".repeat(32)));
    }
}
