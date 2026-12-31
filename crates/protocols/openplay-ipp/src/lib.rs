//! Print Inbox: OpenPlay poses as a driverless IPP printer, so that the Print
//! menu of an iPhone, iPad or Mac can send it a photo or a document.
//!
//! **Never tried with an iPhone or an iPad.** What such a device needs to
//! list a printer is written from memory. The connection is plain HTTP on the
//! local network: it is not encrypted. See the crate README.
//!
//! Start a [`PrintInbox`], show a person the question while its state is
//! [`State::Asked`], and answer it with [`PrintInbox::accept`] or
//! [`PrintInbox::refuse`]. Nothing
//! in this crate answers for the person, and no timer does.
//!
//! - [`attr`]: IPP messages, encode and decode.
//! - [`http`]: the request head, the body and the response.
//! - [`printer`]: what the printer says about itself and about a job.
//! - [`advertise`]: the mDNS announcement.
//! - [`gate`]: one job at a time, the question, the cooldown.
//! - [`spool`]: the private folder a job waits in.
//! - [`name`]: the file name a job is saved under.
//! - [`server`]: the listener, the operations, accept and refuse.

pub mod advertise;
pub mod attr;
pub mod gate;
pub mod http;
pub mod name;
pub mod printer;
pub mod server;
pub mod spool;

pub use gate::{Format, JobId, Question, State, MIN_QUESTION_GAP, NAME_LABEL};
pub use server::{AnswerError, Config, PrintInbox, StartError};
