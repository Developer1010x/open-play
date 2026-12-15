use std::os::unix::fs::PermissionsExt;

use super::*;

/// Writes an executable shell script and returns its path.
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn wait_for(sup: &mut Supervisor, want: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        seen.extend(sup.poll());
        if seen.iter().any(&want) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("event did not arrive, saw {seen:?}");
}

/// True while `pid` is a live process.
fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn argv_has_the_pin_flag_and_the_name_as_its_own_argument() {
    let args = strings(&build_args("Room 4", false));
    // `-reg /dev/null` is what keeps a returning device from skipping the PIN
    // across runs: UxPlay accepts any key when `-reg` is absent.
    assert_eq!(
        args,
        [
            "-rc",
            "/dev/null",
            "-n",
            "Room 4",
            "-nh",
            "-pin",
            "-reg",
            "/dev/null",
            "-p",
            "47000"
        ]
    );
    assert_eq!(strings(&build_args("Room 4", true)).last().unwrap(), "-fs");
}

#[test]
fn a_name_cannot_inject_an_option_or_a_second_argument() {
    for evil in [
        "-vs 0",
        "--pw x",
        "-pin 1111",
        "- -rc /tmp/x",
        "-\u{202E}-fs",
    ] {
        let args = strings(&build_args(evil, false));
        assert_eq!(args.len(), 10, "{evil:?} gave {args:?}");
        assert!(!args[3].starts_with('-'), "{evil:?} gave {args:?}");
    }
    // Shell syntax is just text: there is no shell.
    let args = strings(&build_args("$(touch x); `id` | a", false));
    assert_eq!(args[3], "$(touch x); `id` | a");
    assert_eq!(args.len(), 10);
}

#[test]
fn names_are_cleaned_and_capped() {
    assert_eq!(clean_name("A\u{0}B\nC\u{200B}D", "x"), "ABCD");
    assert_eq!(clean_name("   ", "fallback"), "fallback");
    assert_eq!(clean_name("---", "fallback"), "fallback");
    assert_eq!(
        clean_name(&"a".repeat(500), "x").chars().count(),
        MAX_NAME_CHARS
    );
}

#[test]
fn lines_become_events() {
    assert_eq!(
        parse_line("connection request from Sam's iPhone (iPhone14,2) with deviceID = AA:BB"),
        Some(Event::Request {
            name: "Sam's iPhone".into()
        })
    );
    let Some(Event::Pin(pin)) =
        parse_line("*** CLIENT MUST NOW ENTER PIN = \"0420\" AS AIRPLAY PASSWORD")
    else {
        panic!("no pin");
    };
    assert_eq!(pin.digits(), "0420");
    assert!(!format!("{pin:?}").contains("0420"));
    assert_eq!(
        parse_line("raop_rtp_mirror starting mirroring"),
        Some(Event::Mirroring)
    );
    assert_eq!(
        parse_line("*** ERROR lost connection with client (network problem?)"),
        Some(Event::Disconnected)
    );
    assert_eq!(parse_line("Initialized server socket(s)"), None);
}

#[test]
fn a_pin_that_is_not_four_digits_is_ignored() {
    for bad in ["12345", "123", "12a4", "", "١٢٣٤"] {
        let line = format!("*** CLIENT MUST NOW ENTER PIN = \"{bad}\" AS AIRPLAY PASSWORD");
        assert_eq!(parse_line(&line), None, "{bad:?}");
    }
}

#[test]
fn a_peer_name_cannot_carry_hidden_characters() {
    let Some(Event::Request { name }) =
        parse_line("connection request from \u{202E}evil\u{0} (m) with deviceID = x")
    else {
        panic!("no request");
    };
    assert_eq!(name, "evil");
}

