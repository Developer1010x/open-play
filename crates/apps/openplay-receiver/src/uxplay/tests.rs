//! Tests of the UxPlay supervisor: the arguments and the code file it gives the
//! child, the event lines it accepts, the wrong-code count and waits, and
//! stopping the child. Shell scripts stand in for UxPlay.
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

fn pin(digits: &str) -> Pin {
    Pin::parse(digits).unwrap()
}

/// Starts `binary` expecting code 1234, killed after 3 wrong codes.
fn start(binary: &Path) -> io::Result<Supervisor> {
    Supervisor::start(binary, &[], STOP_GRACE, &pin("1234"), 3)
}

/// True while the child has not ended (reaps it if it has).
fn alive_unreaped(sup: &mut Supervisor) -> bool {
    matches!(lock(&sup.child).try_wait(), Ok(None))
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn argv_reads_only_our_code_file_and_carries_no_pin_option_and_no_code() {
    let file = Path::new("/run/user/1000/openplay-uxplay-1-2.rc");
    let args = strings(&build_args("Room 4", false, file));
    // `-reg /dev/null` is what keeps a returning device from skipping the PIN
    // across runs: UxPlay accepts any key when `-reg` is absent.
    assert_eq!(
        args,
        [
            "-rc",
            "/run/user/1000/openplay-uxplay-1-2.rc",
            "-n",
            "Room 4",
            "-nh",
            "-reg",
            "/dev/null",
            "-p",
            "47000"
        ]
    );
    // A bare `-pin` without the file read means code 0000 for a device that
    // skips pair-pin-start: the code comes from the file alone.
    assert!(!args.iter().any(|a| a == "-pin"), "{args:?}");
    assert_eq!(
        strings(&build_args("Room 4", true, file)).last().unwrap(),
        "-fs"
    );
}

#[test]
fn a_name_cannot_inject_an_option_or_a_second_argument() {
    let file = Path::new("/tmp/f.rc");
    for evil in [
        "-vs 0",
        "--pw x",
        "-pin 1111",
        "- -rc /tmp/x",
        "-\u{202E}-fs",
    ] {
        let args = strings(&build_args(evil, false, file));
        assert_eq!(args.len(), 9, "{evil:?} gave {args:?}");
        assert_eq!(args[2], "-n", "{evil:?} gave {args:?}");
        assert!(!args[3].starts_with('-'), "{evil:?} gave {args:?}");
    }
    // Shell syntax is just text: there is no shell.
    let args = strings(&build_args("$(touch x); `id` | a", false, file));
    assert_eq!(args[3], "$(touch x); `id` | a");
    assert_eq!(args.len(), 9);
}

#[test]
fn event_lines_are_exact_tokens_only() {
    let good = [
        ("ready pin 4821", Event::Ready(pin("4821"))),
        ("refused no-fixed-pin", Event::Refused),
        ("refused no-registration-list", Event::Refused),
        ("refused no-dev-null", Event::Refused),
        ("pin-requested", Event::PinRequested),
        ("pair-failed", Event::PairingFailed),
        ("pair-ok", Event::Paired),
        ("mirror-start", Event::Mirroring),
        ("mirror-end", Event::MirrorEnded),
    ];
    for (line, want) in good {
        assert_eq!(parse_event(line), Some(want), "{line:?}");
    }
    for bad in [
        "",
        "pair-failed ",
        " pair-failed",
        "pair-failed x",
        "PAIR-FAILED",
        "ready pin 12345",
        "ready pin 12a4",
        "ready pin  1234",
        "ready pin",
        "refused",
        // What UxPlay prints on stdout is not an event, even on this channel.
        "raop_rtp_mirror starting mirroring",
        "*** ERROR lost connection with client (network problem?)",
        "*** CLIENT MUST NOW ENTER PIN = \"1234\" AS AIRPLAY PASSWORD",
        "Client Authentication Failure (client proof not validated)",
    ] {
        assert_eq!(parse_event(bad), None, "{bad:?}");
    }
    // The code is hidden from logs.
    assert!(!format!("{:?}", Event::Ready(pin("4821"))).contains("4821"));
}

/// Runs `pump` over `input` expecting code 1234, killed after `kill_after`.
/// Gives the wrong codes counted, the confirmation, the kills and the queue.
fn pump_over(input: &str, kill_after: u32) -> (u32, u8, u32, Vec<Event>) {
    let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE);
    let failures = AtomicU32::new(0);
    let confirmed = AtomicU8::new(WAITING);
    let kills = AtomicU32::new(0);
    let expect = pin("1234");
    let watch = Watch {
        expect: &expect,
        kill_after,
        failures: &failures,
        confirmed: &confirmed,
    };
    pump(input.as_bytes(), &tx, &watch, || {
        kills.fetch_add(1, Ordering::SeqCst);
    });
    (
        failures.load(Ordering::SeqCst),
        confirmed.load(Ordering::SeqCst),
        kills.load(Ordering::SeqCst),
        rx.try_iter().collect(),
    )
}

