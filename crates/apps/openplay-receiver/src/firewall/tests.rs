//! No test here runs pkexec, sudo, ufw, firewall-cmd, systemctl or ip.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;

fn host(text: &str) -> Option<Network> {
    Network::parse_host(text)
}

fn net(text: &str) -> Network {
    host(text).expect("valid test network")
}

#[test]
fn network_address_is_worked_out_from_the_host_and_prefix() {
    assert_eq!(net("192.168.1.23/24").to_string(), "192.168.1.0/24");
    assert_eq!(net("192.168.77.200/23").to_string(), "192.168.76.0/23");
    assert_eq!(net("10.200.3.4/16").to_string(), "10.200.0.0/16");
    assert_eq!(net("172.20.9.9/30").to_string(), "172.20.9.8/30");
    assert_eq!(net("172.31.255.1/16").to_string(), "172.31.0.0/16");
}

#[test]
fn only_rfc1918_hosts_and_prefix_16_to_30_are_taken() {
    for bad in [
        "8.8.8.8/24",
        "100.64.1.1/24",
        "169.254.1.1/24",
        "127.0.0.1/24",
        "172.15.0.1/16",
        "172.32.0.1/16",
        "192.169.1.1/24",
        "11.0.0.1/24",
        "192.168.1.1/8",
        "10.0.0.1/15",
        "192.168.1.1/31",
        "192.168.1.1/32",
        "192.168.1.1/0",
    ] {
        assert_eq!(host(bad), None, "{bad}");
    }
    for good in ["10.0.0.1/16", "172.16.0.1/30", "192.168.0.1/24"] {
        assert!(host(good).is_some(), "{good}");
    }
}

#[test]
fn garbage_and_injection_are_refused() {
    for bad in [
        "",
        "/24",
        "192.168.1.0",
        "192.168.1.0/",
        "192.168.1.0/24; rm -rf",
        "192.168.1.0/24 ",
        " 192.168.1.0/24",
        "192.168.1.0/24\n",
        "192.168.1.0/024",
        "192.168.1.0/+24",
        "192.168.1.0/2 4",
        "192.168.001.1/24",
        "192.168.1/24",
        "192.168.1.0/24/24",
        "$(id)/24",
        "192.168.1.0/24|id",
        "192.168.1.0/٢٤",
    ] {
        assert_eq!(host(bad), None, "{bad:?}");
    }
}

const IP_ONE: &str = "2: wlp3s0    inet 192.168.1.23/24 brd 192.168.1.255 scope global dynamic noprefixroute wlp3s0\\       valid_lft 86100sec\n";
const DOCKER: &str = "5: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0\\       valid_lft forever\n";
const ROUTE: &str = "default via 192.168.1.1 dev wlp3s0 proto dhcp metric 600\n";

#[test]
fn networks_ignore_public_and_repeats() {
    assert_eq!(parse_networks(IP_ONE), vec![net("192.168.1.0/24")]);
    let public = "3: eth1    inet 8.8.8.8/24 brd 8.8.8.255 scope global eth1\n";
    assert_eq!(
        parse_networks(&format!("{public}{IP_ONE}")),
        vec![net("192.168.1.0/24")]
    );
    let same = "4: eth2    inet 192.168.1.99/24 scope global eth2\n";
    assert_eq!(parse_networks(&format!("{IP_ONE}{same}")).len(), 1);
    assert_eq!(parse_networks(&format!("{IP_ONE}{DOCKER}")).len(), 2);
    assert!(parse_networks(public).is_empty());
    assert!(parse_networks("").is_empty());
    assert!(parse_networks("inet\ninet ;id/24\nnot ip at all").is_empty());
}

