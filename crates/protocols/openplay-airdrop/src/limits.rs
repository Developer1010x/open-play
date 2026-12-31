//! Every bound the receiver puts on a sender: sizes, counts and times.
//! A time here can only refuse or end something; none of them accepts.

use std::time::Duration;

/// The bounds of one [`crate::Receiver`]. The defaults are the ones to ship;
/// the tests make some of them small.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Connections served at once. One more is closed at once.
    pub max_connections: usize,
    /// Connections served at once from one address.
    pub max_per_address: usize,
    /// Requests answered on one connection; the last one closes it.
    pub max_requests: usize,
    /// A connection older than this gets no further request. A request that
    /// is under way ends by its own limits.
    pub connection_time: Duration,
    /// The HTTP request line and headers together.
    pub max_head_bytes: usize,
    /// The body of `/Discover`.
    pub max_discover_bytes: usize,
    /// The body of `/Ask` (it may hold a small picture of the file). The
    /// reader's own budget (`bplist.rs`) bounds what it can unfold into.
    pub max_ask_bytes: usize,
    /// One upload: the unpacked archive, and the packed bytes too.
    pub max_upload_bytes: u64,
    /// Files and folders announced in one `/Ask`, and files, and folders,
    /// in one archive.
    pub max_files: usize,
    /// Folders below one another in a received folder.
    pub max_depth: usize,
    /// Unpacked bytes allowed for each packed byte (after [`RATIO_SLACK`]).
    pub max_ratio: u64,
    /// The TLS handshake must finish within this, and so must the body of
    /// `/Discover` or `/Ask`.
    pub request_time: Duration,
    /// A connection with no whole request head within this is closed. It is
    /// also how long a connection may rest between two requests.
    pub idle_time: Duration,
    /// An upload that sends nothing for this long is ended.
    pub stall_time: Duration,
    /// An upload longer than this is ended.
    pub upload_time: Duration,
    /// A question nobody answered within this is refused.
    pub ask_time: Duration,
    /// An accepted offer whose upload has not started within this is dropped.
    pub grant_time: Duration,
    /// After a person refuses, or a question gets no answer in time, the
    /// same address is refused without a question for this long.
    pub refusal_cooldown: Duration,
    /// After any question ends, no new one is raised for this long, whoever
    /// asks: a crowd of addresses cannot keep a prompt on the screen.
    pub question_gap: Duration,
}

/// Unpacked bytes always allowed, whatever the ratio: a tiny archive of an
/// empty file is all header.
pub const RATIO_SLACK: u64 = 1024 * 1024;

/// Longest path of one archive entry, in bytes.
pub const MAX_PATH_BYTES: usize = 1024;

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 16,
            max_per_address: 2,
            max_requests: 32,
            connection_time: Duration::from_secs(2 * 60 * 60),
            max_head_bytes: 8 * 1024,
            max_discover_bytes: 64 * 1024,
            max_ask_bytes: 512 * 1024,
            max_upload_bytes: 2 * 1024 * 1024 * 1024,
            max_files: 100,
            max_depth: 16,
            max_ratio: 200,
            request_time: Duration::from_secs(20),
            idle_time: Duration::from_secs(60),
            stall_time: Duration::from_secs(20),
            upload_time: Duration::from_secs(60 * 60),
            ask_time: Duration::from_secs(120),
            grant_time: Duration::from_secs(60),
            refusal_cooldown: Duration::from_secs(30),
            question_gap: Duration::from_secs(3),
        }
    }
}