#[test]
fn wrong_codes_are_counted_even_when_the_queue_is_full() {
    // A flood of cheap pair-pin-start events fills the queue first.
    let mut input = "pin-requested\n".repeat(EVENT_QUEUE * 4);
    input.push_str(&"pair-failed\n".repeat(5));
    let (failures, _, kills, queued) = pump_over(&input, 3);
    assert_eq!(failures, 5);
    assert_eq!(kills, 1, "killed once, at the third");
    assert_eq!(queued.len(), EVENT_QUEUE);
    assert!(!queued.contains(&Event::PairingFailed));
}

#[test]
fn the_kill_comes_at_the_tries_left_for_the_code() {
    let (_, _, kills, _) = pump_over("pair-failed\n", 1);
    assert_eq!(kills, 1, "one try left: the first wrong code kills");
    let (_, _, kills, _) = pump_over("pair-failed\npair-failed\n", 3);
    assert_eq!(kills, 0);
}

#[test]
fn only_ready_with_our_code_confirms_and_anything_else_kills() {
    let (_, confirmed, kills, _) = pump_over("ready pin 1234\n", 3);
    assert_eq!((confirmed, kills), (OURS, 0));
    let (_, confirmed, kills, _) = pump_over("ready pin 0000\n", 3);
    assert_eq!((confirmed, kills), (WRONG, 1));
    let (_, confirmed, kills, _) = pump_over("refused no-fixed-pin\n", 3);
    assert_eq!((confirmed, kills), (WRONG, 1));
    // The first answer stands: a later one cannot change it either way.
    let (_, confirmed, kills, _) = pump_over("ready pin 0000\nready pin 1234\n", 3);
    assert_eq!((confirmed, kills), (WRONG, 1));
    let (_, confirmed, kills, _) = pump_over("ready pin 1234\nready pin 0000\n", 3);
    assert_eq!((confirmed, kills), (OURS, 0));
    let (_, confirmed, _, _) = pump_over("pin-requested\n", 3);
    assert_eq!(confirmed, WAITING);
}

#[test]
fn the_third_wrong_code_stops_uxplay_at_once_and_the_wait_grows_to_a_minute() {
    let start = Instant::now();
    let mut r = Rotation::default();
    assert!(
        !r.count(TRIES_PER_CODE - 1, start),
        "two wrong codes keep it"
    );
    assert!(r.count(TRIES_PER_CODE, start), "the third stops it at once");
    assert_eq!(r.locked_for(start), Some(Duration::from_secs(2)));
    assert!(!r.take_unlocked(start + Duration::from_millis(1_999)));
    assert!(r.take_unlocked(start + Duration::from_secs(2)));
    assert!(
        !r.take_unlocked(start + Duration::from_secs(3)),
        "once only"
    );
    // Each round waits longer, up to a minute, and stays there.
    let mut now = start;
    for want in [4, 8, 16, 32, 60, 60, 60] {
        r.new_run();
        assert!(r.count(TRIES_PER_CODE, now));
        assert_eq!(r.locked_for(now), Some(Duration::from_secs(want)));
        now += Duration::from_secs(want);
        assert!(r.take_unlocked(now));
    }
}

