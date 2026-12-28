//! Command line of `openplay-relay`.

use crate::RelayConfig;
use anyhow::{bail, ensure, Context, Result};
use clap::Parser;
use openplay_reach::message::MAX_ID_TTL;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The keepalive inside a pipe comes every 30 s. A relay must allow for one which
/// is lost.
const SHORTEST_IDLE_SECS: u64 = 60;

/// Self-hosted relay for OpenPlay Reach. EXPERIMENTAL.
///
/// A receiver and a sender on different networks meet here. The relay passes on
/// the bytes of their connection and cannot read them. Video does not go through it.
#[derive(Parser, Debug)]
#[command(name = "openplay-relay", version)]
pub struct Args {
    /// Address and port to listen on
    #[arg(long, default_value = "0.0.0.0:8443")]
    pub listen: SocketAddr,

    /// TLS certificate chain, a PEM file. Restart the relay after renewing it
    #[arg(long, requires = "tls_key", value_name = "FILE")]
    pub tls_cert: Option<PathBuf>,

    /// Private key of the certificate, a PEM file
    #[arg(long, requires = "tls_cert", value_name = "FILE")]
    pub tls_key: Option<PathBuf>,

    /// IP address of your reverse proxy (can be repeated).
    ///
    /// Only connections from it are accepted then, and the last address in their
    /// X-Forwarded-For header is taken as the client. The proxy must add that header
    /// itself, to every request. Without this option the header is ignored
    #[arg(long, value_name = "IP")]
    pub trusted_proxy: Vec<IpAddr>,

    /// Minutes an ID is valid
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..=MAX_ID_TTL.as_secs() / 60))]
    pub id_minutes: u64,

    /// Seconds without any data after which a connection is closed
    #[arg(long, default_value_t = 90, value_parser = clap::value_parser!(u64).range(SHORTEST_IDLE_SECS..=3600))]
    pub idle_seconds: u64,

    /// Seconds to finish connecting
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=60))]
    pub handshake_seconds: u64,

    /// Seconds a peer may take no data before it is closed
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=600))]
    pub stall_seconds: u64,

    /// Milliseconds before a wrong ID is answered
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u64).range(0..=5000))]
    pub refusal_delay_ms: u64,

    /// KiB one frame may have
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u64).range(64..=1024))]
    pub max_frame_kib: u64,

    /// KiB one pipe may carry in its life, both directions together
    #[arg(long, default_value_t = 1024, value_parser = clap::value_parser!(u64).range(64..=1_048_576))]
    pub max_pipe_kib: u64,

    /// KiB per second over all pipes
    #[arg(long, default_value_t = 10_240, value_parser = clap::value_parser!(u64).range(1..=10_485_760))]
    pub max_kib_per_second: u64,

    /// Connections in total. A pipe needs two, and each needs an open file
    #[arg(long, default_value_t = 900, value_parser = limit())]
    pub max_connections: u32,

    /// Connections from one address (for IPv6, one /64 network)
    #[arg(long, default_value_t = 64, value_parser = limit())]
    pub max_connections_per_ip: u32,

    /// How many times the limits per address all of one IPv6 /48 may use together
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=1000))]
    pub ipv6_site_factor: u32,

    /// Receivers waiting, in total
    #[arg(long, default_value_t = 400, value_parser = limit())]
    pub max_parked: u32,

    /// Receivers waiting from one address
    #[arg(long, default_value_t = 20, value_parser = limit())]
    pub max_parked_per_ip: u32,

    /// Pipes in total
    #[arg(long, default_value_t = 200, value_parser = limit())]
    pub max_pipes: u32,

    /// Pipes of senders from one address
    #[arg(long, default_value_t = 20, value_parser = limit())]
    pub max_pipes_per_ip: u32,

    /// New connections per minute from one address
    #[arg(long, default_value_t = 60, value_parser = limit())]
    pub connections_per_minute_per_ip: u32,

    /// Wrong IDs from one address before it has to wait
    #[arg(long, default_value_t = 10, value_parser = limit())]
    pub failures_per_ip: u32,

    /// Seconds of the first wait after too many wrong IDs. It doubles each time
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub failure_backoff_seconds: u64,

    /// Wrong IDs per minute from everyone, at which a warning is logged
    #[arg(long, default_value_t = 1000, value_parser = limit())]
    pub failures_alarm_per_minute: u32,

    /// Also log each step, with the first two characters of the ID. Leave this off
    #[arg(long)]
    pub verbose: bool,
}

fn limit() -> clap::builder::RangedI64ValueParser<u32> {
    clap::value_parser!(u32).range(1..=1_000_000)
}

