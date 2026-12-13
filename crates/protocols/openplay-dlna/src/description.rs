//! Device description parsing (UDA 1.0 section 2): the renderer's name and the
//! control URLs of its AVTransport and RenderingControl services.

use std::time::Duration;

use url::Url;

use crate::http::{request, socket_addr};
use crate::xml::{self, Element};
use crate::DlnaError;

/// Device descriptions are a few kilobytes; 256 KiB leaves room for big ones.
const MAX_DESCRIPTION: usize = 256 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest friendly name shown in the UI.
pub(crate) const MAX_NAME_CHARS: usize = 64;

const RENDERER_TYPE: &str = "urn:schemas-upnp-org:device:MediaRenderer:";
const AV_TRANSPORT: &str = "AVTransport";
const RENDERING_CONTROL: &str = "RenderingControl";

/// A UPnP service: its exact advertised type (used in SOAPACTION) and its
/// absolute control URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub service_type: String,
    pub control_url: Url,
}

/// A MediaRenderer that can be told to play a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderer {
    /// Friendly name, sanitised: no control characters, at most 64 characters.
    pub name: String,
    /// Unique device name (`uuid:...`), used to tell renderers apart.
    pub udn: String,
    /// Where the description was fetched from.
    pub location: Url,
    pub av_transport: Service,
    /// Parsed for later volume control; nothing calls it yet.
    pub rendering_control: Option<Service>,
}

/// Fetches and parses the description at `location`.
pub async fn fetch_renderer(location: Url) -> Result<Renderer, DlnaError> {
    let resp = request("GET", &location, &[], &[], MAX_DESCRIPTION, FETCH_TIMEOUT).await?;
    if resp.status != 200 {
        return Err(DlnaError::Http(format!(
            "description returned {}",
            resp.status
        )));
    }
    let text = std::str::from_utf8(&resp.body)
        .map_err(|_| DlnaError::Xml("description is not UTF-8".into()))?;
    parse_description(text, &location)
}

/// Parses a device description fetched from `location`.
///
/// Every URL in it is resolved against `URLBase` (or `location`) and must stay on
/// the same host as `location`, so a device cannot point our SOAP calls at some
/// other machine.
pub fn parse_description(xml: &str, location: &Url) -> Result<Renderer, DlnaError> {
    if xml.len() > MAX_DESCRIPTION {
        return Err(DlnaError::TooLarge);
    }
    let root = xml::parse(xml)?;
    if root.name != "root" {
        return Err(DlnaError::Device("root element is not <root>".into()));
    }
    let base = match root.child_text("URLBase").filter(|s| !s.is_empty()) {
        Some(b) => {
            let b = Url::parse(b).map_err(|e| DlnaError::Url(e.to_string()))?;
            same_host(&b, location)?;
            b
        }
        None => location.clone(),
    };
    let device = root
        .child("device")
        .and_then(find_renderer_device)
        .ok_or_else(|| DlnaError::Device("no MediaRenderer device".into()))?;

    let av_transport = find_service(device, AV_TRANSPORT, &base, location)?
        .ok_or_else(|| DlnaError::Device("no AVTransport service".into()))?;
    // RenderingControl is optional for us: a bad one does not lose the TV.
    let rendering_control = find_service(device, RENDERING_CONTROL, &base, location)
        .ok()
        .flatten();

    Ok(Renderer {
        name: sanitize_name(device.child_text("friendlyName").unwrap_or("")),
        udn: device.child_text("UDN").unwrap_or("").to_string(),
        location: location.clone(),
        av_transport,
        rendering_control,
    })
}

/// The device itself or an embedded one whose type is a MediaRenderer.
fn find_renderer_device(device: &Element) -> Option<&Element> {
    if device
        .child_text("deviceType")
        .is_some_and(|t| t.starts_with(RENDERER_TYPE))
    {
        return Some(device);
    }
    device
        .child("deviceList")?
        .children_named("device")
        .find_map(find_renderer_device)
}

fn find_service(
    device: &Element,
    kind: &str,
    base: &Url,
    location: &Url,
) -> Result<Option<Service>, DlnaError> {
    let Some(list) = device.child("serviceList") else {
        return Ok(None);
    };
    for service in list.children_named("service") {
        let Some(service_type) = service.child_text("serviceType") else {
            continue;
        };
        if !is_service_type(service_type, kind) {
            continue;
        }
        let control = service
            .child_text("controlURL")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DlnaError::Device(format!("{kind} has no controlURL")))?;
        let control_url = base
            .join(control)
            .map_err(|e| DlnaError::Url(e.to_string()))?;
        same_host(&control_url, location)?;
        return Ok(Some(Service {
            service_type: service_type.to_string(),
            control_url,
        }));
    }
    Ok(None)
}

/// `urn:schemas-upnp-org:service:<kind>:<digits>` and nothing else. The value
/// goes into the SOAPACTION header, so it is checked strictly.
fn is_service_type(s: &str, kind: &str) -> bool {
    let prefix = format!("urn:schemas-upnp-org:service:{kind}:");
    s.strip_prefix(&prefix)
        .is_some_and(|v| !v.is_empty() && v.len() <= 3 && v.bytes().all(|b| b.is_ascii_digit()))
}

fn same_host(url: &Url, location: &Url) -> Result<(), DlnaError> {
    let a = socket_addr(url)?;
    let b = socket_addr(location)?;
    if a.ip() != b.ip() {
        return Err(DlnaError::Url("URL points at a different host".into()));
    }
    Ok(())
}

