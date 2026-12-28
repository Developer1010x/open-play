//! Help for a host firewall in front of UxPlay's ports (Linux only).
//!
//! "Receive from iPhone or Mac" starts UxPlay on [`crate::uxplay::PORT_RANGE`],
//! TCP and UDP. With a firewall on, an iPhone sits on "connecting" (TCP shut) or
//! its picture freezes (only UDP shut). This module does two things, and only
//! two: it finds out, without root, whether `ufw` or `firewalld` is running and
//! which private network this machine is on, and it can run the one rule that
//! opens those ports **from that network only**, through `pkexec` (the system's
//! own administrator password prompt), and take it away again.
//!
//! # Rules kept here
//!
//! - Nothing runs unless a person clicks. [`detect`] and [`local_network`] only
//!   read; the rule is run by [`Job::start`], which the window calls from a
//!   button.
//! - No shell anywhere. Every program is an absolute path and every value is its
//!   own argument; no argument is made by splicing text from outside. The only
//!   thing taken from `ip`'s output is an address and a prefix, parsed as
//!   numbers, checked against RFC 1918 and printed back by [`Network`].
//! - The password is typed into polkit's own window. This process never sees it.
//! - Anything unclear (no `systemctl`, both firewalls active, several networks,
//!   odd output) shows no button.
//!
//! Not covered: `nftables` or `iptables` without `ufw`, other firewall front
//! ends, and desktops with no polkit agent (there `pkexec` fails and the window
//! says so). See `docs/uxplay-wiring.md`.

use std::fmt;
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;

use tracing::{info, warn};

use crate::uxplay::PORT_RANGE;

/// Where `systemctl`, `ip` and the two front ends may be. Absolute only: a
/// program is never looked up on `PATH`.
const SYSTEMCTL: &[&str] = &["/usr/bin/systemctl", "/bin/systemctl"];
const IP: &[&str] = &["/usr/sbin/ip", "/usr/bin/ip", "/sbin/ip"];
const UFW: &str = "/usr/sbin/ufw";
const FIREWALL_CMD: &str = "/usr/bin/firewall-cmd";
const PKEXEC: &str = "/usr/bin/pkexec";

/// The longest `ip` output read. Real output is a few lines.
const MAX_IP_OUTPUT: usize = 64 * 1024;

/// A firewall this module knows how to ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Firewall {
    /// None found, or it was unclear. The window shows nothing extra.
    None,
    Ufw,
    Firewalld,
}

/// Looks at the system. Split out so tests need no real programs.
pub trait Probe {
    /// Whether a file exists at this absolute path.
    fn exists(&self, path: &str) -> bool;
    /// Exit code of `program args`, or `None` if it could not run.
    fn status(&self, program: &str, args: &[&str]) -> Option<i32>;
    /// Standard output of `program args` if it ran and exited 0.
    fn stdout(&self, program: &str, args: &[&str]) -> Option<String>;
}

/// The real system. Fixed argv, no shell, no input, nothing on screen.
pub struct System;

impl Probe for System {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).is_absolute() && Path::new(path).is_file()
    }

    fn status(&self, program: &str, args: &[&str]) -> Option<i32> {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?
            .code()
    }

    fn stdout(&self, program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let end = out.stdout.len().min(MAX_IP_OUTPUT);
        Some(String::from_utf8_lossy(&out.stdout[..end]).into_owned())
    }
}

fn first_existing<'a>(probe: &dyn Probe, candidates: &[&'a str]) -> Option<&'a str> {
    candidates.iter().copied().find(|p| probe.exists(p))
}

/// Which firewall is running. Needs no root: `systemctl is-active --quiet`
/// answers by exit code 0. Both running, or `systemctl` missing, is `None`.
pub fn detect(probe: &dyn Probe) -> Firewall {
    let Some(systemctl) = first_existing(probe, SYSTEMCTL) else {
        return Firewall::None;
    };
    let active = |unit: &str| probe.status(systemctl, &["is-active", "--quiet", unit]) == Some(0);
    match (active("ufw"), active("firewalld")) {
        (true, false) => Firewall::Ufw,
        (false, true) => Firewall::Firewalld,
        _ => Firewall::None,
    }
}

/// A private IPv4 network, as `a.b.c.d/n`. Only [`Network::from_host`] makes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    addr: Ipv4Addr,
    prefix: u8,
}

impl Network {
    /// The network a host address lives in. Only RFC 1918 hosts (10/8,
    /// 172.16/12, 192.168/16) and prefixes 16 to 30 are taken.
    pub fn from_host(host: Ipv4Addr, prefix: u8) -> Option<Self> {
        if !(16..=30).contains(&prefix) || !host.is_private() {
            return None;
        }
        let mask = u32::MAX << (32 - u32::from(prefix));
        Some(Self {
            addr: Ipv4Addr::from(u32::from(host) & mask),
            prefix,
        })
    }

