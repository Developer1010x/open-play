//! The command line of the `openplay` binary, for scripts and hotkeys:
//! `openplay list` and `openplay cast --to <name|address>`; `openplay view`
//! opens the Remote View window (the one command here that has a window).
//!
//! The casting itself is the sender library's: the same `start_*_cast` functions
//! and the same [`CastControl`] the window uses. This file only finds the
//! receiver, asks for the approval code on the terminal and turns Ctrl-C into
//! Stop.

use std::collections::BTreeMap;
use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use anyhow::{bail, Context as _};
use clap::{Subcommand, ValueEnum};
use openplay_common::AppConfig;
use openplay_crypto::pairing::CODE_DIGITS;
use openplay_discovery::{
    AirPlayBrowser, DiscoveryError, DiscoveryEvent, MiracastBrowser, ReceiverBrowser,
};
use openplay_pipeline::Crop;
use openplay_sender::{
    start_airplay_cast, start_miracast_cast, start_openplay_cast, CastControl, CastSettings,
    DiscoveredReceiver, MiracastMode, MiracastReceiver, OpenPlayTarget, Protocol, StayAwake,
};
use tokio::sync::mpsc;
use tracing::warn;

/// How long `cast --to <name>` looks for the receiver. Only a name that is not
/// there costs all of it. A receiver whose first packet has no usable address is
/// asked for one over the next 3 seconds, so there must be time for that also
/// when the first packet itself is late.
const FIND_LIMIT: Duration = Duration::from_secs(10);
/// Once the receiver is seen, wait this much more. mDNS gives the addresses bit
/// by bit, and the first event often has only link-local ones.
const SETTLE: Duration = Duration::from_secs(1);
/// Default ports for a receiver given by address without a port. The same as
/// the sender window's "Add receiver" dialog.
const AIRPLAY_PORT: u16 = openplay_common::AIRPLAY_DEFAULT_PORT;
const MIRACAST_PORT: u16 = 7236;

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum Command {
    /// Look for receivers and print each one as: name, protocol, address
    /// (separated by tabs, sorted by name).
    List {
        /// Seconds to look for receivers.
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(1..=60))]
        wait: u64,
    },
    /// Cast this screen to a receiver without opening the window. Ctrl-C stops.
    Cast(CastArgs),
    /// Open a window which shows another computer's screen over VNC. View only:
    /// no key or mouse is sent. Nothing connects until Connect is pressed.
    View(ViewArgs),
}

#[derive(clap::Args, Debug, PartialEq, Eq)]
pub struct ViewArgs {
    /// The VNC server, such as 192.168.1.20 or desk.local:5901 (port 5900 if
    /// none). Fills in the address box.
    pub address: Option<String>,

    /// Tick "Allow a computer with no password" at the start. Without it a
    /// server that needs no password is refused.
    #[arg(long)]
    pub allow_no_password: bool,
}

#[derive(clap::Args, Debug, PartialEq, Eq)]
pub struct CastArgs {
    /// The receiver: its name as `openplay list` prints it (any case), or an
    /// address such as 192.168.1.20 or 192.168.1.20:7290.
    #[arg(long)]
    pub to: String,

    /// Protocol of the receiver. Needed for an address that is not an OpenPlay
    /// receiver, or when two receivers of different kinds have the same name.
    #[arg(long, value_enum)]
    pub protocol: Option<ProtocolArg>,

    /// Stop by itself after this many minutes of casting.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1440))]
    pub minutes: Option<u32>,

    /// Scale the picture down to this height, for a receiver with a small
    /// screen or a slow decoder (720 suits most phones and tablets).
    #[arg(long, value_parser = clap::value_parser!(u32).range(144..=4320))]
    pub max_height: Option<u32>,

    /// "Second Screen": show an extra, empty screen on the receiver instead of
    /// a copy of this one. Only to an OpenPlay receiver, from a Linux computer
    /// or a Mac. The size of the extra screen is the automatic one.
    #[arg(long)]
    pub second_screen: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolArg {
    Openplay,
    Airplay,
    Miracast,
}

impl From<ProtocolArg> for Protocol {
    fn from(p: ProtocolArg) -> Self {
        match p {
            ProtocolArg::Openplay => Protocol::OpenPlay,
            ProtocolArg::Airplay => Protocol::AirPlay,
            ProtocolArg::Miracast => Protocol::Miracast,
        }
    }
}

/// Logs go to stderr, so that stdout has only what a script reads. Quieter than
/// the window's default: warnings only, unless `RUST_LOG` says otherwise.
pub fn init_logging() {
    openplay_common::init_logging_to_stderr("warn");
}

/// Runs one command: prints the list, casts, or opens the Remote View window.
pub fn run(command: Command, config: AppConfig) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Could not start the async runtime")?;
    match command {
        Command::List { wait } => {
            let found = rt.block_on(browse(&config, Duration::from_secs(wait), None));
            for line in list_lines(&found) {
                println!("{line}");
            }
            Ok(())
        }
        Command::Cast(args) => cast(&rt, &config, args),
        Command::View(args) => super::remote_view::run_window(args.address, args.allow_no_password),
    }
}