/// What the UI shows. The name is chosen by whoever runs the device.
pub(crate) fn sanitize_name(raw: &str) -> String {
    let name: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "TV".to_string()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written in the shape real TVs send: a root device that is the renderer,
    /// three services, relative control URLs, an icon list and vendor extras.
    const SAMPLE: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0" xmlns:dlna="urn:schemas-dlna-org:device-1-0">
  <specVersion><major>1</major><minor>0</minor></specVersion>
  <device>
    <deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>
    <dlna:X_DLNADOC>DMR-1.50</dlna:X_DLNADOC>
    <friendlyName>Living Room &amp; Kitchen TV</friendlyName>
    <manufacturer>Example</manufacturer>
    <modelName>Model 55</modelName>
    <UDN>uuid:0a1b2c3d-0000-1000-8000-aabbccddeeff</UDN>
    <iconList><icon><mimetype>image/png</mimetype><width>48</width><height>48</height><depth>24</depth><url>/icon.png</url></icon></iconList>
    <serviceList>
      <service>
        <serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType>
        <serviceId>urn:upnp-org:serviceId:RenderingControl</serviceId>
        <SCPDURL>/RenderingControl/desc.xml</SCPDURL>
        <controlURL>/RenderingControl/control</controlURL>
        <eventSubURL>/RenderingControl/event</eventSubURL>
      </service>
      <service>
        <serviceType>urn:schemas-upnp-org:service:ConnectionManager:1</serviceType>
        <serviceId>urn:upnp-org:serviceId:ConnectionManager</serviceId>
        <SCPDURL>/ConnectionManager/desc.xml</SCPDURL>
        <controlURL>/ConnectionManager/control</controlURL>
        <eventSubURL>/ConnectionManager/event</eventSubURL>
      </service>
      <service>
        <serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
        <serviceId>urn:upnp-org:serviceId:AVTransport</serviceId>
        <SCPDURL>/AVTransport/desc.xml</SCPDURL>
        <controlURL>AVTransport/control</controlURL>
        <eventSubURL>/AVTransport/event</eventSubURL>
      </service>
    </serviceList>
  </device>
</root>"#;

    fn location() -> Url {
        Url::parse("http://192.168.1.40:9197/dmr/desc.xml").unwrap()
    }

    #[test]
    fn parses_a_renderer() {
        let r = parse_description(SAMPLE, &location()).unwrap();
        assert_eq!(r.name, "Living Room & Kitchen TV");
        assert_eq!(r.udn, "uuid:0a1b2c3d-0000-1000-8000-aabbccddeeff");
        assert_eq!(
            r.av_transport.service_type,
            "urn:schemas-upnp-org:service:AVTransport:1"
        );
        // Relative without a slash resolves against the description's directory.
        assert_eq!(
            r.av_transport.control_url.as_str(),
            "http://192.168.1.40:9197/dmr/AVTransport/control"
        );
        assert_eq!(
            r.rendering_control.unwrap().control_url.as_str(),
            "http://192.168.1.40:9197/RenderingControl/control"
        );
    }

    #[test]
    fn finds_an_embedded_renderer_and_uses_urlbase() {
        let xml = r#"<root xmlns="urn:schemas-upnp-org:device-1-0">
  <URLBase>http://192.168.1.40:8080/</URLBase>
  <device><deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType><friendlyName>Box</friendlyName>
    <deviceList><device>
      <deviceType>urn:schemas-upnp-org:device:MediaRenderer:2</deviceType>
      <friendlyName>Box Player</friendlyName><UDN>uuid:inner</UDN>
      <serviceList><service>
        <serviceType>urn:schemas-upnp-org:service:AVTransport:2</serviceType>
        <controlURL>/avt</controlURL>
      </service></serviceList>
    </device></deviceList>
  </device></root>"#;
        let r = parse_description(xml, &location()).unwrap();
        assert_eq!(r.name, "Box Player");
        assert_eq!(
            r.av_transport.control_url.as_str(),
            "http://192.168.1.40:8080/avt"
        );
        assert!(r.rendering_control.is_none());
    }

    #[test]
    fn refuses_urls_on_other_hosts() {
        let evil = SAMPLE.replace(
            "<controlURL>AVTransport/control</controlURL>",
            "<controlURL>http://10.0.0.1/admin</controlURL>",
        );
        assert!(parse_description(&evil, &location()).is_err());
        let base = SAMPLE.replace(
            "<specVersion>",
            "<URLBase>http://127.0.0.1:22/</URLBase><specVersion>",
        );
        assert!(parse_description(&base, &location()).is_err());
    }

    #[test]
    fn refuses_odd_service_types_and_missing_transport() {
        let odd = SAMPLE.replace(
            "service:AVTransport:1<",
            "service:AVTransport:1\r\nX-Injected: 1<",
        );
        assert!(parse_description(&odd, &location()).is_err());
        let no_renderer = SAMPLE.replace("device:MediaRenderer:1", "device:MediaServer:1");
        assert!(parse_description(&no_renderer, &location()).is_err());
        assert!(parse_description("<html><body>hi</body></html>", &location()).is_err());
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(sanitize_name("  \u{7}TV\u{1b}[2J "), "TV[2J");
        assert_eq!(sanitize_name("\n\t"), "TV");
        assert_eq!(
            sanitize_name(&"x".repeat(500)).chars().count(),
            MAX_NAME_CHARS
        );
    }

    #[test]
    fn refuses_oversized_descriptions() {
        let big = format!("<root>{}</root>", " ".repeat(MAX_DESCRIPTION));
        assert!(matches!(
            parse_description(&big, &location()),
            Err(DlnaError::TooLarge)
        ));
    }
}
