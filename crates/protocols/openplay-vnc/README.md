# openplay-vnc

View-only VNC (RFB) client core: connect over any async stream, get an RGBA
`Frame`. Built on `vnc-rs`; limits, compositor and API are ours. No input is
ever sent, VNC password login needs an explicit opt-in. Built and tested against
a scripted in-process server only; **never tried against a real VNC server.**
Design and spike result: [`docs/vnc-design.md`](../../../docs/vnc-design.md).
