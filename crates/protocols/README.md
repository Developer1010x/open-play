# crates/protocols

The crates that speak one casting protocol each. They hold the protocol only; capture and pipelines are in `crates/media`.

| Name | What it holds |
|---|---|
| `openplay-airplay/` | [openplay-airplay](openplay-airplay/README.md): AirPlay mirroring and audio (RAOP), sender side. |
| `openplay-airplay-rx/` | [openplay-airplay-rx](openplay-airplay-rx/README.md): OpenPlay's own AirPlay receiver, so an iPhone, iPad or Mac can mirror to OpenPlay through the Allow screen and code. |
| `openplay-airplay-rx-jni/` | [openplay-airplay-rx-jni](openplay-airplay-rx-jni/README.md): the Rust AirPlay receiver for the Android app, over JNI. |
| `openplay-miracast/` | [openplay-miracast](openplay-miracast/README.md): Miracast / Wi-Fi Display, sender side. |
| `openplay-dlna/` | [openplay-dlna](openplay-dlna/README.md): play a video, music or picture file on a UPnP/DLNA MediaRenderer. |
| `openplay-vnc/` | [openplay-vnc](openplay-vnc/README.md): view-only VNC (RFB) client core that gives an RGBA `Frame`. |
| `openplay-airdrop/` | [openplay-airdrop](openplay-airdrop/README.md): the receiving side of the AirDrop file protocol above the radio link, "Everyone" mode only; never tried with an Apple device. |
| `openplay-ipp/` | [openplay-ipp](openplay-ipp/README.md): Print Inbox, a driverless IPP printer that hands each job to the caller as a question. Never tried with an iPhone. |

Status of each crate is in its own README. Project overview: [the repo root README](../../README.md).