    /// Strictly `a.b.c.d/n`, nothing before, after or between.
    pub fn parse_host(text: &str) -> Option<Self> {
        let (addr, prefix) = text.split_once('/')?;
        let digits = (1..=2).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_digit());
        if !digits {
            return None;
        }
        Self::from_host(addr.parse().ok()?, prefix.parse().ok()?)
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// A network interface name which is safe to put in an argument: 1 to 15 of
/// `[A-Za-z0-9._-]`, not starting with `-`. Only [`Iface::parse`] makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iface(String);

impl Iface {
    /// An interface name, or `None` if the text breaks the rules of [`Iface`].
    pub fn parse(text: &str) -> Option<Self> {
        let ok = (1..=15).contains(&text.len())
            && !text.starts_with('-')
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        ok.then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The default-route interface and the private network on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lan {
    pub iface: Iface,
    pub net: Network,
}

/// What was found about this machine's network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Local {
    One(Lan),
    /// No default route, or no private address on it (or `ip` could not run).
    Nothing,
    /// Two or more different private networks on that interface: the person
    /// must choose.
    Several,
}

/// The interface after `dev` on the first line of `ip -4 -o route show default`.
pub fn parse_default_iface(text: &str) -> Option<Iface> {
    let mut words = text.lines().next()?.split_whitespace();
    words.find(|w| *w == "dev")?;
    Iface::parse(words.next()?)
}

/// The distinct private networks in `ip -4 -o addr show` output. Public and
/// non-RFC 1918 addresses are ignored.
pub fn parse_networks(text: &str) -> Vec<Network> {
    let mut found: Vec<Network> = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if !words.any(|w| w == "inet") {
            continue;
        }
        if let Some(net) = words.next().and_then(Network::parse_host) {
            if !found.contains(&net) {
                found.push(net);
            }
        }
    }
    found
}

/// This machine's private network on the default-route interface, from `ip`.
/// Virtual interfaces such as docker0 are never looked at.
pub fn local_network(probe: &dyn Probe) -> Local {
    let Some(ip) = first_existing(probe, IP) else {
        return Local::Nothing;
    };
    let Some(iface) = probe
        .stdout(ip, &["-4", "-o", "route", "show", "default"])
        .and_then(|text| parse_default_iface(&text))
    else {
        return Local::Nothing;
    };
    let Some(text) = probe.stdout(
        ip,
        &[
            "-4",
            "-o",
            "addr",
            "show",
            "dev",
            iface.as_str(),
            "scope",
            "global",
        ],
    ) else {
        return Local::Nothing;
    };
    match parse_networks(&text).as_slice() {
        [] => Local::Nothing,
        [net] => Local::One(Lan { iface, net: *net }),
        _ => Local::Several,
    }
}

/// Everything the window needs to know, found without root.
pub fn look(probe: &dyn Probe) -> (Firewall, Local) {
    let firewall = detect(probe);
    if firewall == Firewall::None {
        return (firewall, Local::Nothing);
    }
    (firewall, local_network(probe))
}

/// [`look`] on a worker thread, so the window does not wait for `systemctl`.
/// `wake` is called once when the answer is ready.
pub fn look_in_background(wake: impl FnOnce() + Send + 'static) -> Receiver<(Firewall, Local)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(look(&System));
        wake();
    });
    rx
}

/// One program and its arguments. The program is an absolute path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub program: &'static str,
    pub args: Vec<String>,
}

impl Cmd {
    /// The command as a person would type it in a terminal, with `sudo`.
    /// Display only: nothing runs this text.
    pub fn sudo_line(&self) -> String {
        let mut line = String::from("sudo");
        for word in std::iter::once(self.program).chain(self.args.iter().map(String::as_str)) {
            line.push(' ');
            line.push_str(&shell_word(word));
        }
        line
    }
}

/// Quotes a word for a terminal, for the copy button only.
fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The rules to add and to remove, for one firewall and one network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub add: Vec<Cmd>,
    pub undo: Vec<Cmd>,
    /// How long the rule lasts, for the window.
    pub lasts: &'static str,
    /// Where the rule applies, for the window.
    pub scope: &'static str,
}

