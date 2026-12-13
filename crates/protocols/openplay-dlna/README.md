# openplay-dlna

Play a video, music or picture file on a UPnP/DLNA MediaRenderer, which is what
most smart TVs offer for "play this from the network". The TV fetches the file
over HTTP and decodes it itself; nothing is captured, encoded or transcoded.

## Status: not tried on a real TV

Covered by unit tests and an in-process session against a scripted renderer on
loopback (`tests/fake_renderer.rs`). A fake agrees with whatever we send, so
whether a given TV accepts our metadata, our DLNA headers or the file's format is
unknown until someone plays a file on one and reports back.

## Flow

1. `discover_renderers` multicasts an SSDP `M-SEARCH` for
   `urn:schemas-upnp-org:device:MediaRenderer:1` to `239.255.255.250:1900`
   (TTL 4) and collects replies for a few seconds.
2. For each reply whose `LOCATION` is on the host that sent it, the device
   description is fetched and parsed (`parse_description`): friendly name,
   UDN, and the control URLs of `AVTransport` (required) and
   `RenderingControl` (parsed, not used yet).
3. `MediaSession::spawn` starts a `FileServer` for the chosen file, then calls
   `Stop`, `SetAVTransportURI` (with minimal DIDL-Lite metadata) and `Play`,
   and polls `GetTransportInfo` every 2 s. The session ends when the TV goes
   back to `STOPPED`/`NO_MEDIA_PRESENT` after playing, when the user stops it,
   or after three failed polls. The file server stops with the session.

Action names and arguments were checked against the UPnP AVTransport:1 Service
Template 1.01 (section 2.4); the SSDP request, SOAP envelope, `SOAPACTION`
header and fault shape against the UPnP Device Architecture 1.0.

## Security

- **File server:** binds only the interface that routes to the TV, accepts only
  the TV's address (others get `403`), and serves exactly one path,
  `/<128 random bits>/media.<ext>`, compared as a whole string (everything else
  is `404`; there are no listings and no file-system lookups from the request).
  `GET` and `HEAD` only. Request heads are capped at 8 KiB and 10 s, connections
  at 16. Only known media extensions are served.
- **Device input is untrusted:** HTTP responses are capped (256 KiB for
  descriptions, 64 KiB for SOAP) with 5 s deadlines; only `http://` to an IP
  literal is ever contacted, so no DNS; every URL in a description must stay on
  the device's host; service types must match
  `urn:schemas-upnp-org:service:<Kind>:<digits>` before they reach a header;
  XML depth and element count are capped and custom entities are never
  expanded; names are stripped of control characters and truncated.
- **Escaping:** every SOAP argument is XML-escaped, and DIDL-Lite is built
  escaped and then escaped again as an argument.

## Not done

- Volume (RenderingControl `SetVolume`), seeking, and a position bar.
- SSDP `NOTIFY`/`byebye`: a TV that leaves stays listed until the next search.
- IPv6 SSDP (`FF02::C`).
- Subtitles, playlists, transcoding of formats the TV cannot play.