#[test]
fn interface_names_are_validated() {
    for good in [
        "wlp3s0",
        "eth0",
        "enx0a1b2c",
        "br-lan",
        "wlan0.100",
        "a",
        "123456789012345",
    ] {
        assert!(Iface::parse(good).is_some(), "{good}");
    }
    for bad in [
        "",
        "-evil",
        "--help",
        "eth0;id",
        "eth0 ",
        "a b",
        "$(id)",
        "eth0\n",
        "1234567890123456",
        "e\u{0301}th0",
        "eth0|x",
        "`id`",
    ] {
        assert!(Iface::parse(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn default_iface_is_taken_from_the_first_route_line_only() {
    assert_eq!(parse_default_iface(ROUTE).unwrap().as_str(), "wlp3s0");
    let two = format!("{ROUTE}default via 10.0.0.1 dev eth0 metric 700\n");
    assert_eq!(parse_default_iface(&two).unwrap().as_str(), "wlp3s0");
    assert_eq!(parse_default_iface(""), None);
    assert_eq!(parse_default_iface("default via 1.1.1.1\n"), None);
    assert_eq!(parse_default_iface("default via 1.1.1.1 dev\n"), None);
    for hostile in [
        "default via 192.168.1.1 dev -evil proto dhcp\n",
        "default via 192.168.1.1 dev eth0;id proto dhcp\n",
        "default via 192.168.1.1 dev 1234567890123456 proto dhcp\n",
    ] {
        assert_eq!(parse_default_iface(hostile), None, "{hostile}");
    }
}

fn lan(iface: &str, text: &str) -> Lan {
    Lan {
        iface: Iface::parse(iface).unwrap(),
        net: net(text),
    }
}

fn ufw_cmd(delete: bool, proto: &str) -> Cmd {
    let mut args: Vec<&str> = Vec::new();
    if delete {
        args.push("delete");
    }
    args.extend(["allow", "in", "on", "wlp3s0", "from", "192.168.1.0/24"]);
    args.extend(["to", "any", "port"]);
    args.extend(["47000:47002", "proto", proto]);
    Cmd {
        program: "/usr/sbin/ufw",
        args: args.into_iter().map(String::from).collect(),
    }
}

#[test]
fn ufw_plan_is_exactly_this() {
    let plan = plan(Firewall::Ufw, &lan("wlp3s0", "192.168.1.9/24")).unwrap();
    assert_eq!(plan.add, vec![ufw_cmd(false, "tcp"), ufw_cmd(false, "udp")]);
    assert_eq!(plan.undo, vec![ufw_cmd(true, "tcp"), ufw_cmd(true, "udp")]);
}

fn fwd_cmd(flag: &str, proto: &str) -> Cmd {
    Cmd {
        program: "/usr/bin/firewall-cmd",
        args: vec![format!(
            "{flag}=rule family=\"ipv4\" source address=\"192.168.1.0/24\" \
             port port=\"47000-47002\" protocol=\"{proto}\" accept"
        )],
    }
}

#[test]
fn firewalld_plan_is_exactly_this_and_runtime_only() {
    let plan = plan(Firewall::Firewalld, &lan("wlp3s0", "192.168.1.9/24")).unwrap();
    assert_eq!(
        plan.add,
        vec![
            fwd_cmd("--add-rich-rule", "tcp"),
            fwd_cmd("--add-rich-rule", "udp")
        ]
    );
    assert_eq!(
        plan.undo,
        vec![
            fwd_cmd("--remove-rich-rule", "tcp"),
            fwd_cmd("--remove-rich-rule", "udp")
        ]
    );
    for cmd in plan.add.iter().chain(&plan.undo) {
        assert!(!cmd.args.iter().any(|a| a.contains("permanent")));
    }
    assert!(plan.lasts.contains("restarts"));
    assert!(plan.scope.contains("default zone"));
    // The interface is not part of a firewalld rule.
    assert!(!plan.add[0].args[0].contains("wlp3s0"));
}

#[test]
fn no_plan_without_a_firewall() {
    assert_eq!(plan(Firewall::None, &lan("wlp3s0", "192.168.1.9/24")), None);
}

#[test]
fn the_ports_in_the_plan_are_the_ports_uxplay_uses() {
    assert_eq!(PORT_RANGE, "47000-47002");
    assert_eq!(crate::uxplay::UXPLAY_PORT, "47000");
}

#[test]
fn no_shell_character_reaches_an_argument() {
    let nets = [
        ("eth0", "10.1.2.3/16"),
        ("br-lan", "172.16.5.5/20"),
        ("wlan0.100", "192.168.200.1/30"),
    ];
    for fw in [Firewall::Ufw, Firewall::Firewalld] {
        for (iface, n) in nets {
            let plan = plan(fw, &lan(iface, n)).unwrap();
            for cmd in plan.add.iter().chain(&plan.undo) {
                assert!(cmd.program.starts_with('/'));
                assert!(!cmd.program.contains(' '));
                for arg in &cmd.args {
                    // The firewalld rule holds spaces and double quotes by its
                    // own syntax; they are one argument, never shell text.
                    let ok = |c: char| c.is_ascii_alphanumeric() || " .:/-=\"".contains(c);
                    assert!(arg.chars().all(ok), "{arg:?}");
                    assert!(!arg.contains(|c| ";|&$`\\'<>(){}*?!#~\n".contains(c)));
                }
            }
        }
    }
}

#[test]
fn the_copy_text_quotes_for_a_terminal() {
    let ufw = plan(Firewall::Ufw, &lan("wlp3s0", "192.168.1.9/24")).unwrap();
    assert_eq!(
        ufw.copy_text(),
        "sudo /usr/sbin/ufw allow in on wlp3s0 from 192.168.1.0/24 to any port 47000:47002 proto tcp\n\
         sudo /usr/sbin/ufw allow in on wlp3s0 from 192.168.1.0/24 to any port 47000:47002 proto udp"
    );
    let fwd = plan(Firewall::Firewalld, &lan("wlp3s0", "192.168.1.9/24")).unwrap();
    assert_eq!(
        fwd.add[0].sudo_line(),
        "sudo /usr/bin/firewall-cmd '--add-rich-rule=rule family=\"ipv4\" \
         source address=\"192.168.1.0/24\" port port=\"47000-47002\" \
         protocol=\"tcp\" accept'"
    );
    assert_eq!(shell_word("it's"), "'it'\\''s'");
    assert_eq!(shell_word(""), "''");
}

/// A scripted system: which paths exist, and what each command returns.
#[derive(Default)]
struct FakeSystem {
    files: Vec<&'static str>,
    codes: HashMap<String, i32>,
    ip: HashMap<String, String>,
    asked: Mutex<Vec<String>>,
}

impl Probe for FakeSystem {
    fn exists(&self, path: &str) -> bool {
        self.files.contains(&path)
    }
    fn status(&self, program: &str, args: &[&str]) -> Option<i32> {
        let line = format!("{program} {}", args.join(" "));
        self.asked.lock().unwrap().push(line.clone());
        self.codes.get(&line).copied()
    }
    fn stdout(&self, program: &str, args: &[&str]) -> Option<String> {
        let line = format!("{program} {}", args.join(" "));
        self.asked.lock().unwrap().push(line.clone());
        self.ip.get(&line).cloned()
    }
}

fn systemd(ufw: Option<i32>, fwd: Option<i32>) -> FakeSystem {
    let mut sys = FakeSystem {
        files: vec!["/usr/bin/systemctl"],
        ..Default::default()
    };
    for (unit, code) in [("ufw", ufw), ("firewalld", fwd)] {
        if let Some(c) = code {
            sys.codes
                .insert(format!("/usr/bin/systemctl is-active --quiet {unit}"), c);
        }
    }
    sys
}

#[test]
fn detect_reads_the_exit_code_of_systemctl() {
    assert_eq!(detect(&systemd(Some(0), Some(3))), Firewall::Ufw);
    assert_eq!(detect(&systemd(Some(3), Some(0))), Firewall::Firewalld);
    assert_eq!(detect(&systemd(Some(3), Some(3))), Firewall::None);
    assert_eq!(detect(&systemd(None, None)), Firewall::None);
    assert_eq!(detect(&systemd(Some(1), Some(4))), Firewall::None);
}

#[test]
fn detect_is_none_when_unclear() {
    // Both running: unclear.
    assert_eq!(detect(&systemd(Some(0), Some(0))), Firewall::None);
    // No systemctl at an absolute path.
    let mut sys = systemd(Some(0), None);
    sys.files.clear();
    assert_eq!(detect(&sys), Firewall::None);
    assert!(sys.asked.lock().unwrap().is_empty());
}

#[test]
fn detect_falls_back_to_bin_and_uses_fixed_arguments() {
    let mut sys = FakeSystem {
        files: vec!["/bin/systemctl"],
        ..Default::default()
    };
    sys.codes
        .insert("/bin/systemctl is-active --quiet ufw".into(), 0);
    assert_eq!(detect(&sys), Firewall::Ufw);
    for line in sys.asked.lock().unwrap().iter() {
        assert!(
            line.starts_with("/bin/systemctl is-active --quiet "),
            "{line}"
        );
    }
}

fn with_ip(route: &str, addrs: &[(&str, &str)]) -> FakeSystem {
    let mut sys = FakeSystem {
        files: vec!["/usr/bin/ip"],
        ..Default::default()
    };
    sys.ip
        .insert("/usr/bin/ip -4 -o route show default".into(), route.into());
    for (iface, text) in addrs {
        sys.ip.insert(
            format!("/usr/bin/ip -4 -o addr show dev {iface} scope global"),
            (*text).into(),
        );
    }
    sys
}

#[test]
fn only_the_default_route_interface_is_used_so_docker_does_not_hide_it() {
    let sys = with_ip(ROUTE, &[("wlp3s0", IP_ONE), ("docker0", DOCKER)]);
    assert_eq!(
        local_network(&sys),
        Local::One(lan("wlp3s0", "192.168.1.0/24"))
    );
    assert_eq!(
        sys.asked.lock().unwrap().as_slice(),
        [
            "/usr/bin/ip -4 -o route show default",
            "/usr/bin/ip -4 -o addr show dev wlp3s0 scope global"
        ]
    );
}

#[test]
fn a_hostile_interface_name_never_reaches_a_command() {
    for route in [
        "default via 1.1.1.1 dev -evil\n",
        "default via 1.1.1.1 dev eth0;id\n",
        "default via 1.1.1.1 dev 1234567890123456\n",
    ] {
        let sys = with_ip(route, &[]);
        assert_eq!(local_network(&sys), Local::Nothing, "{route}");
        // Only the route query was made.
        assert_eq!(sys.asked.lock().unwrap().len(), 1);
    }
}

#[test]
fn no_route_no_private_address_or_no_ip_gives_nothing_and_two_networks_several() {
    assert_eq!(local_network(&FakeSystem::default()), Local::Nothing);
    assert_eq!(local_network(&with_ip("", &[])), Local::Nothing);
    let public = "3: eth1    inet 8.8.8.8/24 scope global eth1\n";
    assert_eq!(
        local_network(&with_ip(ROUTE, &[("wlp3s0", public)])),
        Local::Nothing
    );
    let both = format!("{IP_ONE}4: wlp3s0 inet 10.0.0.5/24 scope global secondary wlp3s0\n");
    assert_eq!(
        local_network(&with_ip(ROUTE, &[("wlp3s0", &both)])),
        Local::Several
    );
}

#[test]
fn look_asks_for_the_network_only_when_a_firewall_runs() {
    let mut sys = systemd(Some(3), Some(3));
    sys.files.push("/usr/bin/ip");
    assert_eq!(look(&sys), (Firewall::None, Local::Nothing));
    assert!(!sys.asked.lock().unwrap().iter().any(|l| l.contains("/ip ")));
}

/// Answers from a script and records every command. Never runs anything.
struct FakeRunner {
    answers: Mutex<Vec<Result<i32, String>>>,
    seen: Mutex<Vec<Cmd>>,
}

impl FakeRunner {
    fn new(answers: Vec<Result<i32, String>>) -> Self {
        Self {
            answers: Mutex::new(answers),
            seen: Mutex::default(),
        }
    }
}

impl Runner for FakeRunner {
    fn run(&self, cmd: &Cmd) -> Result<i32, String> {
        self.seen.lock().unwrap().push(cmd.clone());
        self.answers.lock().unwrap().remove(0)
    }
}

fn two() -> Vec<Cmd> {
    plan(Firewall::Ufw, &lan("wlp3s0", "192.168.1.9/24"))
        .unwrap()
        .add
}

#[test]
fn exit_codes_map_to_outcomes() {
    let run = |answers| run_all(&FakeRunner::new(answers), &two());
    assert_eq!(run(vec![Ok(0), Ok(0)]), Outcome::Done);
    assert_eq!(run(vec![Ok(126)]), Outcome::Cancelled { step: 1, of: 2 });
    assert_eq!(run(vec![Ok(127)]), Outcome::Cancelled { step: 1, of: 2 });
    assert_eq!(
        run(vec![Ok(0), Ok(126)]),
        Outcome::Cancelled { step: 2, of: 2 }
    );
    assert_eq!(
        run(vec![Ok(1)]),
        Outcome::Failed {
            code: 1,
            step: 1,
            of: 2
        }
    );
    assert_eq!(
        run(vec![Ok(0), Ok(255)]),
        Outcome::Failed {
            code: 255,
            step: 2,
            of: 2
        }
    );
    assert_eq!(
        run(vec![Err("no pkexec".into())]),
        Outcome::CouldNot {
            why: "no pkexec".into(),
            step: 1,
            of: 2
        }
    );
}

#[test]
fn a_failed_step_stops_the_rest() {
    let fake = FakeRunner::new(vec![Ok(1)]);
    run_all(&fake, &two());
    assert_eq!(fake.seen.lock().unwrap().len(), 1);
}

#[test]
fn only_exit_zero_says_the_commands_ran() {
    for outcome in [
        Outcome::Cancelled { step: 1, of: 2 },
        Outcome::Cancelled { step: 2, of: 2 },
        Outcome::Failed {
            code: 1,
            step: 1,
            of: 2,
        },
        Outcome::CouldNot {
            why: "x".into(),
            step: 1,
            of: 2,
        },
    ] {
        let text = outcome.message("ports", true);
        assert!(!text.contains("commands ran"), "{text}");
        assert!(!text.contains("Done"), "{text}");
    }
    let open = Outcome::Done.message("ports", true);
    assert!(open.starts_with("The commands ran"));
    assert!(open.contains("IPv6, another zone"));
    let undo = Outcome::Done.message("rule removed", false);
    assert!(undo.starts_with("The commands ran"));
    assert!(!undo.contains("IPv6"));
    assert!(Outcome::Failed {
        code: 7,
        step: 1,
        of: 2
    }
    .message("x", true)
    .contains("code 7"));
}

#[test]
fn a_cancel_after_the_first_command_says_tcp_may_be_applied() {
    let late = Outcome::Cancelled { step: 2, of: 2 }.message("x", true);
    assert!(
        late.contains("first command (TCP) may already be applied"),
        "{late}"
    );
    assert!(late.contains("Undo removes it"));
    let early = Outcome::Cancelled { step: 1, of: 2 }.message("x", true);
    assert!(!early.contains("already be applied"), "{early}");
}

#[test]
fn a_job_runs_on_a_thread_and_wakes_the_window() {
    let fake = Arc::new(FakeRunner::new(vec![Ok(0), Ok(0)]));
    let (tx, woke) = mpsc::channel();
    let job = Job::start(fake.clone(), two(), move || {
        let _ = tx.send(());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let outcome = loop {
        if let Some(o) = job.poll() {
            break o;
        }
        assert!(Instant::now() < deadline, "job never finished");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(outcome, Outcome::Done);
    assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    assert_eq!(fake.seen.lock().unwrap().as_slice(), two().as_slice());
}

fn helper(answers: Vec<Result<i32, String>>) -> (Helper, Arc<FakeRunner>) {
    let fake = Arc::new(FakeRunner::new(answers));
    let local = Local::One(lan("wlp3s0", "192.168.1.9/24"));
    (Helper::new(Firewall::Ufw, local, fake.clone()), fake)
}

fn finish(h: &mut Helper) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !h.poll() {
        assert!(Instant::now() < deadline, "job never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn undo_is_off_until_open_has_run_here() {
    let (mut h, fake) = helper(vec![Ok(0), Ok(0), Ok(0), Ok(0)]);
    assert!(h.can_open());
    assert!(!h.can_undo());
    h.undo(|| {});
    assert!(!h.busy(), "undo must not start");
    assert!(fake.seen.lock().unwrap().is_empty());

    h.open(|| {});
    assert!(h.busy());
    assert!(!h.can_open() && !h.can_undo(), "both off while running");
    finish(&mut h);
    assert!(h.can_undo());
    assert!(h.result().unwrap().starts_with("The commands ran"));

    h.undo(|| {});
    finish(&mut h);
    assert!(!h.can_undo(), "removed, so Undo is off again");
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[2].args[0], "delete");
}

#[test]
fn a_cancelled_open_leaves_undo_off_and_a_half_open_leaves_it_on() {
    let (mut h, _) = helper(vec![Ok(126)]);
    h.open(|| {});
    finish(&mut h);
    assert!(!h.can_undo());
    assert!(h.can_open());

    let (mut h, _) = helper(vec![Ok(0), Ok(126)]);
    h.open(|| {});
    finish(&mut h);
    assert!(h.can_undo());
    assert!(h.result().unwrap().contains("first command (TCP)"));
}

#[test]
fn nothing_can_run_without_exactly_one_network() {
    let fake = Arc::new(FakeRunner::new(vec![]));
    for local in [Local::Nothing, Local::Several] {
        let mut h = Helper::new(Firewall::Ufw, local, fake.clone());
        assert!(!h.can_open());
        h.open(|| {});
        assert!(!h.busy());
    }
    assert!(fake.seen.lock().unwrap().is_empty());
}
