//! A view-only VNC (RFB) client core.
//!
//! [`Viewer::connect`] takes any connected byte stream (a `TcpStream`, a TLS
//! stream, or a `tokio::io::duplex` half in a test), speaks RFB to it, and keeps
//! a [`Frame`] up to date. Nothing here draws or owns a socket.
//!
//! # What it does
//!
//! * RFB 3.3, 3.7 and 3.8 handshake; security type None, and VNC Auth only when
//!   the caller opts in (see below). Any other security type (TLS, VeNCrypt,
//!   RSA-AES and so on) is refused.
//! * Asks the server for 32-bit RGBA pixels, and for the encodings Raw, CopyRect
//!   and DesktopSize. ZRLE, TRLE and Tight are decoded by the engine but are not
//!   asked for here yet (slice 3 of `docs/vnc-design.md`).
//! * Sends only `FramebufferUpdateRequest` (incremental after the first one) and
//!   the setup messages. **It never sends a key, a pointer move or clipboard
//!   text**, and discards the server's clipboard. The `ClientInit` shared flag is
//!   set, so viewing does not disconnect whoever is already using that screen.
//!
//! # Engine
//!
//! The protocol engine is the `vnc-rs` crate (decision and evidence in
//! `docs/vnc-design.md`, "Slice 0 result"). This crate adds what a receiver
//! needs on top of it: our own limits, a bounds-checked compositor, a CopyRect
//! that is correct when source and destination overlap, a sanitised server
//! name, and `Debug` output that never contains pixels.
//!
//! # Security
//!
//! * **VNC password authentication is weak.** It is a DES challenge keyed by the
//!   first 8 bytes of the password: anyone who can see the exchange can crack it
//!   offline, and the screen itself crosses the network unencrypted. It is
//!   therefore **refused unless the caller passes [`Auth::VncPassword`]**. With
//!   the default [`Auth::NoneOnly`], a server that asks for a password gets
//!   [`Error::AuthNotAllowed`] before any password is looked at. Use it on a
//!   trusted LAN or inside an SSH or VPN tunnel only.
//! * The server is untrusted. Framebuffer size, pixels, rectangle rate and name
//!   length are capped ([`Limits`]); a rectangle outside the framebuffer is an
//!   error, never a partial write; a stream that ends in the middle of a message
//!   is [`Error::Closed`], never a panic.
//! * The password is held in memory only and is not zeroised (`vnc-rs` copies
//!   it). Screen pixels, passwords and clipboard text are not in `Debug`
//!   output or in this crate's logs.
//! * The server name is text chosen by the remote machine. It is stripped of
//!   control, bidi and zero-width characters and cut to [`MAX_NAME_CHARS`]
//!   before it is exposed. A UI must still treat it as untrusted.

mod frame;
mod viewer;

pub use frame::{Frame, Region};
pub use viewer::{
    Auth, Error, Limits, Options, Update, Viewer, MAX_NAME_CHARS, MAX_NAME_ENGINE_BYTES,
};
