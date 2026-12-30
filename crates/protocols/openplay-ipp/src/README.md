# crates/protocols/openplay-ipp/src

The Print Inbox library. Status and limits: [the crate README](../README.md).

| Name | What it holds |
|---|---|
| `lib.rs` | The module list and what the crate is. |
| `attr.rs` | IPP messages (RFC 8010 shapes): encode, bounded decode, and a scanner that finds the end of the attributes while they arrive. |
| `http.rs` | The HTTP request head (through `httparse`) with every rule that refuses a request, Content-Length and chunked bodies, `100 Continue`, the response, the timeouts. |