// ─── Finding receivers ─────────────────────────────────────────────────────────

/// Looks for receivers for `wait`. With `wanted`, stops soon after a receiver of
/// that name shows up.
async fn browse(
    config: &AppConfig,
    wait: Duration,
    wanted: Option<(&str, Option<Protocol>)>,
) -> Vec<DiscoveredReceiver> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    // A browser stops when dropped, so keep them till the end.
    let mut browsers: Vec<Box<dyn std::any::Any>> = Vec::new();
    forward("OpenPlay", ReceiverBrowser::start(), &tx, &mut browsers);
    if config.airplay_enabled {
        forward("AirPlay", AirPlayBrowser::start(), &tx, &mut browsers);
    }
    if config.miracast_enabled {
        forward("Miracast", MiracastBrowser::start(), &tx, &mut browsers);
    }
    drop(tx);

    let mut found: BTreeMap<String, DiscoveredReceiver> = BTreeMap::new();
    let mut deadline = tokio::time::Instant::now() + wait;
    let mut seen = false;
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        apply(&mut found, event);
        if let Some((name, protocol)) = wanted {
            if !seen && found.values().any(|r| name_matches(r, name, protocol)) {
                seen = true;
                deadline = deadline.min(tokio::time::Instant::now() + SETTLE);
            }
        }
    }
    found.into_values().collect()
}

fn forward<B: 'static>(
    what: &str,
    started: Result<(B, mpsc::Receiver<DiscoveryEvent>), DiscoveryError>,
    tx: &mpsc::UnboundedSender<DiscoveryEvent>,
    browsers: &mut Vec<Box<dyn std::any::Any>>,
) {
    match started {
        Ok((browser, mut rx)) => {
            browsers.push(Box::new(browser));
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Some(event) = rx.recv().await {
                    if tx.send(event).is_err() {
                        break;
                    }
                }
            });
        }
        Err(e) => warn!("{what} browser failed: {e}"),
    }
}

/// Keeps the latest event of each mDNS name: later events carry more addresses.
fn apply(found: &mut BTreeMap<String, DiscoveredReceiver>, event: DiscoveryEvent) {
    match event {
        DiscoveryEvent::ReceiverFound(info) => {
            found.insert(info.name.clone(), DiscoveredReceiver::OpenPlay(info));
        }
        DiscoveryEvent::AirPlayReceiverFound(info) => {
            found.insert(info.name.clone(), DiscoveredReceiver::AirPlay(info));
        }
        DiscoveryEvent::MiracastReceiverFound(info) => {
            // Over mDNS a Miracast sink is on the network (MICE). One with no
            // address cannot be reached, so it is not listed.
            if let Some(&addr) = info.addresses.first() {
                let receiver = DiscoveredReceiver::Miracast(MiracastReceiver {
                    display_name: info.display_name,
                    mode: MiracastMode::Infrastructure {
                        addr,
                        port: info.port,
                    },
                    // The mDNS name, which is what a later "lost" event carries.
                    discovered_name: Some(info.name.clone()),
                });
                found.insert(info.name, receiver);
            }
        }
        DiscoveryEvent::ReceiverLost { name }
        | DiscoveryEvent::AirPlayReceiverLost { name }
        | DiscoveryEvent::MiracastReceiverLost { name } => {
            found.remove(&name);
        }
    }
}

/// Receiver names come from the network. A tab or newline in one would fake
/// extra columns or rows in a script's input, so control characters go.
fn printable(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// One line per receiver, `name<TAB>protocol<TAB>address`, sorted by name, then
/// protocol, then address, so the same network gives the same output.
fn list_lines(found: &[DiscoveredReceiver]) -> Vec<String> {
    let mut lines: Vec<(String, String)> = found
        .iter()
        .map(|r| {
            let addr = r.addr().map_or_else(|| "-".to_string(), |a| a.to_string());
            let line = format!(
                "{}\t{}\t{addr}",
                printable(r.display_name()),
                r.protocol().label()
            );
            (line.to_lowercase(), line)
        })
        .collect();
    lines.sort();
    lines.into_iter().map(|(_, line)| line).collect()
}

// ─── Choosing the receiver ─────────────────────────────────────────────────────

/// What to cast to, ready for one of the sender's `start_*_cast` functions.
#[derive(Debug)]
enum Target {
    OpenPlay(OpenPlayTarget),
    AirPlay(SocketAddr),
    Miracast(SocketAddr),
}

fn default_port(protocol: Protocol) -> u16 {
    match protocol {
        Protocol::OpenPlay => openplay_common::DEFAULT_PORT,
        Protocol::AirPlay => AIRPLAY_PORT,
        Protocol::Miracast => MIRACAST_PORT,
    }
}

/// Whether `--to` is an address with a port that no computer has: `IP:port`
/// or `[IPv6]:port` where the port is not a number from 1 to 65535. Such a
/// text is not a receiver's name, and looking for one by that name only ends
/// in "No receiver named ...".
fn has_bad_port(to: &str) -> bool {
    let Some((host, port)) = to.trim().rsplit_once(':') else {
        return false;
    };
    let is_address = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => v6.parse::<std::net::Ipv6Addr>().is_ok(),
        None => host.parse::<std::net::Ipv4Addr>().is_ok(),
    };
    is_address && !matches!(port.parse::<u16>(), Ok(1..))
}