#[test]
fn guessing_during_the_wait_never_moves_it() {
    let start = Instant::now();
    let mut r = Rotation::default();
    assert!(r.count(TRIES_PER_CODE, start));
    let later = start + Duration::from_secs(1);
    for failures in [TRIES_PER_CODE + 1, TRIES_PER_CODE + 5, u32::MAX] {
        assert!(!r.count(failures, later), "a second stop");
    }
    assert_eq!(r.locked_for(later), Some(Duration::from_secs(1)));
}

#[test]
fn a_leave_does_not_reset_the_count_for_the_code() {
    let now = Instant::now();
    let mut r = Rotation::default();
    assert!(!r.count(2, now));
    assert_eq!(r.tries_left(), 1);
    // The device left: UxPlay restarts with a new code, the count stays.
    r.apply(&Event::Mirroring);
    r.apply(&Event::MirrorEnded);
    assert!(r.take_left());
    r.new_run();
    assert_eq!(r.tries_left(), 1);
    assert!(r.count(1, now), "the third wrong code over two runs");
    // Only the stop for wrong codes starts the count again.
    r.new_run();
    assert_eq!(r.tries_left(), TRIES_PER_CODE);
}

#[test]
fn no_event_shortens_a_wait_only_time_does() {
    let start = Instant::now();
    let mut r = Rotation::default();
    let mut now = start;
    for _ in 0..6 {
        r.new_run();
        assert!(r.count(TRIES_PER_CODE, now));
        now += MAX_ROTATE_WAIT;
        assert!(r.take_unlocked(now));
    }
    for event in [
        Event::Ready(pin("1234")),
        Event::PinRequested,
        Event::Paired,
        Event::Mirroring,
        Event::MirrorEnded,
        Event::Refused,
        Event::Exited,
    ] {
        r.apply(&event);
    }
    r.new_run();
    assert!(r.count(TRIES_PER_CODE, now));
    assert_eq!(
        r.locked_for(now),
        Some(MAX_ROTATE_WAIT),
        "an event shortened it"
    );
    let last_wrong = now;
    now += MAX_ROTATE_WAIT;
    assert!(r.take_unlocked(now));
    // Just under 30 minutes with no wrong code: still the long wait.
    let almost = last_wrong + WAIT_DECAY - Duration::from_secs(1);
    r.new_run();
    assert!(r.count(TRIES_PER_CODE, almost));
    assert_eq!(r.locked_for(almost), Some(MAX_ROTATE_WAIT));
    // 30 minutes after the last wrong code: back to the shortest.
    let quiet = almost + WAIT_DECAY;
    assert!(r.take_unlocked(quiet));
    r.new_run();
    assert!(r.count(TRIES_PER_CODE, quiet));
    assert_eq!(r.locked_for(quiet), Some(Duration::from_secs(2)));
}

#[test]
fn a_leaving_device_gets_a_new_code_unless_another_came_in_after_it() {
    let mut r = Rotation::default();
    assert!(!r.take_left());
    r.apply(&Event::Mirroring);
    r.apply(&Event::MirrorEnded);
    assert!(r.take_left());
    assert!(!r.take_left(), "once only");
    for next in [Event::PinRequested, Event::Paired, Event::Mirroring] {
        r.apply(&Event::MirrorEnded);
        r.apply(&next);
        assert!(!r.take_left(), "{next:?} was cut off");
    }
}

#[test]
fn the_big_code_is_asked_for_by_a_device_and_put_away_by_pairing_or_time() {
    let now = Instant::now();
    let mut seen = Seen::default();
    assert!(!seen.asking(now));
    seen.apply(&Event::PinRequested, now);
    assert!(seen.asking(now));
    assert!(!seen.asking(now + CODE_SHOWN_FOR), "shown for ever");
    seen.apply(&Event::Paired, now);
    assert!(!seen.asking(now));
    assert_eq!(seen.phase, Phase::Paired);
    seen.apply(&Event::PinRequested, now);
    seen.apply(&Event::Mirroring, now);
    assert!(!seen.asking(now));
    seen.apply(&Event::MirrorEnded, now);
    assert_eq!(seen.phase, Phase::Idle);
}