impl Plan {
    /// All the add commands, one per line, to copy.
    pub fn copy_text(&self) -> String {
        self.add
            .iter()
            .map(Cmd::sudo_line)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The exact commands. `None` for [`Firewall::None`].
///
/// `ufw` rules are tied to the interface (`allow in on IFACE`). `firewalld` is
/// **runtime only** (no `--permanent`): a wrong or forgotten rule is gone at the
/// next reload or reboot, and the window says so. Without `--zone` it goes to
/// the default zone. `ufw` rules are kept until deleted.
pub fn plan(firewall: Firewall, lan: &Lan) -> Option<Plan> {
    let net = lan.net.to_string();
    let ufw = |delete: bool, proto: &str| {
        let mut args: Vec<String> = Vec::new();
        if delete {
            args.push("delete".into());
        }
        args.extend(["allow", "in", "on"].map(String::from));
        args.push(lan.iface.as_str().to_string());
        args.push("from".into());
        args.push(net.clone());
        args.extend(["to", "any", "port"].map(String::from));
        args.push(PORT_RANGE.replace('-', ":"));
        args.extend(["proto".to_string(), proto.to_string()]);
        Cmd { program: UFW, args }
    };
    let firewalld = |flag: &str, proto: &str| Cmd {
        program: FIREWALL_CMD,
        args: vec![format!(
            "{flag}=rule family=\"ipv4\" source address=\"{net}\" \
             port port=\"{PORT_RANGE}\" protocol=\"{proto}\" accept"
        )],
    };
    match firewall {
        Firewall::None => None,
        Firewall::Ufw => Some(Plan {
            add: vec![ufw(false, "tcp"), ufw(false, "udp")],
            undo: vec![ufw(true, "tcp"), ufw(true, "udp")],
            lasts: "It stays until you press Undo, also after you switch this off.",
            scope: "Only incoming connections on this network connection.",
        }),
        Firewall::Firewalld => Some(Plan {
            add: vec![
                firewalld("--add-rich-rule", "tcp"),
                firewalld("--add-rich-rule", "udp"),
            ],
            undo: vec![
                firewalld("--remove-rich-rule", "tcp"),
                firewalld("--remove-rich-rule", "udp"),
            ],
            lasts: "It stays until you press Undo, or until the firewall is reloaded or this \
                    computer restarts, also after you switch this off.",
            scope: "It is added to the default zone only.",
        }),
    }
}

/// Runs one command with administrator rights. Returns the exit code, or why it
/// could not be started.
pub trait Runner: Send + Sync {
    fn run(&self, cmd: &Cmd) -> Result<i32, String>;
}

/// `pkexec PROGRAM ARGS...`: polkit asks the person for the password in its own
/// window. Input and output are closed; this process never sees the password.
pub struct Pkexec;

impl Runner for Pkexec {
    fn run(&self, cmd: &Cmd) -> Result<i32, String> {
        if !Path::new(PKEXEC).is_file() {
            return Err("pkexec is not installed".into());
        }
        let status = Command::new(PKEXEC)
            .arg(cmd.program)
            .args(&cmd.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("could not start pkexec: {e}"))?;
        status
            .code()
            .ok_or_else(|| "pkexec was ended by a signal".to_string())
    }
}

/// How a run of commands ended. `step` counts from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every command exited 0. That says the commands ran, not that the
    /// firewall now lets the device in.
    Done,
    /// pkexec 126 (not authorised, window closed) or 127 (no password prompt)
    /// at command `step` of `of`.
    Cancelled { step: usize, of: usize },
    /// Command `step` of `of` exited with `code`.
    Failed { code: i32, step: usize, of: usize },
    /// Command `step` of `of` could not be started at all.
    CouldNot { why: String, step: usize, of: usize },
}

impl Outcome {
    /// Whether at least one command ran to the end, so a rule may be in place.
    pub fn applied_any(&self) -> bool {
        match self {
            Self::Done => true,
            Self::Cancelled { step, .. }
            | Self::Failed { step, .. }
            | Self::CouldNot { step, .. } => *step > 1,
        }
    }