/// Reads `--to` as an address: `IP`, `IP:port`, `[IPv6]` or `[IPv6]:port`.
/// Anything else is a receiver name.
fn parse_address(to: &str, protocol: Protocol) -> Option<SocketAddr> {
    let to = to.trim();
    if let Ok(addr) = to.parse::<SocketAddr>() {
        return Some(addr);
    }
    let ip = to
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(to);
    ip.parse::<IpAddr>()
        .ok()
        .map(|ip| SocketAddr::new(ip, default_port(protocol)))
}

/// A receiver given by address. An OpenPlay one is not pinned, the same as one
/// added by hand in the window: the approval code, which is tied to the
/// certificate, proves who answered.
fn target_for_address(addr: SocketAddr, protocol: Protocol) -> Target {
    match protocol {
        Protocol::OpenPlay => Target::OpenPlay(OpenPlayTarget {
            addrs: vec![addr],
            fingerprint: None,
        }),
        Protocol::AirPlay => Target::AirPlay(addr),
        Protocol::Miracast => Target::Miracast(addr),
    }
}

fn name_matches(r: &DiscoveredReceiver, name: &str, protocol: Option<Protocol>) -> bool {
    r.display_name().trim().to_lowercase() == name.trim().to_lowercase()
        && protocol.is_none_or(|p| r.protocol() == p)
}

/// The one receiver with this exact name (any case), of `protocol` if given.
fn find_by_name<'a>(
    found: &'a [DiscoveredReceiver],
    name: &str,
    protocol: Option<Protocol>,
) -> anyhow::Result<&'a DiscoveredReceiver> {
    let matches: Vec<&DiscoveredReceiver> = found
        .iter()
        .filter(|r| name_matches(r, name, protocol))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => bail!(
            "No receiver named {name:?} was found. `openplay list` shows the receivers on this network"
        ),
        many => {
            let lines = list_lines(&many.iter().map(|r| (*r).clone()).collect::<Vec<_>>());
            bail!(
                "{} receivers are named {name:?}; choose one with --protocol or by address:\n{}",
                many.len(),
                lines.join("\n")
            )
        }
    }
}

/// The same rules as the window's Start button. A discovered OpenPlay receiver
/// is always pinned to the fingerprint it publishes; without one there is no
/// safe way to connect, so that is a hard failure.
fn target_for_receiver(r: &DiscoveredReceiver) -> anyhow::Result<Target> {
    match r.protocol() {
        Protocol::OpenPlay => {
            let addrs = r.addrs();
            if addrs.is_empty() {
                bail!("Receiver has no reachable address");
            }
            let fingerprint = match r {
                DiscoveredReceiver::ManualOpenPlay { .. } => None,
                _ => match r.fingerprint().filter(|f| !f.is_empty()) {
                    Some(f) => Some(f.to_string()),
                    None => bail!(
                        "Receiver did not publish a certificate fingerprint, cannot connect safely"
                    ),
                },
            };
            Ok(Target::OpenPlay(OpenPlayTarget { addrs, fingerprint }))
        }
        Protocol::AirPlay => r
            .addr()
            .map(Target::AirPlay)
            .context("Receiver has no reachable address"),
        Protocol::Miracast => {
            if r.is_wifi_direct() {
                bail!("Wi-Fi Direct Miracast needs the window; the command line cannot cast to it");
            }
            r.addr()
                .map(Target::Miracast)
                .context("Receiver has no reachable address")
        }
    }
}

// ─── Casting ───────────────────────────────────────────────────────────────────

/// Why `--second-screen` cannot be used, by the same rules as the window's
/// "Second Screen" option. `None` when it can.
fn why_no_second_screen(openplay: bool, linux_or_mac: bool) -> Option<&'static str> {
    if !linux_or_mac {
        Some("Second Screen works from a Linux computer or a Mac so far")
    } else if !openplay {
        Some("Second Screen is only for a device with OpenPlay")
    } else {
        None
    }
}

/// The window takes any status with one of these words as the end of the cast.
/// The command line uses the same rule.
fn is_final(status: &str) -> bool {
    let lower = status.to_lowercase();
    ["ended", "failed", "stopped", "error"]
        .iter()
        .any(|word| lower.contains(word))
}

/// The code as typed, if it is a whole code.
fn parse_code(line: &str) -> Option<String> {
    let code = line.trim();
    (code.len() == CODE_DIGITS && code.bytes().all(|b| b.is_ascii_digit()))
        .then(|| code.to_string())
}

