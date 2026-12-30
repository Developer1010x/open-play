//! Print Inbox: OpenPlay poses as a driverless IPP printer, so that the Print
//! menu of an iPhone, iPad or Mac can send it a photo or a document.
//!
//! **Never tried with an iPhone, iPad or Mac.** What such a device needs to
//! list a printer is written from memory. The connection is plain HTTP on the
//! local network: it is not encrypted. See the crate README.
//!
//! - [`attr`]: IPP messages, encode and decode.
//! - [`http`]: the request head, the body and the response.
//! - [`printer`]: what the printer says about itself and about a job.
//! - [`advertise`]: the mDNS announcement.

pub mod advertise;
pub mod attr;
pub mod http;
pub mod printer;