    /// The line for the window. `after_open` adds the reminder that the
    /// firewall may still have another reason.
    pub fn message(&self, what: &str, after_open: bool) -> String {
        let earlier = if self.applied_any() {
            " The first command (TCP) may already be applied; Undo removes it."
        } else {
            ""
        };
        match self {
            Self::Done if after_open => format!(
                "The commands ran ({what}). If the iPhone still cannot connect, the firewall \
                 may have another reason (IPv6, another zone)."
            ),
            Self::Done => format!("The commands ran ({what})."),
            Self::Cancelled { step, of } => format!(
                "Cancelled at step {step} of {of}: the password window was closed or refused, \
                 or this desktop has no password prompt.{earlier}"
            ),
            Self::Failed { code, step, of } => {
                format!("Failed at step {step} of {of} with code {code}.{earlier}")
            }
            Self::CouldNot { why, step, of } => {
                format!("Could not run step {step} of {of}: {why}.{earlier}")
            }
        }
    }
}

/// Runs the commands in order and stops at the first one that is not 0.
pub fn run_all(runner: &dyn Runner, cmds: &[Cmd]) -> Outcome {
    let of = cmds.len();
    for (i, cmd) in cmds.iter().enumerate() {
        let step = i + 1;
        match runner.run(cmd) {
            Ok(0) => {}
            Ok(126 | 127) => return Outcome::Cancelled { step, of },
            Ok(code) => return Outcome::Failed { code, step, of },
            Err(why) => return Outcome::CouldNot { why, step, of },
        }
    }
    Outcome::Done
}

/// A run on a worker thread, so the window never waits for the password.
pub struct Job {
    rx: Receiver<Outcome>,
    _thread: JoinHandle<()>,
}

impl Job {
    /// Starts the commands. `wake` is called once when they have finished, for
    /// the window to repaint. Call this only from a button press.
    pub fn start(
        runner: Arc<dyn Runner>,
        cmds: Vec<Cmd>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let outcome = run_all(runner.as_ref(), &cmds);
            // Programs and codes only. No output and no password exists here.
            match &outcome {
                Outcome::Done => info!("Firewall rule run finished"),
                other => warn!(?other, "Firewall rule run did not finish"),
            }
            let _ = tx.send(outcome);
            wake();
        });
        Self {
            rx,
            _thread: thread,
        }
    }

    /// The result, once there is one. `None` while it is still running.
    pub fn poll(&self) -> Option<Outcome> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Outcome::CouldNot {
                why: "the helper thread stopped".into(),
                step: 1,
                of: 1,
            }),
        }
    }
}

/// What a running or finished job was for.
enum Kind {
    Open(Box<Plan>),
    Undo,
}

/// The state behind the firewall buttons: what was found, the run in progress,
/// and the rule this session added. No window code, so it can be tested.
pub struct Helper {
    firewall: Firewall,
    local: Local,
    runner: Arc<dyn Runner>,
    job: Option<(Job, Kind)>,
    /// The plan whose add commands ran here. Undo is allowed only for this.
    applied: Option<Plan>,
    result: Option<String>,
}

impl Helper {
    /// Takes what was found and the runner that will carry out the commands.
    pub fn new(firewall: Firewall, local: Local, runner: Arc<dyn Runner>) -> Self {
        Self {
            firewall,
            local,
            runner,
            job: None,
            applied: None,
            result: None,
        }
    }

    pub fn firewall(&self) -> Firewall {
        self.firewall
    }

    pub fn local(&self) -> &Local {
        &self.local
    }

    /// The plan for what was found, if there is exactly one network.
    pub fn plan(&self) -> Option<Plan> {
        match &self.local {
            Local::One(lan) => plan(self.firewall, lan),
            _ => None,
        }
    }

    /// Whether a command is running now.
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Whether Open may run: nothing is running and there is a plan.
    pub fn can_open(&self) -> bool {
        !self.busy() && self.plan().is_some()
    }

    /// Undo only takes back what Open did in this session, so it can never
    /// delete a rule the person made themselves.
    pub fn can_undo(&self) -> bool {
        !self.busy() && self.applied.is_some()
    }

    /// The sentence about the last finished run, if any.
    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    /// Runs the add commands. Call from the Open button only.
    pub fn open(&mut self, wake: impl FnOnce() + Send + 'static) {
        if !self.can_open() {
            return;
        }
        let Some(plan) = self.plan() else { return };
        let job = Job::start(self.runner.clone(), plan.add.clone(), wake);
        self.result = None;
        self.job = Some((job, Kind::Open(Box::new(plan))));
    }

    /// Runs the undo commands of what Open did. Call from the Undo button only.
    pub fn undo(&mut self, wake: impl FnOnce() + Send + 'static) {
        if !self.can_undo() {
            return;
        }
        let Some(plan) = &self.applied else { return };
        let job = Job::start(self.runner.clone(), plan.undo.clone(), wake);
        self.result = None;
        self.job = Some((job, Kind::Undo));
    }

    /// Takes in a finished job. Returns whether something changed.
    pub fn poll(&mut self) -> bool {
        let Some((job, _)) = &self.job else {
            return false;
        };
        let Some(outcome) = job.poll() else {
            return false;
        };
        let Some((_, kind)) = self.job.take() else {
            return false;
        };
        match kind {
            Kind::Open(plan) => {
                if outcome.applied_any() {
                    self.applied = Some(*plan);
                }
                self.result = Some(outcome.message("ports opened for this network", true));
            }
            Kind::Undo => {
                if outcome == Outcome::Done {
                    self.applied = None;
                }
                self.result = Some(outcome.message("rule removed", false));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests;
