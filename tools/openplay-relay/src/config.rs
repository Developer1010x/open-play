//! `RelayConfig`: the limits and timers of a relay, and their defaults.
use openplay_reach::message::{MAX_FRAME_BYTES, PING_INTERVAL};
use std::net::IpAddr;
use std::time::Duration;

/// Limits and timers of a relay. The defaults are choices, not measurements.
///
/// "Per address" means one IPv4 address, or one IPv6 /64. A customer can have many
/// /64s, so all of them in one /48 together have a limit too, see `ipv6_site_factor`.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Time to finish TLS, the WebSocket upgrade and the first message.
    pub handshake_timeout: Duration,
    /// A connection from which nothing came for this long is closed. Must be longer
    /// than the 30 s between the keepalive pings inside a pipe.
    pub idle_timeout: Duration,
    /// A peer which takes no data for this long is closed.
    pub stall_timeout: Duration,
    /// How often a parked receiver is pinged.
    pub ping_interval: Duration,
    /// How long an ID is valid. Clients refuse more than
    /// [`MAX_ID_TTL`](openplay_reach::message::MAX_ID_TTL).
    pub id_ttl: Duration,
    /// Time from a sender's request to a refusal, the same for every reason.
    pub refusal_delay: Duration,

    /// The biggest WebSocket frame.
    pub max_frame_bytes: usize,
    /// Bytes one pipe may carry, both directions together.
    pub max_pipe_bytes: u64,
    /// Bytes per second over all pipes. Above it pipes get slower, not closed.
    pub bytes_per_second: u64,

    /// All connections, in whatever state. A pipe needs two.
    pub max_connections: usize,
    pub max_connections_per_ip: usize,
    /// How many times the limits per address a whole IPv6 /48 gets.
    pub ipv6_site_factor: u32,
    pub max_parked: usize,
    pub max_parked_per_ip: usize,
    pub max_pipes: usize,
    /// Counted for the sender's address.
    pub max_pipes_per_ip: usize,
    /// New connections in one minute from one address.
    pub connections_per_minute_per_ip: u32,

    /// Wrong IDs one address may send before it has to wait.
    pub failures_per_ip: u32,
    /// The first wait. It doubles with each further wrong ID.
    pub failure_backoff: Duration,
    pub failure_backoff_max: Duration,
    /// Wrong IDs are forgotten after this long without a new one.
    pub failure_memory: Duration,
    /// Wrong IDs in one minute from everyone, at which a warning is logged. Nobody is
    /// refused for it.
    pub failures_alarm_per_minute: u32,

    /// Reverse proxies whose `X-Forwarded-For` is believed. Empty means the header
    /// is never read. If set, connections from anywhere else are refused.
    pub trusted_proxies: Vec<IpAddr>,

    /// How often the counters are logged.
    pub stats_interval: Duration,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            handshake_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(90),
            stall_timeout: Duration::from_secs(30),
            ping_interval: PING_INTERVAL,
            id_ttl: Duration::from_secs(15 * 60),
            refusal_delay: Duration::from_secs(1),
            max_frame_bytes: MAX_FRAME_BYTES,
            max_pipe_bytes: 1024 * 1024,
            bytes_per_second: 10 * 1024 * 1024,
            // Fits in the 1024 open files a Linux process gets by default.
            max_connections: 900,
            max_connections_per_ip: 64,
            ipv6_site_factor: 4,
            max_parked: 400,
            max_parked_per_ip: 20,
            max_pipes: 200,
            max_pipes_per_ip: 20,
            connections_per_minute_per_ip: 60,
            failures_per_ip: 10,
            failure_backoff: Duration::from_secs(30),
            failure_backoff_max: Duration::from_secs(60 * 60),
            failure_memory: Duration::from_secs(10 * 60),
            failures_alarm_per_minute: 1000,
            trusted_proxies: Vec::new(),
            stats_interval: Duration::from_secs(5 * 60),
        }
    }
}