#[test]
fn long_lines_are_cut_not_stored() {
    let mut input = Vec::new();
    input.extend_from_slice(b"raop_rtp_mirror starting mirroring\n");
    input.extend_from_slice(&vec![b'x'; 1_000_000]);
    input.extend_from_slice(b"\nlast\n");
    let mut seen = Vec::new();
    read_capped_lines(&input[..], |l| seen.push(l.to_string()));
    // The huge line is not delivered at all, and the reader goes on after it.
    assert_eq!(seen, ["raop_rtp_mirror starting mirroring", "last"]);

    // A line exactly at the cap still gets through.
    let at_cap = format!("{}\n", "y".repeat(MAX_LINE_BYTES));
    let mut seen = Vec::new();
    read_capped_lines(at_cap.as_bytes(), |l| seen.push(l.len()));
    assert_eq!(seen, [MAX_LINE_BYTES]);
}

#[test]
fn locate_finds_an_explicit_absolute_file_only() {
    let dir = tempfile::tempdir().unwrap();
    let bin = script(dir.path(), "uxplay", "exit 0");
    assert_eq!(locate(Some(&bin)), Some(bin));
    let missing = dir.path().join("missing");
    assert_ne!(locate(Some(&missing)), Some(missing));
    // A directory is not a binary.
    assert_ne!(locate(Some(dir.path())), Some(dir.path().to_path_buf()));
}

#[test]
fn no_candidate_is_relative_to_the_current_directory() {
    let exe_dir = Path::new("/opt/openplay");
    let got = candidates(
        Some(Path::new("uxplay")),
        Some(exe_dir),
        Some(PathBuf::from("target/uxplay/uxplay")),
    );
    assert_eq!(got, [PathBuf::from("/opt/openplay/uxplay")]);
    // A relative executable directory gives nothing either.
    assert!(candidates(None, Some(Path::new("bin")), None).is_empty());
    // Absolute ones keep their order: explicit, beside, checkout.
    let got = candidates(
        Some(Path::new("/a/uxplay")),
        Some(exe_dir),
        Some(PathBuf::from("/c/uxplay")),
    );
    assert_eq!(
        got,
        [
            PathBuf::from("/a/uxplay"),
            PathBuf::from("/opt/openplay/uxplay"),
            PathBuf::from("/c/uxplay")
        ]
    );
}

fn pin(digits: &str) -> Event {
    parse_line(&format!(
        "*** CLIENT MUST NOW ENTER PIN = \"{digits}\" AS AIRPLAY PASSWORD"
    ))
    .unwrap()
}

#[test]
fn a_pin_is_taken_before_the_request_and_dropped_by_it() {
    let mut seen = Seen::default();
    // UxPlay logs the PIN first, at pair start, and the request later.
    seen.apply(pin("1111"));
    assert_eq!(seen.pin.as_ref().unwrap().digits(), "1111");
    seen.apply(Event::Request { name: "Kim".into() });
    assert!(seen.pin.is_none(), "an old PIN outlived the next request");
    seen.apply(pin("2222"));
    assert_eq!(seen.pin.as_ref().unwrap().digits(), "2222");
    seen.apply(Event::Mirroring);
    assert!(seen.pin.is_none());
}

#[test]
fn no_pin_is_taken_while_mirroring_and_none_is_kept_after_a_disconnect() {
    let mut seen = Seen::default();
    seen.apply(Event::Mirroring);
    seen.apply(pin("3333"));
    assert!(seen.pin.is_none(), "a PIN appeared while mirroring");
    seen.apply(Event::Disconnected);
    seen.apply(pin("4444"));
    seen.apply(Event::Disconnected);
    assert!(seen.pin.is_none());
    assert_eq!(seen.phase, Phase::Idle);
}

#[test]
fn if_this_process_dies_the_guard_stops_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = Supervisor::start(&fake, &[], STOP_GRACE).unwrap();
    let pid = sup.child.id();
    assert!(alive(pid));
    // What the death of this process does: the write end of the pipe closes.
    drop(sup.guard_pipe.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive_unreaped(&mut sup) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!alive_unreaped(&mut sup), "the child was left running");
}