/// Reads the approval code from stdin and hands it to the cast. On a terminal a
/// wrong shape is asked again; from a pipe or a closed stdin it is an error.
fn read_code(control: CastControl, done: std_mpsc::Sender<Result<(), String>>) {
    let terminal = std::io::stdin().is_terminal();
    loop {
        if terminal {
            eprint!("Type the {CODE_DIGITS}-digit code shown on the receiver: ");
            let _ = std::io::stderr().flush();
        }
        let mut line = String::new();
        let read = std::io::stdin().lock().read_line(&mut line);
        let result = match (read, parse_code(&line)) {
            (Ok(0) | Err(_), _) => Err(format!(
                "The receiver asks for its {CODE_DIGITS}-digit code, and none could be read from \
                 stdin. Run this in a terminal, or pipe the code in"
            )),
            (Ok(_), Some(code)) => {
                control.submit_code(code);
                Ok(())
            }
            (Ok(_), None) if terminal => {
                eprintln!("The code is {CODE_DIGITS} digits.");
                continue;
            }
            (Ok(_), None) => Err(format!(
                "The code read from stdin is not {CODE_DIGITS} digits"
            )),
        };
        let _ = done.send(result);
        return;
    }
}

fn cast(rt: &tokio::runtime::Runtime, config: &AppConfig, args: CastArgs) -> anyhow::Result<()> {
    let protocol = args.protocol.map(Protocol::from);
    if has_bad_port(&args.to) {
        bail!(
            "The port in {:?} is not valid. A port is a number from 1 to 65535",
            args.to
        );
    }
    let (name, target) = match parse_address(&args.to, protocol.unwrap_or(Protocol::OpenPlay)) {
        Some(addr) => (
            addr.to_string(),
            target_for_address(addr, protocol.unwrap_or(Protocol::OpenPlay)),
        ),
        None => {
            eprintln!("Looking for {:?}...", args.to);
            let found = rt.block_on(browse(config, FIND_LIMIT, Some((&args.to, protocol))));
            let receiver = find_by_name(&found, &args.to, protocol)?;
            (
                printable(receiver.display_name()),
                target_for_receiver(receiver)?,
            )
        }
    };

    if args.second_screen {
        if let Some(why) = why_no_second_screen(
            matches!(target, Target::OpenPlay(_)),
            cfg!(any(target_os = "linux", target_os = "macos")),
        ) {
            bail!(why);
        }
    }

    let settings = CastSettings {
        bitrate_kbps: config.max_bitrate_kbps,
        framerate: config.framerate,
        force_sw_encode: config.force_sw_encode,
        display_name: config.display_name.clone(),
        // Off, as in the window, since sound can carry private things.
        share_audio: false,
        crop: Crop::default(),
        max_height: args.max_height,
        second_screen: args.second_screen,
        // Automatic, as in the window when no size is picked.
        second_screen_size: None,
        sound_only: false,
        files_only: false,
    };
    let limit = args.minutes.map(|m| Duration::from_secs(u64::from(m) * 60));
    let control = CastControl::new(limit);

    // First Ctrl-C is Stop, which ends the cast cleanly. A second one quits at
    // once, for a cast stuck where Stop is not looked at (a capture prompt).
    let stopper = control.clone();
    rt.spawn(async move {
        if tokio::signal::ctrl_c().await.is_err() {
            return;
        }
        eprintln!("Stopping... (Ctrl-C again to quit at once)");
        stopper.stop();
        if tokio::signal::ctrl_c().await.is_ok() {
            std::process::exit(130);
        }
    });

    // Let go when this function returns, or by the desktop if we are killed.
    let mut awake = StayAwake::for_this_system();
    awake.set_casting(true);

    eprintln!("Casting to {name}");
    let (status_tx, status_rx) = std_mpsc::channel::<String>();
    let handle = rt.handle().clone();
    let cast_control = control.clone();
    let cast_thread = std::thread::spawn(move || {
        // Same shape as the window: the cast runs on the one runtime, on a thread
        // of its own, because its status callback is not `Send`.
        let status = move |msg: &str| {
            let _ = status_tx.send(msg.to_string());
        };
        let rt_handle = handle.clone();
        rt_handle.block_on(async move {
            match target {
                Target::OpenPlay(t) => {
                    start_openplay_cast(t, settings, handle, cast_control, status).await
                }
                Target::AirPlay(addr) => {
                    start_airplay_cast(addr, settings, handle, cast_control, status).await
                }
                Target::Miracast(addr) => {
                    start_miracast_cast(
                        addr,
                        settings.bitrate_kbps,
                        settings.framerate,
                        settings.force_sw_encode,
                        handle,
                        cast_control,
                        status,
                    )
                    .await
                }
            }
        });
    });

    let (code_tx, code_rx) = std_mpsc::channel();
    let mut asking = false;
    let mut code_error: Option<String> = None;
    let mut last = String::new();
    loop {
        match status_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(status) => {
                let done = is_final(&status);
                // A cast that failed says why once, on stderr: this text is
                // returned as the error below. Every other status is output.
                if !(done && is_failure(&status)) {
                    println!("{status}");
                }
                last = status;
                if done {
                    break;
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            // The cast ended without a last word. Not expected, but not a hang.
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if control.wants_code() && !asking {
            asking = true;
            let control = control.clone();
            let code_tx = code_tx.clone();
            std::thread::spawn(move || read_code(control, code_tx));
        }
        if let Ok(result) = code_rx.try_recv() {
            asking = false;
            if let Err(e) = result {
                code_error = Some(e);
                control.stop();
            }
        }
    }
    // Let the cast finish its teardown before the runtime goes.
    if cast_thread.join().is_err() {
        bail!("The cast thread panicked");
    }

    if let Some(e) = code_error {
        bail!(e);
    }
    if control.is_expired() {
        println!("Casting ended: time limit reached");
        return Ok(());
    }
    if is_failure(&last) {
        bail!("{last}");
    }
    Ok(())
}

/// Whether a final status is a cast that went wrong, which is an error of
/// the command and not a line of its output.
fn is_failure(status: &str) -> bool {
    let lower = status.to_lowercase();
    lower.contains("failed") || lower.contains("error")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use openplay_discovery::{AirPlayReceiverInfo, ReceiverInfo};

    #[derive(Parser, Debug)]
    struct Cli {
        #[command(subcommand)]
        command: Option<Command>,
    }

    fn parse(args: &[&str]) -> Result<Option<Command>, clap::Error> {
        Cli::try_parse_from(std::iter::once("openplay").chain(args.iter().copied()))
            .map(|c| c.command)
    }

    fn openplay(name: &str, ip: &str, fingerprint: &str) -> DiscoveredReceiver {
        DiscoveredReceiver::OpenPlay(ReceiverInfo {
            name: format!("{name}._openplay._tcp.local."),
            display_name: name.to_string(),
            addresses: vec![ip.parse().unwrap()],
            port: 7290,
            fingerprint: fingerprint.to_string(),
            video_codecs: vec!["h264".to_string()],
            resolution: "1920x1080".to_string(),
            max_fps: 30,
        })
    }

    fn airplay(name: &str, ip: &str) -> DiscoveredReceiver {
        DiscoveredReceiver::AirPlay(AirPlayReceiverInfo {
            name: format!("{name}._airplay._tcp.local."),
            display_name: name.to_string(),
            addresses: vec![ip.parse().unwrap()],
            port: 7000,
            device_id: String::new(),
            features: String::new(),
            model: "AppleTV".to_string(),
        })
    }

    #[test]
    fn no_subcommand_opens_the_window() {
        assert_eq!(parse(&[]).unwrap(), None);
    }

    #[test]
    fn list_has_a_default_wait() {
        assert_eq!(parse(&["list"]).unwrap(), Some(Command::List { wait: 3 }));
        assert_eq!(
            parse(&["list", "--wait", "10"]).unwrap(),
            Some(Command::List { wait: 10 })
        );
        assert!(parse(&["list", "--wait", "0"]).is_err());
    }

    #[test]
    fn cast_takes_a_receiver_a_protocol_and_a_limit() {
        assert_eq!(
            parse(&[
                "cast",
                "--to",
                "Living Room",
                "--protocol",
                "airplay",
                "--minutes",
                "30"
            ])
            .unwrap(),
            Some(Command::Cast(CastArgs {
                to: "Living Room".to_string(),
                protocol: Some(ProtocolArg::Airplay),
                minutes: Some(30),
                max_height: None,
                second_screen: false,
            }))
        );
        assert_eq!(
            parse(&["cast", "--to", "tv"]).unwrap(),
            Some(Command::Cast(CastArgs {
                to: "tv".to_string(),
                protocol: None,
                minutes: None,
                max_height: None,
                second_screen: false,
            }))
        );
        assert_eq!(
            parse(&["cast", "--to", "tablet", "--max-height", "720"]).unwrap(),
            Some(Command::Cast(CastArgs {
                to: "tablet".to_string(),
                protocol: None,
                minutes: None,
                max_height: Some(720),
                second_screen: false,
            }))
        );
        // Too small to be a picture.
        assert!(parse(&["cast", "--to", "tablet", "--max-height", "0"]).is_err());
    }

    #[test]
    fn cast_takes_second_screen_and_it_is_off_without_it() {
        let Some(Command::Cast(args)) =
            parse(&["cast", "--to", "tablet", "--second-screen"]).unwrap()
        else {
            panic!("not a cast");
        };
        assert!(args.second_screen);
        // A switch, not an option with a value.
        assert!(parse(&["cast", "--to", "tablet", "--second-screen", "yes"]).is_err());
    }

    #[test]
    fn second_screen_is_only_for_openplay_from_linux_or_a_mac() {
        assert_eq!(why_no_second_screen(true, true), None);
        let not_openplay = why_no_second_screen(false, true).unwrap();
        assert!(not_openplay.contains("OpenPlay"), "{not_openplay}");
        let windows = why_no_second_screen(true, false).unwrap();
        assert!(windows.contains("Linux"), "{windows}");
        // The feature's name, exactly.
        for why in [not_openplay, windows] {
            assert!(why.starts_with("Second Screen "), "{why}");
        }
    }

    #[test]
    fn cast_refuses_bad_arguments() {
        assert!(parse(&["cast"]).is_err(), "--to is required");
        assert!(parse(&["cast", "--to", "tv", "--protocol", "dlna"]).is_err());
        assert!(parse(&["cast", "--to", "tv", "--minutes", "0"]).is_err());
        assert!(parse(&["cast", "--to", "tv", "--minutes", "-5"]).is_err());
    }

    #[test]
    fn addresses_get_the_protocol_default_port() {
        let op = Protocol::OpenPlay;
        assert_eq!(
            parse_address("192.168.1.20", op),
            Some("192.168.1.20:7290".parse().unwrap())
        );
        assert_eq!(
            parse_address("192.168.1.20", Protocol::AirPlay),
            Some("192.168.1.20:7000".parse().unwrap())
        );
        assert_eq!(
            parse_address("192.168.1.20", Protocol::Miracast),
            Some("192.168.1.20:7236".parse().unwrap())
        );
        assert_eq!(
            parse_address(" 10.0.0.5:9000 ", op),
            Some("10.0.0.5:9000".parse().unwrap())
        );
        assert_eq!(
            parse_address("[fd00::1]", op),
            Some("[fd00::1]:7290".parse().unwrap())
        );
        assert_eq!(
            parse_address("[fd00::1]:9000", op),
            Some("[fd00::1]:9000".parse().unwrap())
        );
        assert_eq!(
            parse_address("fd00::1", op),
            Some("[fd00::1]:7290".parse().unwrap())
        );
        assert_eq!(parse_address("Living Room", op), None);
        assert_eq!(parse_address("tv.local", op), None);
    }

    #[test]
    fn an_openplay_address_is_unpinned_and_relies_on_the_code() {
        let addr = "192.168.1.20:7290".parse().unwrap();
        match target_for_address(addr, Protocol::OpenPlay) {
            Target::OpenPlay(t) => {
                assert_eq!(t.addrs, vec![addr]);
                assert_eq!(t.fingerprint, None);
            }
            other => panic!("expected OpenPlay, got {other:?}"),
        }
    }

    #[test]
    fn names_match_exactly_in_any_case() {
        let found = [
            openplay("Living Room", "192.168.1.20", "ab:cd"),
            airplay("Kitchen", "192.168.1.30"),
        ];
        let r = find_by_name(&found, "living room", None).unwrap();
        assert_eq!(r.display_name(), "Living Room");
        assert_eq!(
            find_by_name(&found, "KITCHEN", None).unwrap().protocol(),
            Protocol::AirPlay
        );
        assert!(
            find_by_name(&found, "Living", None).is_err(),
            "no prefix match"
        );
        assert!(find_by_name(&found, "Kitchen", Some(Protocol::OpenPlay)).is_err());
    }

    #[test]
    fn the_same_name_twice_needs_a_protocol() {
        let found = [
            openplay("TV", "192.168.1.20", "ab:cd"),
            airplay("tv", "192.168.1.21"),
        ];
        let err = find_by_name(&found, "tv", None).unwrap_err().to_string();
        assert!(err.contains("--protocol"), "{err}");
        let r = find_by_name(&found, "tv", Some(Protocol::AirPlay)).unwrap();
        assert_eq!(r.protocol(), Protocol::AirPlay);
    }

    #[test]
    fn a_discovered_openplay_receiver_is_pinned() {
        match target_for_receiver(&openplay("TV", "192.168.1.20", "ab:cd")).unwrap() {
            Target::OpenPlay(t) => assert_eq!(t.fingerprint.as_deref(), Some("ab:cd")),
            other => panic!("expected OpenPlay, got {other:?}"),
        }
    }

    #[test]
    fn a_discovered_openplay_receiver_without_a_fingerprint_is_refused() {
        let err = target_for_receiver(&openplay("TV", "192.168.1.20", ""))
            .unwrap_err()
            .to_string();
        assert!(err.contains("fingerprint"), "{err}");
    }

    #[test]
    fn the_list_is_sorted_and_cannot_be_forged_by_a_name() {
        let found = [
            airplay("kitchen", "192.168.1.30"),
            openplay("Fake\tOpenPlay\t1.2.3.4\nEvil", "192.168.1.66", "ff"),
            openplay("Attic", "192.168.1.10", "ab"),
        ];
        assert_eq!(
            list_lines(&found),
            [
                "Attic\tOpenPlay\t192.168.1.10:7290",
                "Fake OpenPlay 1.2.3.4 Evil\tOpenPlay\t192.168.1.66:7290",
                "kitchen\tAirPlay\t192.168.1.30:7000",
            ]
        );
    }

    #[test]
    fn a_lost_receiver_leaves_the_list() {
        let mut found = BTreeMap::new();
        let DiscoveredReceiver::OpenPlay(info) = openplay("TV", "192.168.1.20", "ab") else {
            unreachable!()
        };
        let name = info.name.clone();
        apply(&mut found, DiscoveryEvent::ReceiverFound(info));
        assert_eq!(found.len(), 1);
        apply(&mut found, DiscoveryEvent::ReceiverLost { name });
        assert!(found.is_empty());
    }

    #[test]
    fn only_a_whole_code_is_accepted() {
        assert_eq!(parse_code("123456\n").as_deref(), Some("123456"));
        assert_eq!(parse_code("  000042 ").as_deref(), Some("000042"));
        assert_eq!(parse_code("12345"), None);
        assert_eq!(parse_code("1234567"), None);
        assert_eq!(parse_code("12a456"), None);
        assert_eq!(parse_code(""), None);
    }

    /// A port outside 1 to 65535 is told as that, and not looked for as a name.
    #[test]
    fn an_address_with_a_port_no_computer_has_is_refused_as_that() {
        for bad in [
            "192.168.1.11:99999",
            "192.168.1.11:0",
            "192.168.1.11:",
            "192.168.1.11:port",
            "192.168.1.11:-1",
            "[fe80::1]:65536",
            " 10.0.0.1:70000 ",
        ] {
            assert!(has_bad_port(bad), "{bad}");
        }
        for fine in [
            "192.168.1.11:1",
            "192.168.1.11:65535",
            "192.168.1.11",
            "[fe80::1]:7290",
            "fe80::1",
            "::1",
            "Living Room",
            "Room: 2",
            "Projector:99999",
        ] {
            assert!(!has_bad_port(fine), "{fine}");
        }
    }

    /// A failed cast is the command's error, printed once on stderr by
    /// `main`. Every other final status is a line of output.
    #[test]
    fn only_a_cast_that_went_wrong_is_an_error_of_the_command() {
        assert!(is_failure("Casting failed: Could not reach 10.0.0.1:7290."));
        assert!(is_failure("Casting error: internal"));
        for fine in [
            "Casting stopped",
            "Casting ended",
            "The receiver ended the cast",
        ] {
            assert!(is_final(fine) && !is_failure(fine), "{fine}");
        }
    }

    #[test]
    fn final_statuses_are_the_window_s() {
        assert!(is_final("Casting stopped"));
        assert!(is_final("Casting failed: refused"));
        assert!(!is_final("Casting"));
        assert!(!is_final(
            "Waiting for Allow to be pressed on the receiver..."
        ));
    }

    #[test]
    fn every_final_word_ends_a_cast_in_any_case() {
        for word in ["ended", "failed", "stopped", "error"] {
            assert!(is_final(&format!("Cast {}", word.to_uppercase())), "{word}");
        }
        assert!(!is_final(""));
        assert!(!is_final("Casting to Living Room"));
    }

    #[test]
    fn protocol_arguments_map_to_the_sender_protocols() {
        assert_eq!(Protocol::from(ProtocolArg::Openplay), Protocol::OpenPlay);
        assert_eq!(Protocol::from(ProtocolArg::Airplay), Protocol::AirPlay);
        assert_eq!(Protocol::from(ProtocolArg::Miracast), Protocol::Miracast);
    }

    #[test]
    fn protocol_names_are_lower_case_and_case_sensitive() {
        for (arg, want) in [
            ("openplay", ProtocolArg::Openplay),
            ("airplay", ProtocolArg::Airplay),
            ("miracast", ProtocolArg::Miracast),
        ] {
            let parsed = parse(&["cast", "--to", "tv", "--protocol", arg]).unwrap();
            let Some(Command::Cast(args)) = parsed else {
                panic!("expected cast")
            };
            assert_eq!(args.protocol, Some(want));
        }
        assert!(parse(&["cast", "--to", "tv", "--protocol", ""]).is_err());
    }

    #[test]
    fn wait_and_minutes_have_upper_limits() {
        assert!(parse(&["list", "--wait", "60"]).is_ok());
        assert!(parse(&["list", "--wait", "61"]).is_err());
        assert!(parse(&["list", "--wait", "x"]).is_err());
        assert!(parse(&["cast", "--to", "tv", "--minutes", "1440"]).is_ok());
        assert!(parse(&["cast", "--to", "tv", "--minutes", "1441"]).is_err());
        assert!(parse(&["cast", "--to", "tv", "--minutes", "1"]).is_ok());
    }

    #[test]
    fn unknown_commands_and_flags_are_refused() {
        assert!(parse(&["stream"]).is_err());
        assert!(parse(&["list", "--nope"]).is_err());
        assert!(parse(&["cast", "--to"]).is_err(), "--to needs a value");
    }

    #[test]
    fn text_that_is_not_an_address_is_a_name() {
        let op = Protocol::OpenPlay;
        for text in [
            "",
            "   ",
            "1.2.3",
            "300.1.1.1",
            "1.2.3.4:",
            "1.2.3.4:99999",
            "[1.2.3.4",
        ] {
            assert_eq!(parse_address(text, op), None, "{text:?}");
        }
        // A bracketed IPv4 address is read as an address too.
        assert_eq!(
            parse_address("[10.0.0.1]", op),
            Some("10.0.0.1:7290".parse().unwrap())
        );
    }

    #[test]
    fn a_miracast_or_airplay_address_is_a_plain_socket_target() {
        let addr: SocketAddr = "192.168.1.40:7236".parse().unwrap();
        assert!(matches!(
            target_for_address(addr, Protocol::Miracast),
            Target::Miracast(a) if a == addr
        ));
        assert!(matches!(
            target_for_address(addr, Protocol::AirPlay),
            Target::AirPlay(a) if a == addr
        ));
    }

    #[test]
    fn an_airplay_receiver_is_cast_to_at_its_advertised_port() {
        match target_for_receiver(&airplay("Kitchen", "192.168.1.30")).unwrap() {
            Target::AirPlay(addr) => assert_eq!(addr, "192.168.1.30:7000".parse().unwrap()),
            other => panic!("expected AirPlay, got {other:?}"),
        }
    }

    #[test]
    fn a_receiver_without_an_address_is_refused() {
        let DiscoveredReceiver::AirPlay(mut info) = airplay("Kitchen", "192.168.1.30") else {
            unreachable!()
        };
        info.addresses.clear();
        let err = target_for_receiver(&DiscoveredReceiver::AirPlay(info))
            .unwrap_err()
            .to_string();
        assert!(err.contains("no reachable address"), "{err}");

        let DiscoveredReceiver::OpenPlay(mut info) = openplay("TV", "192.168.1.20", "ab") else {
            unreachable!()
        };
        info.addresses.clear();
        assert!(target_for_receiver(&DiscoveredReceiver::OpenPlay(info)).is_err());
    }

    #[test]
    fn a_manual_openplay_receiver_is_unpinned_but_a_discovered_one_never_is() {
        let manual = DiscoveredReceiver::ManualOpenPlay {
            display_name: "Hall".to_string(),
            addr: "192.168.1.50:7290".parse().unwrap(),
        };
        match target_for_receiver(&manual).unwrap() {
            Target::OpenPlay(t) => assert_eq!(t.fingerprint, None),
            other => panic!("expected OpenPlay, got {other:?}"),
        }
        // An empty fingerprint from the network must not switch pinning off.
        assert!(target_for_receiver(&openplay("TV", "192.168.1.20", "")).is_err());
    }

    #[test]
    fn wifi_direct_miracast_is_left_to_the_window() {
        let direct = DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: "Projector".to_string(),
            mode: MiracastMode::WifiDirect {
                device_address: "aa:bb:cc:dd:ee:ff".to_string(),
            },
            discovered_name: None,
        });
        let err = target_for_receiver(&direct).unwrap_err().to_string();
        assert!(err.contains("Wi-Fi Direct"), "{err}");
    }

    #[test]
    fn a_miracast_sink_found_over_mdns_is_listed_only_with_an_address() {
        let info = |addresses: Vec<std::net::IpAddr>| openplay_discovery::MiracastReceiverInfo {
            name: "Sink._display._tcp.local.".to_string(),
            display_name: "Sink".to_string(),
            addresses,
            port: 7236,
            device_info: String::new(),
        };
        let mut found = BTreeMap::new();
        apply(
            &mut found,
            DiscoveryEvent::MiracastReceiverFound(info(vec![])),
        );
        assert!(found.is_empty(), "no address, not reachable");

        apply(
            &mut found,
            DiscoveryEvent::MiracastReceiverFound(info(vec!["192.168.1.60".parse().unwrap()])),
        );
        let listed: Vec<DiscoveredReceiver> = found.values().cloned().collect();
        assert_eq!(listed[0].addr(), Some("192.168.1.60:7236".parse().unwrap()));
        assert_eq!(listed[0].protocol(), Protocol::Miracast);

        apply(
            &mut found,
            DiscoveryEvent::MiracastReceiverLost {
                name: "Sink._display._tcp.local.".to_string(),
            },
        );
        assert!(found.is_empty());
    }

    #[test]
    fn a_receiver_seen_again_replaces_the_old_entry() {
        let mut found = BTreeMap::new();
        for ip in ["192.168.1.20", "192.168.1.21"] {
            let DiscoveredReceiver::OpenPlay(info) = openplay("TV", ip, "ab") else {
                unreachable!()
            };
            apply(&mut found, DiscoveryEvent::ReceiverFound(info));
        }
        assert_eq!(found.len(), 1);
        let only = found.values().next().unwrap();
        assert_eq!(only.addr(), Some("192.168.1.21:7290".parse().unwrap()));
    }

    #[test]
    fn losing_an_unknown_receiver_is_harmless() {
        let mut found = BTreeMap::new();
        apply(
            &mut found,
            DiscoveryEvent::AirPlayReceiverLost {
                name: "nobody".to_string(),
            },
        );
        assert!(found.is_empty());
    }

    #[test]
    fn printable_replaces_every_control_character() {
        assert_eq!(printable("a\tb\nc\rd\u{7}e\u{0}f"), "a b c d e f");
        assert_eq!(printable("Wohnzimmer ü"), "Wohnzimmer ü");
    }

    #[test]
    fn an_empty_list_prints_nothing_and_a_missing_address_is_a_dash() {
        assert!(list_lines(&[]).is_empty());
        let direct = DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: "Projector".to_string(),
            mode: MiracastMode::WifiDirect {
                device_address: "aa:bb:cc:dd:ee:ff".to_string(),
            },
            discovered_name: None,
        });
        assert_eq!(list_lines(&[direct]), ["Projector\tMiracast\t-"]);
    }
}