#[test]
fn the_child_gets_our_argv_and_events_only_from_its_event_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let argv_file = dir.path().join("argv");
    let body = format!(
        r#"for a in "$@"; do printf '%s\n' "$a"; done > '{}'
printf '%s\n' "$OPENPLAY_EVENT_FD" >> '{}'
echo 'raop_rtp_mirror starting mirroring'
echo 'mirror-start'
echo 'pair-failed' >&2
echo 'ready pin 1234' >&0
echo 'mirror-start' >&0
while :; do sleep 0.05; done"#,
        argv_file.display(),
        argv_file.display()
    );
    let fake = script(dir.path(), "fake-uxplay", &body);
    let args = build_args("-evil; touch pwned", true, Path::new("/dev/null"));
    let mut sup = Supervisor::start(&fake, &args, STOP_GRACE, &pin("1234"), 3).unwrap();
    let seen = wait_for(&mut sup, |e| *e == Event::Mirroring);
    assert_eq!(seen, [Event::Mirroring], "stdout or stderr became an event");
    assert_eq!(sup.confirmed(), Confirmation::Ours);
    assert_eq!(sup.failures(), 0, "stderr counted as a wrong code");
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
            "-reg",
            "/dev/null",
            "-p",
            "47000",
            "-fs",
            "0"
        ]
    );
    assert!(!dir.path().join("pwned").exists());
}

#[test]
fn the_third_wrong_code_kills_the_child_without_waiting_for_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let body = "for i in 1 2 3; do echo pair-failed >&0; done\nwhile :; do sleep 0.05; done";
    let fake = script(dir.path(), "guessed", body);
    let mut sup = start(&fake).unwrap();
    // Nothing polls: the reader thread alone has to end it.
    wait_until("the kill", || !alive_unreaped(&mut sup));
    assert_eq!(sup.failures(), TRIES_PER_CODE);
    let seen = sup.poll();
    assert!(seen.contains(&Event::Exited), "{seen:?}");
    assert!(!seen.contains(&Event::PairingFailed));
}

#[test]
fn two_wrong_codes_leave_the_child_running() {
    let dir = tempfile::tempdir().unwrap();
    let body = "echo pair-failed >&0\necho pair-failed >&0\necho mirror-start >&0\n\
                while :; do sleep 0.05; done";
    let fake = script(dir.path(), "two", body);
    let mut sup = start(&fake).unwrap();
    wait_for(&mut sup, |e| *e == Event::Mirroring);
    assert_eq!(sup.failures(), 2);
    assert!(alive_unreaped(&mut sup));
    sup.stop();
}

#[test]
fn a_child_which_ends_by_itself_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "short", "echo mirror-start >&0");
    let mut sup = start(&fake).unwrap();
    let mut seen = wait_for(&mut sup, |e| *e == Event::Exited);
    // As the window does on an exit: reap, and let the reader reach the end.
    sup.stop();
    let rest = sup.poll();
    assert!(!rest.contains(&Event::Exited), "Exited was reported twice");
    seen.extend(rest);
    assert!(seen.contains(&Event::Mirroring), "{seen:?}");
    assert!(sup.poll().is_empty());
}

#[test]
fn the_code_file_holds_only_the_code_is_private_and_goes_away() {
    let dir = tempfile::tempdir().unwrap();
    let pin = Pin::parse("0427").unwrap();
    let file = PinFile::create(dir.path(), &pin).unwrap();
    let path = file.path().to_path_buf();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "pin 0427\n");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // A second one never reuses or replaces the first.
    let other = PinFile::create(dir.path(), &pin).unwrap();
    assert_ne!(other.path(), path);
    drop(file);
    assert!(!path.exists());
    drop(other);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn stale_code_files_of_ended_processes_are_swept_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let ours = PinFile::create(dir.path(), &pin("0427")).unwrap();
    // No process has this number (above Linux's pid_max of 4194304).
    let dead = dir.path().join("openplay-uxplay-4194305-7.rc");
    // Process 1 is always running.
    let live = dir.path().join("openplay-uxplay-1-7.rc");
    let others = [
        "openplay-uxplay-4194305-7.rc.bak",
        "openplay-uxplay-x-7.rc",
        "notes.rc",
    ];
    for path in [&dead, &live] {
        std::fs::write(path, "pin 1111\n").unwrap();
    }
    for name in others {
        std::fs::write(dir.path().join(name), "").unwrap();
    }
    // A directory with the name is not removed either.
    let folder = dir.path().join("openplay-uxplay-4194305-8.rc");
    std::fs::create_dir(&folder).unwrap();
    PinFile::sweep_stale(dir.path());
    assert!(!dead.exists(), "a stale code file was kept");
    assert!(live.exists() && ours.path().exists() && folder.is_dir());
    for name in others {
        assert!(dir.path().join(name).exists(), "{name} was removed");
    }
}

