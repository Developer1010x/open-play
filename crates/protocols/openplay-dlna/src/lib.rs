//! Play a media file on a UPnP/DLNA MediaRenderer, which is what most smart TVs
//! expose for "play this file from the network".
//!
//! The sender finds renderers with SSDP ([`discover_renderers`]), reads each
//! one's device description ([`parse_description`]), then for one chosen file:
//! serves it from a one-file HTTP server ([`FileServer`]) at an unguessable path,
//! hands the TV that URL with AVTransport `SetAVTransportURI` and `Play`
//! ([`AvTransport`]), and polls `GetTransportInfo` until playback ends
//! ([`MediaSession`]). The TV fetches and decodes the file itself; nothing is
//! transcoded here and the OpenPlay wire format is not involved.
//!
//! Everything a device sends back (SSDP replies, description XML, SOAP
//! responses) is untrusted: sizes and times are capped, URLs must stay on the
//! host that answered, and names are sanitised before they reach the UI.
//!
//! Status: covered by unit tests and in-process socket tests only. **Not
//! verified against a real TV.**

mod description;
mod http;
mod server;
mod session;
mod soap;
mod ssdp;
mod xml;

pub use description::{fetch_renderer, parse_description, Renderer, Service};
pub use server::{mime_for_path, parse_range, FileServer, RangeSpec};
pub use session::{Command, MediaSession, Phase};
pub use soap::{build_envelope, didl_lite, escape, AvTransport, TransportInfo, TransportState};
pub use ssdp::{discover_renderers, m_search, parse_search_response, SsdpResponse, MEDIA_RENDERER};

/// Errors from discovery, control and the file server.
#[derive(Debug, thiserror::Error)]
pub enum DlnaError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the device did not answer in time")]
    Timeout,
    #[error("bad URL: {0}")]
    Url(String),
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("bad XML: {0}")]
    Xml(String),
    #[error("the device sent more data than allowed")]
    TooLarge,
    #[error("not a usable media renderer: {0}")]
    Device(String),
    #[error("the TV refused: UPnP error {code} ({description})")]
    Upnp { code: u32, description: String },
    #[error("cannot play this file: {0}")]
    Unsupported(String),
}
