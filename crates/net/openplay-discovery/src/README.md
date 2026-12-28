# crates/net/openplay-discovery/src

Source of the `openplay-discovery` crate: mDNS advertisement of an OpenPlay receiver, and browsing for OpenPlay, AirPlay and Miracast receivers.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Re-exports the types and holds the service type constants, `DiscoveryError` and `DiscoveryEvent`. |
| `advertiser.rs` | `ReceiverAdvertiser`: registers and unregisters this receiver's `_openplay._tcp` service. |
| `browser.rs` | `ReceiverBrowser`: finds OpenPlay receivers. A record without a usable address, port or valid certificate fingerprint is not reported. |
| `record.rs` | The TXT record of an OpenPlay receiver, and the cleaning of names and fingerprints that come from the network. |
| `address.rs` | Sorts the addresses mDNS reports for a receiver, so the order is stable and the likelier ones come first. |
| `airplay_browser.rs` | `AirPlayBrowser`: finds AirPlay receivers. |
| `airplay_record.rs` | The TXT record of an AirPlay receiver, parsed into fields. |
| `raop_lookup.rs` | A one-off lookup of an AirPlay receiver's audio service, `_raop._tcp`. |
| `miracast_browser.rs` | `MiracastBrowser`: finds Miracast receivers on the mDNS service types such displays use. |

Status and usage are in the crate's README: [../README.md](../README.md).
