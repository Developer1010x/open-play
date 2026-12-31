# crates/protocols/openplay-ipp/src

The Print Inbox library. Status and limits: [the crate README](../README.md).

| Name | What it holds |
|---|---|
| `lib.rs` | The module list and what the crate is. |
| `attr.rs` | IPP messages (RFC 8010 shapes): encode, bounded decode, a `Debug` that shows no name and no text, and a scanner that finds the end of the attributes while they arrive. |
| `http.rs` | The HTTP request head (through `httparse`) with every rule that refuses a request, Content-Length and chunked bodies, `100 Continue`, the response, the timeouts. |
| `printer.rs` | The printer's identity: its attributes, a job's attributes, the mDNS TXT record, and the cut to `requested-attributes`. |
| `advertise.rs` | The mDNS announcement: `_ipp._tcp` with the `_universal` subtype, and the goodbye when it is dropped. |
| `gate.rs` | One job at a time: received, then asked. The answer, the sender's cancel, the cooldown per `Origin` (an IPv4 address or an IPv6 /64) after a refusal, a cancelled question or a job given up, the gap between two questions, and `State`, what the caller shows. No timer accepts. |
| `spool.rs` | The private folder (0700) a job waits in, its files (0600, made new), the sweep at start. |
| `name.rs` | The file name a job is saved under: the job name through Quick Send's `sanitize_file_name`, else "Printed <date>". |
| `server.rs` | `PrintInbox`: the listener and its connection limits, the eight operations, the magic-byte check, the deadlines for a document and for a Create-Job with no document, the state the caller watches, `accept` (saves with Quick Send's `install`) and `refuse`. |
