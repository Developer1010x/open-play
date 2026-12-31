//! The receiving side of the AirDrop file protocol above the radio link, in
//! the open "Everyone" mode only: no Apple identity, no contact hashes.
//!
//! A [`Receiver`] serves on the one network interface its caller names
//! (`awdl0` on macOS, the interface of a separate AWDL program on Linux,
//! loopback in tests). The radio link itself (AWDL) is not this crate's job.
//!
//! - mDNS `_airdrop._tcp` with a random service id (`advertise`).
//! - HTTPS with a self-signed certificate: `POST /Discover`, `/Ask` and
//!   `/Upload`, bodies as binary property lists (`server`, `http`, `message`).
//! - `/Ask` raises a [`Question`] and waits for a person. No timer accepts;
//!   a time limit only refuses. One question at a time (`gate`).
//! - `/Upload` is a gzip cpio archive, unpacked as it arrives, with only the
//!   announced files, only plain files and folders, bounded in every way and
//!   never over an existing file (`upload`, `cpio`, [`Limits`]).
//!
//! **Never tried with an Apple device.** What is taken from the published
//! analyses of the protocol, what is from memory, and what a run with a real
//! iPhone must confirm are listed in the crate README.

pub mod advertise;
mod bplist;
pub mod cpio;
mod gate;
mod http;
mod limits;
mod message;
mod server;
mod upload;

pub use gate::Question;
pub use limits::{Limits, MAX_PATH_BYTES, RATIO_SLACK};
pub use message::{MessageError, OfferedFile};
pub use server::{
    Channels, Config, Event, Receiver, Request, RequestNote, StartError, DEFAULT_PORT,
};
pub use upload::{gzip, remove_stale_parts, unpack, SavedFile, UploadError, STALE_MARGIN};