/// True while the child has not ended (reaps it if it has).
fn alive_unreaped(sup: &mut Supervisor) -> bool {
    matches!(sup.child.try_wait(), Ok(None))
}

#[test]
fn a_normal_stop_does_not_leave_the_guard_running() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = Supervisor::start(&fake, &[], STOP_GRACE).unwrap();
    let guard = sup.guard.id();
    assert!(alive(guard));
    sup.stop();
    assert!(!alive(guard));
}

#[test]
fn the_child_gets_our_argv_and_its_lines_become_events() {
    let dir = tempfile::tempdir().unwrap();
    let argv_file = dir.path().join("argv");
    let body = format!(
        r#"for a in "$@"; do printf '%s\n' "$a"; done > '{}'
echo 'connection request from Kim (Mac) with deviceID = 11:22'
echo '*** CLIENT MUST NOW ENTER PIN = "7391" AS AIRPLAY PASSWORD'
echo 'raop_rtp_mirror starting mirroring'
while :; do sleep 0.05; done"#,
        argv_file.display()
    );
    let fake = script(dir.path(), "fake-uxplay", &body);
    let args = build_args("-evil; touch pwned", true);
    let mut sup = Supervisor::start(&fake, &args, STOP_GRACE).unwrap();
    let seen = wait_for(&mut sup, |e| *e == Event::Mirroring);
    assert_eq!(seen[0], Event::Request { name: "Kim".into() });
    assert!(matches!(&seen[1], Event::Pin(p) if p.digits() == "7391"));
    sup.stop();

    let got = std::fs::read_to_string(&argv_file).unwrap();
    let got: Vec<&str> = got.lines().collect();
    assert_eq!(
        got,
        [
            "-rc",
            "/dev/null",
            "-n",
            "evil; touch pwned",
            "-nh",
            "-pin",
            "-reg",
            "/dev/null",
            "-p",
            "47000",
            "-fs"
        ]
    );
    assert!(!dir.path().join("pwned").exists());
}

#[test]
fn stop_ends_a_child_which_answers_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = Supervisor::start(&fake, &[], STOP_GRACE).unwrap();
    let pid = sup.child.id();
    assert!(alive(pid));
    let began = Instant::now();
    sup.stop();
    assert!(!alive(pid));
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "took {:?}",
        began.elapsed()
    );
}

#[test]
fn a_child_which_ignores_sigterm_is_killed_after_the_grace_time() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(
        dir.path(),
        "stubborn",
        "trap '' TERM\nwhile :; do sleep 0.05; done",
    );
    let grace = Duration::from_millis(400);
    let mut sup = Supervisor::start(&fake, &[], grace).unwrap();
    let pid = sup.child.id();
    std::thread::sleep(Duration::from_millis(150)); // let the trap be set
    let began = Instant::now();
    sup.stop();
    let took = began.elapsed();
    assert!(!alive(pid), "still running");
    assert!(took >= grace, "killed before the grace time: {took:?}");
    assert!(took < grace + Duration::from_secs(2), "took {took:?}");
}

#[test]
fn dropping_the_supervisor_leaves_no_child() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let sup = Supervisor::start(&fake, &[], STOP_GRACE).unwrap();
    let pid = sup.child.id();
    assert!(alive(pid));
    drop(sup);
    assert!(!alive(pid));
}

#[test]
fn a_child_which_ends_by_itself_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(
        dir.path(),
        "short",
        "echo 'raop_rtp_mirror starting mirroring'",
    );
    let mut sup = Supervisor::start(&fake, &[], STOP_GRACE).unwrap();
    let seen = wait_for(&mut sup, |e| *e == Event::Exited);
    assert!(seen.contains(&Event::Mirroring));
    assert!(sup.poll().is_empty(), "Exited was reported twice");
}

#[test]
fn a_missing_binary_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Supervisor::start(&dir.path().join("nope"), &[], STOP_GRACE).is_err());
}