impl Args {
    /// Checks the arguments and turns them into a [`RelayConfig`].
    pub fn relay_config(&self) -> Result<RelayConfig> {
        ensure!(
            self.max_connections >= 2,
            "--max-connections must be at least 2, a pipe needs two"
        );
        if self.tls_cert.is_none()
            && self.trusted_proxy.is_empty()
            && !self.listen.ip().is_loopback()
        {
            bail!(
                "Without TLS the IDs would cross the network readable. Give --tls-cert and \
                 --tls-key, or name the reverse proxy which does TLS with --trusted-proxy"
            );
        }
        Ok(RelayConfig {
            handshake_timeout: Duration::from_secs(self.handshake_seconds),
            idle_timeout: Duration::from_secs(self.idle_seconds),
            stall_timeout: Duration::from_secs(self.stall_seconds),
            id_ttl: Duration::from_secs(self.id_minutes * 60),
            refusal_delay: Duration::from_millis(self.refusal_delay_ms),
            max_frame_bytes: self.max_frame_kib as usize * 1024,
            max_pipe_bytes: self.max_pipe_kib * 1024,
            bytes_per_second: self.max_kib_per_second * 1024,
            max_connections: self.max_connections as usize,
            max_connections_per_ip: self.max_connections_per_ip as usize,
            ipv6_site_factor: self.ipv6_site_factor,
            max_parked: self.max_parked as usize,
            max_parked_per_ip: self.max_parked_per_ip as usize,
            max_pipes: self.max_pipes as usize,
            max_pipes_per_ip: self.max_pipes_per_ip as usize,
            connections_per_minute_per_ip: self.connections_per_minute_per_ip,
            failures_per_ip: self.failures_per_ip,
            failure_backoff: Duration::from_secs(self.failure_backoff_seconds),
            failures_alarm_per_minute: self.failures_alarm_per_minute,
            trusted_proxies: self.trusted_proxy.clone(),
            ..RelayConfig::default()
        })
    }

    /// Reads the certificate, if one was given.
    pub fn tls_config(&self) -> Result<Option<Arc<rustls::ServerConfig>>> {
        let (Some(cert), Some(key)) = (&self.tls_cert, &self.tls_key) else {
            return Ok(None);
        };
        let unreadable = || format!("Cannot read the certificate {}", cert.display());
        let chain = CertificateDer::pem_file_iter(cert)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .with_context(unreadable)?;
        ensure!(!chain.is_empty(), "{} has no certificate", cert.display());
        let key = PrivateKeyDer::from_pem_file(key)
            .with_context(|| format!("Cannot read the private key {}", key.display()))?;

        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("Cannot set the TLS versions")?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .context("The certificate and the private key cannot be used together")?;
        Ok(Some(Arc::new(config)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &str) -> Result<RelayConfig> {
        let args = std::iter::once("openplay-relay").chain(args.split_whitespace());
        Args::try_parse_from(args)?.relay_config()
    }

    #[test]
    fn the_command_line_is_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn the_defaults_of_the_command_line_are_those_of_the_config() {
        let parsed = parse("--listen 127.0.0.1:0").unwrap();
        assert_eq!(
            format!("{parsed:?}"),
            format!("{:?}", RelayConfig::default())
        );
    }

    #[test]
    fn plain_text_needs_loopback_or_a_named_proxy() {
        assert!(parse("--listen 0.0.0.0:8443").is_err());
        assert!(parse("--listen 0.0.0.0:8443 --tls-cert a --tls-key b").is_ok());
        assert!(parse("--listen 127.0.0.1:8443").is_ok());
        let proxied = parse("--listen 0.0.0.0:8443 --trusted-proxy 10.0.0.2").unwrap();
        assert_eq!(proxied.trusted_proxies, [IpAddr::from([10, 0, 0, 2])]);
    }

    #[test]
    fn bad_values_are_refused() {
        for bad in [
            "--idle-seconds 30",
            "--max-pipes 0",
            "--tls-cert only.pem",
            "--trusted-proxy everyone",
            "--listen 8443",
            "--max-connections 1",
        ] {
            assert!(
                parse(&format!("--listen 127.0.0.1:0 {bad}")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_missing_or_wrong_certificate_file_is_named_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        for file in [dir.path().join("missing.pem"), empty] {
            let name = file.display().to_string();
            let args = ["openplay-relay", "--tls-cert", &name, "--tls-key", &name];
            let error = Args::try_parse_from(args)
                .unwrap()
                .tls_config()
                .unwrap_err();
            assert!(format!("{error:#}").contains(&name), "{error:#}");
        }
    }
}
