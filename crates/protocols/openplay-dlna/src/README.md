# crates/protocols/openplay-dlna/src

The source of `openplay-dlna`: play a media file on a UPnP/DLNA MediaRenderer.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list, the re-exports and the error type. |
| `ssdp.rs` | SSDP search for MediaRenderers. |
| `description.rs` | Device description parsing: the renderer's name and the control URLs of its services. |
| `soap.rs` | AVTransport control over SOAP. |
| `server.rs` | A one-file HTTP server the TV fetches the media from. |
| `session.rs` | One file playing on one renderer: the file server, the SOAP calls and the polling that notices when playback ends. |
| `http.rs` | A minimal HTTP client for device descriptions and SOAP calls, to IP addresses only. |
| `xml.rs` | A small, bounded XML tree for device descriptions and SOAP replies. |

Status and usage: [the crate README](../README.md).
