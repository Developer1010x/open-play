# openplay-ipp

Print Inbox: OpenPlay poses as a driverless IPP printer on the local network,
so that the Print menu of an iPhone, iPad or Mac can send it a photo or a
document.

**Never tried with an iPhone, iPad or Mac.** What an Apple device needs before
it lists a printer is written from memory and was not checked online. **The
connection is not encrypted**: it is plain HTTP on the local network.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The manifest. No GStreamer; builds on Linux, macOS and Windows. |
| `src/` | [The library](src/README.md). |
