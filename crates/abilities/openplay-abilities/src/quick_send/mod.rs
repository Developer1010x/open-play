//! Quick Send, first slice (card #96): the rules for receiving files, with no
//! transport, no window and no wire change. Built and unit-tested only; it has
//! never moved a file between two machines.
//!
//! - [`sanitize_file_name`]: a name announced by a remote sender is one plain
//!   file name or an error. Hostile names are refused, never "repaired".
//! - [`choose_destination`] and [`install`]: a place in a base directory that
//!   never overwrites and never leaves that directory.
//! - [`QuickSend`]: the one incoming transfer, `Offered -> (Accepted |
//!   Declined) -> Receiving -> Verified | Failed`. Each transfer needs its own
//!   Allow from a person, even under an "always" [`Ability::Files`] grant.
//!   There is no timeout that accepts; a clock jump changes nothing.
//!
//! Only the temp-file helpers in [`dest`] touch the disk, and only to create
//! and rename files in the base directory. Nothing here opens, runs or
//! previews a received file, and nothing logs a name or a byte.
//!
//! [`Ability::Files`]: crate::Ability::Files

mod dest;
mod name;
mod transfer;

pub use dest::{choose_destination, create_temp, install, temp_path, DestError};
pub use name::{sanitize_file_name, NameError, MAX_NAME_BYTES};
pub use transfer::{
    Decision, FailReason, FileOffer, IncomingOffer, Limits, OfferError, QuickSend, ReceiveError,
    StartedFile, TransferId, TransferState, VerifiedFile,
};