#[test]
fn stop_does_not_wait_for_a_pipe_held_open_by_a_grandchild() {
    let dir = tempfile::tempdir().unwrap();
    // The grandchild keeps a copy of the event pipe for 6 s.
    let fake = script(
        dir.path(),
        "fake",
        "exec 3>&0\nsleep 6 &\nwhile :; do sleep 0.05; done",
    );
    let mut sup = start(&fake).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let began = Instant::now();
    sup.stop();
    let took = began.elapsed();
    assert!(
        took < READER_JOIN + Duration::from_secs(2),
        "stop took {took:?}"
    );
}

#[test]
fn random_codes_are_four_digits_never_0000_and_change() {
    // UxPlay exits on `-pin 0000`; 9999 is its largest code.
    assert!(!PIN_RANGE.contains(&0));
    assert_eq!((PIN_RANGE.start, PIN_RANGE.end), (1, 10_000));
    let codes: std::collections::HashSet<String> = (0..2_000)
        .map(|_| Pin::random().digits().to_string())
        .collect();
    assert!(codes
        .iter()
        .all(|c| c.len() == 4 && c.bytes().all(|b| b.is_ascii_digit()) && c != "0000"));
    assert!(
        codes.len() > 1_500,
        "only {} different codes of 2000",
        codes.len()
    );
}

#[test]
fn a_countdown_never_reads_zero_while_waiting() {
    assert_eq!(whole_seconds(Duration::from_millis(1)), 1);
    assert_eq!(whole_seconds(Duration::from_millis(59_001)), 60);
    assert_eq!(whole_seconds(Duration::from_secs(4)), 4);
    assert_eq!(whole_seconds(Duration::ZERO), 0);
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
        Some(Path::new("lib/uxplay")),
        Some(PathBuf::from("target/uxplay/uxplay")),
    );
    assert_eq!(got, [PathBuf::from("/opt/openplay/uxplay")]);
    // A relative executable directory gives nothing either.
    assert!(candidates(None, Some(Path::new("bin")), None, None).is_empty());
    // Absolute ones keep their order: explicit, beside, installed, checkout.
    let got = candidates(
        Some(Path::new("/a/uxplay")),
        Some(exe_dir),
        Some(Path::new("/b/uxplay")),
        Some(PathBuf::from("/c/uxplay")),
    );
    assert_eq!(
        got,
        [
            PathBuf::from("/a/uxplay"),
            PathBuf::from("/opt/openplay/uxplay"),
            PathBuf::from("/b/uxplay"),
            PathBuf::from("/c/uxplay")
        ]
    );
}

#[test]
fn if_this_process_dies_the_guard_stops_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = start(&fake).unwrap();
    let pid = lock(&sup.child).id();
    assert!(alive(pid));
    // What the death of this process does: the write end of the pipe closes.
    drop(sup.guard_pipe.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive_unreaped(&mut sup) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!alive_unreaped(&mut sup), "the child was left running");
}

#[test]
fn a_normal_stop_does_not_leave_the_guard_running() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = start(&fake).unwrap();
    let guard = sup.guard.id();
    assert!(alive(guard));
    sup.stop();
    assert!(!alive(guard));
}

#[test]
fn stop_ends_a_child_which_answers_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let fake = script(dir.path(), "fake", "while :; do sleep 0.05; done");
    let mut sup = start(&fake).unwrap();
    let pid = lock(&sup.child).id();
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
    let mut sup = Supervisor::start(&fake, &[], grace, &pin("1234"), 3).unwrap();
    let pid = lock(&sup.child).id();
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
    let sup = start(&fake).unwrap();
    let pid = lock(&sup.child).id();
    assert!(alive(pid));
    drop(sup);
    assert!(!alive(pid));
}

#[test]
fn a_missing_binary_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    assert!(start(&dir.path().join("nope")).is_err());
}
