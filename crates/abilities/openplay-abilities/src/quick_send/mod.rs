//! Quick Send, first slice (card #96): the rules for receiving files, with no
//! transport, no window and no wire change. Built and unit-tested only; it has
//! never moved a file between two machines.
//!
//! - [`sanitize_file_name`]: a name announced by a remote sender is one plain
//!   file name or an error. Hostile names are refused, never "repaired".
//! - [`choose_destination`] and [`install`]: a place in a base directory that
//!   never overwrites and never leaves that directory.
//! - [`Frame`]: the messages on the `files` data channel and how they are
//!   written (card #96, transfer slice 1). Read and written only; nothing
//!   sends them yet.
//! - [`Sender`] and [`Receiver`]: the two ends of a transfer over those
//!   frames. They have no channel of their own; the caller carries the
//!   frames, so both ends run against each other in the tests with no
//!   network. No app calls them yet.
//! - Compression ([`BlockJob`]): when both ends agree, file bytes can go as
//!   packed blocks. The sender offers it only when made with
//!   [`Sender::compressing`].
//! - [`QuickSend`]: the one incoming transfer, `Offered -> (Accepted |
//!   Declined) -> Receiving -> Verified | Failed`. Each transfer needs its own
//!   Allow from a person, even under an "always" [`Ability::Files`] grant.
//!   There is no timeout that accepts; a clock jump changes nothing.
//!
//! Only the temp-file helpers in `dest` touch the disk, and only to create
//! and rename files in the base directory, and to remove half files that
//! OpenPlay itself left there ([`remove_stale_temps`]). Nothing here opens, runs or
//! previews a received file, and nothing logs a name or a byte.
//!
//! [`Ability::Files`]: crate::Ability::Files

mod block;
mod channel;
mod dest;
mod frame;
mod name;
mod receive;
mod send;
mod transfer;

pub use block::{BlockJob, PackedBlock, BLOCK_BYTES, BLOCK_FRAME_TYPE, COMPRESSION_NAME};
pub use channel::{Channel, ChannelError, Flush, Outbox, FILES_CHANNEL_LABEL};
pub use dest::{
    choose_destination, create_folder_root, create_temp, ensure_subdir, install,
    remove_stale_temps, temp_path, DestError, STALE_TEMP_AGE,
};
pub use frame::{
    Control, FailCode, FileEntry, Frame, FrameError, FRAME_VERSION, MAX_DATA_BYTES, MAX_FRAME_BYTES,
};
pub use name::{sanitize_file_name, NameError, MAX_NAME_BYTES};
pub use receive::{Receiver, ReceiverEvent, ACK_EVERY_BYTES, MAX_OFFER_BYTES};
pub use send::{
    BadName, NameProblem, PlanError, SendError, SendPlan, Sender, SenderEvent, WINDOW_BYTES,
};
pub use transfer::{
    Decision, FailReason, FileOffer, IncomingOffer, Limits, OfferError, QuickSend, ReceiveError,
    StartedFile, TransferId, TransferState, VerifiedFile,
};
