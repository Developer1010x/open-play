//! Shared Camera Link vectors in `fixtures/camera/`, which the Kotlin port
//! (`android/core-camera`) must also pass (see `fixtures/README.md`).
//!
//! `params.json`, `frames.json` and `session.json` pin rules: which stream
//! parameters are accepted, how the frame queue drops and counts, what the
//! watchdog refuses and when it calls a stream stalled or misbehaving, and the
//! session's state after each step of a scripted run of the real `CameraLink`.
//! `wire.json` pins bytes: the messages on the `camera` data channel
//! (`src/camera_link/wire.rs`). Each test builds its file from what
//! the Rust code does now and fails if the saved one differs.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures` writes
//! the files instead.

use openplay_abilities::camera_link::{
    AskError, CameraLink, CameraState, DecideResult, DeviceError, DevicePath, DevicePolicy,
    FakeCamera, Frame, FrameError, FrameQueue, FrameRefused, Indicator, ParamError, StartError,
    StopReason, StreamParams, VirtualCamera, Watchdog, WatchdogConfig, MAX_BITRATE_KBPS, MAX_FPS,
    MAX_HEIGHT, MAX_WIDTH, MIN_BITRATE_KBPS, MIN_FPS, MIN_HEIGHT, MIN_WIDTH,
};
use openplay_abilities::input::Millis;
use openplay_abilities::{Abilities, Ability, Outcome, PromptId, RequestError, Scope};
use openplay_crypto::pairing::PairedStore;
use serde_json::{json, Value};
use std::path::PathBuf;

// ── Writing and comparing ──────────────────────────────────────────────────────

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures";
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fresh).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/{name} ({e}). Write it with: {regenerate}")
        });
    if saved == fresh {
        return;
    }
    let (saved_cases, fresh_cases) = (&saved["cases"], &fresh["cases"]);
    let first = (0..)
        .find(|&i| saved_cases.get(i) != fresh_cases.get(i))
        .filter(|_| saved_cases.is_array());
    let detail = match first {
        Some(i) if saved_cases.get(i).is_some() || fresh_cases.get(i).is_some() => format!(
            "first difference in case {i}:\n  saved: {}\n  now:   {}",
            saved_cases.get(i).unwrap_or(&Value::Null),
            fresh_cases.get(i).unwrap_or(&Value::Null)
        ),
        _ => "the difference is outside \"cases\"".to_string(),
    };
    panic!(
        "fixtures/{name} no longer matches what the Rust code does; {detail}\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

// ── Stream parameters ──────────────────────────────────────────────────────────

fn param_error_name(e: ParamError) -> &'static str {
    match e {
        ParamError::Codec => "codec",
        ParamError::Width => "width",
        ParamError::Height => "height",
        ParamError::Odd => "odd",
        ParamError::Fps => "fps",
        ParamError::Bitrate => "bitrate",
    }
}

fn limits() -> Value {
    json!({
        "min_width": MIN_WIDTH,
        "max_width": MAX_WIDTH,
        "min_height": MIN_HEIGHT,
        "max_height": MAX_HEIGHT,
        "min_fps": MIN_FPS,
        "max_fps": MAX_FPS,
        "min_bitrate_kbps": MIN_BITRATE_KBPS,
        "max_bitrate_kbps": MAX_BITRATE_KBPS,
    })
}

#[test]
fn camera_params_fixtures() {
    let n = |name: &str, c: &str, w: u32, h: u32, f: u32, b: u32| {
        (name.to_string(), c.to_string(), w, h, f, b)
    };
    let inputs = vec![
        n("normal_720p", "h264", 1280, 720, 30, 4000),
        n("upper_case_codec", "H264", 1280, 720, 30, 4000),
        n("vga_15fps", "h264", 640, 480, 15, 1000),
        n(
            "all_minimums",
            "h264",
            MIN_WIDTH,
            MIN_HEIGHT,
            MIN_FPS,
            MIN_BITRATE_KBPS,
        ),
        n(
            "all_maximums",
            "h264",
            MAX_WIDTH,
            MAX_HEIGHT,
            MAX_FPS,
            MAX_BITRATE_KBPS,
        ),
        n("portrait_1080x1920", "h264", 1080, 1920, 30, 8000),
        n("codec_vp8", "vp8", 1280, 720, 30, 4000),
        n("codec_h265", "h265", 1280, 720, 30, 4000),
        n("codec_empty", "", 1280, 720, 30, 4000),
        n("codec_trailing_space", "h264 ", 1280, 720, 30, 4000),
        n("codec_leading_space", " h264", 1280, 720, 30, 4000),
        n("codec_fullwidth_digit", "h26\u{ff14}", 1280, 720, 30, 4000),
        n("codec_dotted", "h.264", 1280, 720, 30, 4000),
        n("codec_avc", "avc", 1280, 720, 30, 4000),
        n(
            "codec_non_ascii_letter",
            "H\u{0130}264",
            1280,
            720,
            30,
            4000,
        ),
        n("codec_bad_and_width_bad", "vp9", 0, 0, 0, 0),
        n("width_zero", "h264", 0, 720, 30, 4000),
        n("width_just_below", "h264", MIN_WIDTH - 2, 720, 30, 4000),
        n("width_just_above", "h264", MAX_WIDTH + 2, 720, 30, 4000),
        n("width_u32_max", "h264", u32::MAX, 720, 30, 4000),
        n("height_zero", "h264", 1280, 0, 30, 4000),
        n("height_just_below", "h264", 1280, MIN_HEIGHT - 2, 30, 4000),
        n("height_just_above", "h264", 1280, MAX_HEIGHT + 2, 30, 4000),
        n("height_u32_max", "h264", 1280, u32::MAX, 30, 4000),
        n("width_and_height_bad", "h264", 0, 0, 30, 4000),
        n("odd_width", "h264", 1281, 720, 30, 4000),
        n("odd_height", "h264", 1280, 721, 30, 4000),
        n("odd_min_width", "h264", MIN_WIDTH + 1, 720, 30, 4000),
        n("odd_width_bad_fps", "h264", 1281, 720, 0, 4000),
        n("fps_zero", "h264", 1280, 720, 0, 4000),
        n("fps_just_above", "h264", 1280, 720, MAX_FPS + 1, 4000),
        n("fps_u32_max", "h264", 1280, 720, u32::MAX, 4000),
        n("bitrate_zero", "h264", 1280, 720, 30, 0),
        n(
            "bitrate_just_below",
            "h264",
            1280,
            720,
            30,
            MIN_BITRATE_KBPS - 1,
        ),
        n(
            "bitrate_just_above",
            "h264",
            1280,
            720,
            30,
            MAX_BITRATE_KBPS + 1,
        ),
        n("bitrate_u32_max", "h264", 1280, 720, 30, u32::MAX),
        n("fps_and_bitrate_bad", "h264", 1280, 720, 0, 0),
    ];
    let cases: Vec<Value> = inputs
        .into_iter()
        .map(|(name, codec, w, h, f, b)| {
            let input =
                json!({"codec": codec, "width": w, "height": h, "fps": f, "bitrate_kbps": b});
            match StreamParams::new(&codec, w, h, f, b) {
                Ok(p) => {
                    assert_eq!(
                        (p.width(), p.height(), p.fps(), p.bitrate_kbps()),
                        (w, h, f, b)
                    );
                    json!({"name": name, "input": input, "expect": "ok"})
                }
                Err(e) => json!({
                    "name": name,
                    "input": input,
                    "expect": "refused",
                    "error": param_error_name(e),
                    "message": e.to_string(),
                }),
            }
        })
        .collect();
    check_fixture(
        "camera/params.json",
        json!({"limits": limits(), "cases": cases}),
    );
}

// ── Frame queue and watchdog ───────────────────────────────────────────────────

fn queue_state(q: &FrameQueue) -> Value {
    let c = q.counters();
    json!({"len": q.len(), "pushed": c.pushed, "delivered": c.delivered, "dropped_oldest": c.dropped_oldest})
}

/// Steps: `["push", byte]`, `["pop"]`, `["clear"]`.
fn queue_case(name: &str, capacity: usize, steps: &[(&str, u8)]) -> Value {
    let mut q = FrameQueue::new(capacity);
    let mut out = Vec::new();
    for &(op, byte) in steps {
        let result = match op {
            "push" => {
                q.push(Frame::new(vec![byte]));
                Value::Null
            }
            "pop" => q.pop().map_or(Value::Null, |f| json!(f.bytes()[0])),
            "clear" => {
                q.clear();
                Value::Null
            }
            _ => unreachable!(),
        };
        let mut step = json!({"op": op, "result": result, "after": queue_state(&q)});
        if op == "push" {
            step["byte"] = json!(byte);
        }
        out.push(step);
    }
    json!({"name": name, "capacity": capacity, "steps": out})
}

fn refused_name(e: FrameRefused) -> &'static str {
    match e {
        FrameRefused::Empty => "empty",
        FrameRefused::TooLarge => "too_large",
        FrameRefused::TooFast => "too_fast",
    }
}

fn dog_state(w: &Watchdog) -> Value {
    json!({
        "misbehaving": w.is_misbehaving(),
        "refused_empty": w.refused_empty,
        "refused_large": w.refused_large,
        "refused_fast": w.refused_fast,
    })
}

enum DogStep {
    /// `count` frames of `len` bytes, all at `now`.
    Admit {
        len: usize,
        now: u64,
        count: u32,
    },
    Stalled {
        now: u64,
    },
}

fn dog_case(name: &str, fps: u32, cfg: WatchdogConfig, start: u64, steps: &[DogStep]) -> Value {
    let p = StreamParams::new("h264", 1280, 720, fps, 4000).unwrap();
    let mut w = Watchdog::new(cfg, &p, Millis(start));
    let mut out = Vec::new();
    for s in steps {
        let step = match *s {
            DogStep::Admit { len, now, count } => {
                let results: Vec<Value> = (0..count)
                    .map(|_| match w.admit(len, Millis(now)) {
                        Ok(()) => json!("ok"),
                        Err(e) => json!(refused_name(e)),
                    })
                    .collect();
                json!({"op": "admit", "len": len, "now": now, "results": results, "after": dog_state(&w)})
            }
            DogStep::Stalled { now } => {
                json!({"op": "stalled", "now": now, "result": w.is_stalled(Millis(now)), "after": dog_state(&w)})
            }
        };
        out.push(step);
    }
    json!({
        "name": name,
        "fps": fps,
        "start": start,
        "config": {"stall_ms": cfg.stall_ms, "max_frame_bytes": cfg.max_frame_bytes, "max_bad_in_row": cfg.max_bad_in_row},
        "steps": out,
    })
}

#[test]
fn camera_frames_fixtures() {
    let queues = vec![
        queue_case(
            "drops_oldest",
            2,
            &[
                ("push", 1),
                ("push", 2),
                ("push", 3),
                ("pop", 0),
                ("pop", 0),
                ("pop", 0),
            ],
        ),
        queue_case(
            "capacity_zero_is_one",
            0,
            &[
                ("push", 1),
                ("push", 2),
                ("push", 3),
                ("pop", 0),
                ("pop", 0),
            ],
        ),
        queue_case(
            "clear_keeps_counters",
            8,
            &[
                ("push", 1),
                ("push", 2),
                ("clear", 0),
                ("pop", 0),
                ("push", 3),
                ("pop", 0),
            ],
        ),
        queue_case(
            "session_sized_queue",
            8,
            &(1..=11)
                .map(|b| ("push", b))
                .chain([("pop", 0)])
                .collect::<Vec<_>>(),
        ),
    ];
    let d = WatchdogConfig::default();
    let max = d.max_frame_bytes;
    use DogStep::*;
    let dogs = vec![
        dog_case(
            "empty_and_oversized",
            30,
            d,
            0,
            &[
                Admit {
                    len: 0,
                    now: 1,
                    count: 1,
                },
                Admit {
                    len: max + 1,
                    now: 2,
                    count: 1,
                },
                Admit {
                    len: max,
                    now: 3,
                    count: 1,
                },
                Admit {
                    len: 1,
                    now: 4,
                    count: 1,
                },
            ],
        ),
        dog_case(
            "rate_is_twice_fps_per_fixed_window",
            5,
            d,
            0,
            &[
                Admit {
                    len: 10,
                    now: 0,
                    count: 10,
                },
                Admit {
                    len: 10,
                    now: 999,
                    count: 1,
                },
                Admit {
                    len: 10,
                    now: 1_000,
                    count: 11,
                },
                Admit {
                    len: 10,
                    now: 1_500,
                    count: 1,
                },
                Admit {
                    len: 10,
                    now: 2_000,
                    count: 1,
                },
            ],
        ),
        dog_case(
            "refused_frames_do_not_use_the_window",
            1,
            d,
            0,
            &[
                Admit {
                    len: 0,
                    now: 0,
                    count: 5,
                },
                Admit {
                    len: max + 1,
                    now: 0,
                    count: 5,
                },
                Admit {
                    len: 10,
                    now: 0,
                    count: 3,
                },
            ],
        ),
        dog_case(
            "max_fps_window",
            60,
            d,
            0,
            &[Admit {
                len: 10,
                now: 0,
                count: 121,
            }],
        ),
        dog_case(
            "stall_limit",
            30,
            d,
            0,
            &[
                Stalled { now: 2_999 },
                Stalled { now: 3_000 },
                Admit {
                    len: 10,
                    now: 2_000,
                    count: 1,
                },
                Stalled { now: 4_999 },
                Stalled { now: 5_000 },
                Stalled { now: 0 },
            ],
        ),
        dog_case(
            "a_refused_frame_does_not_reset_the_stall",
            30,
            d,
            0,
            &[
                Admit {
                    len: 0,
                    now: 2_500,
                    count: 1,
                },
                Stalled { now: 3_000 },
            ],
        ),
        dog_case(
            "a_too_fast_frame_does_not_reset_the_stall",
            1,
            d,
            0,
            &[
                Admit {
                    len: 10,
                    now: 0,
                    count: 2,
                },
                Admit {
                    len: 10,
                    now: 900,
                    count: 1,
                },
                Stalled { now: 3_000 },
            ],
        ),
        dog_case(
            "clock_going_back_is_not_a_new_window",
            1,
            d,
            5_000,
            &[
                Admit {
                    len: 10,
                    now: 5_000,
                    count: 2,
                },
                Admit {
                    len: 10,
                    now: 1_000,
                    count: 1,
                },
                Stalled { now: 1_000 },
            ],
        ),
        dog_case(
            "a_run_of_bad_frames",
            30,
            d,
            0,
            &[
                Admit {
                    len: 0,
                    now: 1,
                    count: 29,
                },
                Admit {
                    len: 10,
                    now: 2,
                    count: 1,
                },
                Admit {
                    len: 0,
                    now: 3,
                    count: 29,
                },
                Admit {
                    len: 0,
                    now: 3,
                    count: 1,
                },
                Admit {
                    len: 10,
                    now: 4,
                    count: 1,
                },
            ],
        ),
        dog_case(
            "small_config",
            2,
            WatchdogConfig {
                stall_ms: 100,
                max_frame_bytes: 8,
                max_bad_in_row: 2,
            },
            0,
            &[
                Admit {
                    len: 8,
                    now: 0,
                    count: 1,
                },
                Admit {
                    len: 9,
                    now: 1,
                    count: 1,
                },
                Admit {
                    len: 8,
                    now: 2,
                    count: 4,
                },
                Stalled { now: 99 },
                Stalled { now: 100 },
            ],
        ),
    ];
    check_fixture(
        "camera/frames.json",
        json!({
            "watchdog_default": {"stall_ms": d.stall_ms, "max_frame_bytes": d.max_frame_bytes, "max_bad_in_row": d.max_bad_in_row},
            "queues": queues,
            "watchdogs": dogs,
            "cases": [],
        }),
    );
}

// ── Session ────────────────────────────────────────────────────────────────────

const A: &str = "openplay-0123456789abcdef0123456789abcdef";
const B: &str = "openplay-fedcba9876543210fedcba9876543210";
const CHOSEN: &str = "/dev/video2";

#[derive(Clone, Copy)]
enum Device {
    Ok,
    NoneChosen,
    NotChosen,
    NotLoopback,
    FailWrites,
}

impl Device {
    fn name(self) -> &'static str {
        match self {
            Device::Ok => "ok",
            Device::NoneChosen => "none_chosen",
            Device::NotChosen => "not_chosen",
            Device::NotLoopback => "not_loopback",
            Device::FailWrites => "fail_writes",
        }
    }
    fn build(self) -> (FakeCamera, DevicePolicy) {
        let chosen = DevicePath::parse(CHOSEN).unwrap();
        let other = DevicePath::parse("/dev/video0").unwrap();
        match self {
            Device::Ok => (
                FakeCamera::new(chosen.clone(), true),
                DevicePolicy::chosen(chosen),
            ),
            Device::NoneChosen => (FakeCamera::new(chosen, true), DevicePolicy::none()),
            Device::NotChosen => (FakeCamera::new(other, true), DevicePolicy::chosen(chosen)),
            Device::NotLoopback => (
                FakeCamera::new(chosen.clone(), false),
                DevicePolicy::chosen(chosen),
            ),
            Device::FailWrites => {
                let mut c = FakeCamera::new(chosen.clone(), true);
                c.fail_writes();
                (c, DevicePolicy::chosen(chosen))
            }
        }
    }
}

fn device_error_name(e: &DeviceError) -> &'static str {
    match e {
        DeviceError::BadPath => "bad_path",
        DeviceError::NoneChosen => "none_chosen",
        DeviceError::NotChosen => "not_chosen",
        DeviceError::NotLoopback => "not_loopback",
        DeviceError::AlreadyOpen => "already_open",
        DeviceError::Io => "io",
    }
}

fn reason_name(r: StopReason) -> &'static str {
    match r {
        StopReason::Denied => "denied",
        StopReason::Stopped => "stopped",
        StopReason::SessionEnded => "session_ended",
        StopReason::Revoked => "revoked",
        StopReason::Stalled => "stalled",
        StopReason::Misbehaving => "misbehaving",
        StopReason::DeviceFailed => "device_failed",
    }
}

fn state_name(s: CameraState) -> String {
    match s {
        CameraState::Idle => "idle".into(),
        CameraState::Asked => "asked".into(),
        CameraState::Allowed => "allowed".into(),
        CameraState::Streaming => "streaming".into(),
        CameraState::Stopped(r) => format!("stopped:{}", reason_name(r)),
    }
}

enum Step {
    /// `ask(device, name, params)`; `params` are 1280x720 30 fps 4000 kbit/s.
    Ask(&'static str, &'static str),
    /// Answer the prompt that step `n` opened (an `Ask` or an `OtherPrompt`).
    Decide(usize, bool),
    /// `start(device, params, now)`, `params` as for `Ask`.
    Start(&'static str, u64),
    /// A frame of `len` bytes from `device` at `now`, `count` times.
    Frame(&'static str, usize, u64, u32),
    Pump,
    Tick(u64),
    Stop(&'static str),
    EndSession(&'static str),
    /// The grant is taken away underneath (`Abilities::stop`).
    Revoke(&'static str),
    /// Another ability's prompt opened by `device` (Clipboard, session).
    OtherPrompt(&'static str),
    /// A Camera grant made outside `CameraLink` (asked and allowed directly).
    LeftoverGrant(&'static str),
}

struct Rig {
    ab: Abilities,
    link: CameraLink<FakeCamera>,
    prompts: Vec<Option<PromptId>>,
}

fn ask_error(e: &AskError) -> String {
    match e {
        AskError::Busy => "busy".into(),
        AskError::Params(p) => format!("params:{}", param_error_name(*p)),
        AskError::Request(RequestError::Invalid(m)) => format!("invalid:{m}"),
        AskError::Request(r) => format!("request:{r:?}"),
    }
}

fn frame_error(e: &FrameError) -> String {
    match e {
        FrameError::NotStreaming => "not_streaming".into(),
        FrameError::NotOwner => "not_owner".into(),
        FrameError::Refused(r) => format!("refused:{}", refused_name(*r)),
        FrameError::Ended(r) => format!("ended:{}", reason_name(*r)),
    }
}

fn session_state(r: &Rig) -> Value {
    let cam = r.link.camera();
    let q = r.link.queue().counters();
    json!({
        "state": state_name(r.link.state()),
        "indicator": match r.link.indicator() {
            Indicator::Off => Value::Null,
            Indicator::On { text } => json!(text),
        },
        "granted": [r.ab.is_granted(A, Ability::Camera), r.ab.is_granted(B, Ability::Camera)],
        "prompt": r.ab.prompt().map(|p| json!({"device": p.device_id(), "ability": p.ability()})),
        "camera": {"open": cam.is_open(), "opens": cam.opens, "closes": cam.closes, "frames_written": cam.frames_written},
        "queue": {"len": r.link.queue().len(), "pushed": q.pushed, "delivered": q.delivered, "dropped_oldest": q.dropped_oldest},
    })
}

fn name_of(device: &str) -> &'static str {
    if device == A {
        "Phone A"
    } else {
        "Phone B"
    }
}

fn session_case(name: &str, device: Device, steps: Vec<Step>) -> Value {
    let (cam, policy) = device.build();
    let mut r = Rig {
        ab: Abilities::new(PairedStore::new(PathBuf::from(
            "/nonexistent/openplay-camera-fixtures.json",
        ))),
        link: CameraLink::new(cam, policy, WatchdogConfig::default()),
        prompts: Vec::new(),
    };
    let params = StreamParams::new("h264", 1280, 720, 30, 4000).unwrap();
    let mut out = Vec::new();
    for s in steps {
        let mut prompt = None;
        let (op, result) = match s {
            Step::Ask(dev, display) => {
                let res = r.link.ask(&mut r.ab, dev, display);
                prompt = res.as_ref().ok().copied();
                (
                    json!({"op": "ask", "device": dev, "name": display}),
                    res.map_or_else(|e| json!(ask_error(&e)), |_| json!("ok")),
                )
            }
            Step::Decide(n, allow) => {
                let id = r.prompts[n].expect("the step named opened no prompt");
                let res = match r.link.decide(&mut r.ab, id, allow) {
                    DecideResult::Stale => "stale",
                    DecideResult::Allowed => "allowed",
                    DecideResult::Denied => "denied",
                };
                (
                    json!({"op": "decide", "step": n, "allow": allow}),
                    json!(res),
                )
            }
            Step::Start(dev, now) => {
                let res = match r.link.start(&mut r.ab, dev, params, Millis(now)) {
                    Ok(()) => "ok".to_string(),
                    Err(StartError::NotAllowed) => "not_allowed".to_string(),
                    Err(StartError::Device(e)) => format!("device:{}", device_error_name(&e)),
                };
                (
                    json!({"op": "start", "device": dev, "now": now}),
                    json!(res),
                )
            }
            Step::Frame(dev, len, now, count) => {
                let results: Vec<Value> = (0..count)
                    .map(|_| {
                        match r.link.on_frame(
                            &mut r.ab,
                            dev,
                            Frame::new(vec![0x65; len]),
                            Millis(now),
                        ) {
                            Ok(()) => json!("ok"),
                            Err(e) => json!(frame_error(&e)),
                        }
                    })
                    .collect();
                (
                    json!({"op": "frame", "device": dev, "len": len, "now": now, "count": count}),
                    json!(results),
                )
            }
            Step::Pump => (json!({"op": "pump"}), json!(r.link.pump(&mut r.ab))),
            Step::Tick(now) => (
                json!({"op": "tick", "now": now}),
                json!(r.link.tick(&mut r.ab, Millis(now))),
            ),
            Step::Stop(dev) => (
                json!({"op": "stop", "device": dev}),
                json!(r.link.stop(&mut r.ab, dev)),
            ),
            Step::EndSession(dev) => (
                json!({"op": "end_session", "device": dev}),
                json!(r.link.end_session(&mut r.ab, dev)),
            ),
            Step::Revoke(dev) => (
                json!({"op": "revoke", "device": dev}),
                json!(r.ab.stop(dev, Ability::Camera)),
            ),
            Step::OtherPrompt(dev) => {
                let res =
                    r.ab.request(dev, name_of(dev), Ability::Clipboard, Scope::Session);
                prompt = res.as_ref().ok().map(|p| p.id());
                (
                    json!({"op": "other_prompt", "device": dev}),
                    json!(if res.is_ok() { "ok" } else { "refused" }),
                )
            }
            Step::LeftoverGrant(dev) => {
                let id =
                    r.ab.request(dev, name_of(dev), Ability::Camera, Scope::Session)
                        .map(|p| p.id());
                let granted =
                    id.is_ok_and(|id| matches!(r.ab.decide(id, true), Outcome::Granted(_)));
                (
                    json!({"op": "leftover_grant", "device": dev}),
                    json!(granted),
                )
            }
        };
        r.prompts.push(prompt);
        let mut step = op;
        step["result"] = result;
        step["after"] = session_state(&r);
        out.push(step);
    }
    json!({"name": name, "device": device.name(), "steps": out})
}

#[test]
fn camera_session_fixtures() {
    use Step::*;
    let streaming = || vec![Ask(A, "Phone A"), Decide(0, true), Start(A, 0)];
    let with = |mut v: Vec<Step>, more: Vec<Step>| {
        v.extend(more);
        v
    };
    let cases = vec![
        session_case(
            "no_frame_before_allow",
            Device::Ok,
            vec![
                Frame(A, 5, 0, 1),
                Ask(A, "Phone A"),
                Frame(A, 5, 1, 1),
                Start(A, 1),
                Pump,
                Tick(u64::MAX >> 1),
            ],
        ),
        session_case(
            "allowed_but_not_started",
            Device::Ok,
            vec![
                Ask(A, "Phone A"),
                Decide(0, true),
                Frame(A, 5, 0, 1),
                Decide(0, false),
                Tick(10_000),
            ],
        ),
        session_case(
            "full_path",
            Device::Ok,
            with(
                streaming(),
                vec![Frame(A, 5, 10, 2), Pump, Pump, Stop(A), Frame(A, 5, 30, 1)],
            ),
        ),
        session_case(
            "deny",
            Device::Ok,
            vec![Ask(A, "Phone A"), Decide(0, false), Start(A, 0)],
        ),
        session_case(
            "no_timeout_accepts",
            Device::Ok,
            vec![
                Ask(A, "Phone A"),
                Tick(1_000_000_000),
                Start(A, 1_000_000_000),
            ],
        ),
        session_case(
            "second_phone_busy",
            Device::Ok,
            with(
                streaming(),
                vec![
                    Ask(B, "Phone B"),
                    Frame(B, 5, 5, 1),
                    Stop(B),
                    EndSession(B),
                    Revoke(B),
                    Frame(A, 5, 6, 1),
                ],
            ),
        ),
        session_case(
            "busy_while_asked",
            Device::Ok,
            vec![
                Ask(A, "Phone A"),
                Ask(B, "Phone B"),
                EndSession(B),
                Decide(0, true),
            ],
        ),
        session_case(
            "another_prompt_open",
            Device::Ok,
            vec![
                OtherPrompt(B),
                Ask(A, "Phone A"),
                Decide(0, true),
                Ask(A, "Phone A"),
            ],
        ),
        session_case(
            "bad_name",
            Device::Ok,
            vec![Ask(A, "Bad\u{202e}Name"), Ask(A, ""), Ask(A, "Phone A")],
        ),
        session_case(
            "stop_then_fresh_ask",
            Device::Ok,
            with(
                streaming(),
                vec![
                    Stop(A),
                    Stop(A),
                    Ask(B, "Phone B"),
                    Decide(5, true),
                    Start(A, 100),
                ],
            ),
        ),
        session_case(
            "owner_leaves_while_asked",
            Device::Ok,
            vec![Ask(A, "Phone A"), EndSession(A), Decide(0, true)],
        ),
        session_case(
            "owner_leaves_while_allowed",
            Device::Ok,
            vec![
                Ask(A, "Phone A"),
                Decide(0, true),
                EndSession(A),
                Start(A, 0),
            ],
        ),
        session_case(
            "revoked_while_allowed",
            Device::Ok,
            vec![Ask(A, "Phone A"), Decide(0, true), Revoke(A), Start(A, 0)],
        ),
        session_case(
            "another_phone_cannot_start",
            Device::Ok,
            vec![Ask(A, "Phone A"), Decide(0, true), Start(B, 0), Start(A, 1)],
        ),
        session_case(
            "revoked_elsewhere_then_pump_and_tick",
            Device::Ok,
            with(
                streaming(),
                vec![Frame(A, 5, 10, 2), Revoke(A), Pump, Tick(20)],
            ),
        ),
        session_case(
            "revoked_while_streaming",
            Device::Ok,
            with(
                streaming(),
                vec![Frame(A, 5, 1, 1), Revoke(A), Frame(A, 5, 2, 1), Pump],
            ),
        ),
        session_case(
            "stall",
            Device::Ok,
            with(
                streaming(),
                vec![Frame(A, 5, 1_000, 1), Tick(3_999), Tick(4_000), Tick(5_000)],
            ),
        ),
        session_case(
            "bad_frames_end_it",
            Device::Ok,
            with(
                streaming(),
                vec![
                    Frame(A, 0, 1, 1),
                    Frame(A, 0, 2, 28),
                    Frame(A, 5, 3, 1),
                    Frame(A, 0, 4, 30),
                    Frame(A, 0, 5, 1),
                ],
            ),
        ),
        session_case(
            "too_fast_frames",
            Device::Ok,
            with(
                streaming(),
                vec![Frame(A, 5, 10, 62), Frame(A, 5, 1_010, 1)],
            ),
        ),
        session_case(
            "oversized_frame",
            Device::Ok,
            with(
                streaming(),
                vec![
                    Frame(A, 4 * 1024 * 1024 + 1, 10, 1),
                    Frame(A, 4 * 1024 * 1024, 11, 1),
                    Pump,
                ],
            ),
        ),
        session_case(
            "full_queue_drops_oldest",
            Device::Ok,
            with(
                streaming(),
                (0..11u64)
                    .map(|i| Frame(A, 5, i * 100, 1))
                    .chain([Pump])
                    .collect(),
            ),
        ),
        session_case(
            "leftover_grant_does_not_skip_allow",
            Device::Ok,
            vec![
                LeftoverGrant(A),
                Ask(A, "Phone A"),
                Start(A, 0),
                Decide(1, true),
                Start(A, 0),
            ],
        ),
        session_case("device_none_chosen", Device::NoneChosen, streaming()),
        session_case("device_not_chosen", Device::NotChosen, streaming()),
        session_case("device_not_loopback", Device::NotLoopback, streaming()),
        session_case(
            "device_write_fails",
            Device::FailWrites,
            with(
                streaming(),
                vec![Frame(A, 5, 1, 2), Pump, Frame(A, 5, 2, 1)],
            ),
        ),
    ];
    check_fixture(
        "camera/session.json",
        json!({"params": {"codec": "h264", "width": 1280, "height": 720, "fps": 30, "bitrate_kbps": 4000}, "cases": cases}),
    );
}

// ── The `camera` channel's bytes (fixtures/camera/wire.json) ───────────────────

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// `length` bytes of the test pattern: byte `i` is `i % 251`.
fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}

/// SHA-256 of messages, each preceded by its length as a `u32`, in hex.
fn digest(messages: &[Vec<u8>]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for m in messages {
        h.update((m.len() as u32).to_be_bytes());
        h.update(m);
    }
    hex(&h.finalize())
}

fn stop_code_name(c: openplay_abilities::camera_link::StopCode) -> &'static str {
    use openplay_abilities::camera_link::StopCode as C;
    match c {
        C::Other => "other",
        C::Stopped => "stopped",
        C::Revoked => "revoked",
        C::Stalled => "stalled",
        C::Misbehaving => "misbehaving",
        C::DeviceFailed => "device_failed",
        C::BadParams => "bad_params",
        C::NotAllowed => "not_allowed",
    }
}

const STOP_CODES: [openplay_abilities::camera_link::StopCode; 8] = {
    use openplay_abilities::camera_link::StopCode as C;
    [
        C::Other,
        C::Stopped,
        C::Revoked,
        C::Stalled,
        C::Misbehaving,
        C::DeviceFailed,
        C::BadParams,
        C::NotAllowed,
    ]
};

fn camera_wire_error(e: openplay_abilities::camera_link::CameraWireError) -> &'static str {
    use openplay_abilities::camera_link::CameraWireError as E;
    match e {
        E::Empty => "empty",
        E::TooLarge => "too_large",
        E::UnknownKind => "unknown_kind",
        E::WrongSide => "wrong_side",
        E::BadLength => "bad_length",
        E::BadVersion => "bad_version",
        E::BadFrameLength => "bad_frame_length",
        E::DataWithoutFrame => "data_without_frame",
        E::InsideFrame => "inside_frame",
        E::Overrun => "overrun",
        E::FrameBeforeStart => "frame_before_start",
    }
}

/// What the computer's reader made of one message.
fn from_phone_json(
    r: Result<
        openplay_abilities::camera_link::FromPhone,
        openplay_abilities::camera_link::CameraWireError,
    >,
) -> Value {
    use openplay_abilities::camera_link::FromPhone as P;
    match r {
        Ok(P::Nothing) => json!("nothing"),
        Ok(P::Start(s)) => json!({
            "start": {"codec": s.codec, "width": s.width, "height": s.height, "fps": s.fps, "bitrate_kbps": s.bitrate_kbps},
            "params": match s.params() { Ok(_) => "ok".to_string(), Err(e) => param_error_name(e).to_string() },
        }),
        Ok(P::Frame(f)) => {
            json!({"frame": {"length": f.len(), "sha256": digest(&[f.bytes().to_vec()])}})
        }
        Ok(P::Stop(c)) => json!({"stop": stop_code_name(c)}),
        Err(e) => json!({"error": camera_wire_error(e)}),
    }
}

#[test]
fn camera_wire_fixtures() {
    use openplay_abilities::camera_link::{
        encode_frame, encode_start, encode_started, encode_stop, read_from_computer, CameraReader,
        FromComputer, CAMERA_CHANNEL_LABEL, MAX_CAMERA_MESSAGE_BYTES,
    };
    let max = WatchdogConfig::default().max_frame_bytes;
    let data = MAX_CAMERA_MESSAGE_BYTES - 1;

    let mut start = Vec::new();
    for (w, h, f, b) in [
        (1280, 720, 30, 4000),
        (MIN_WIDTH, MIN_HEIGHT, MIN_FPS, MIN_BITRATE_KBPS),
        (MAX_WIDTH, MAX_HEIGHT, MAX_FPS, MAX_BITRATE_KBPS),
        (1920, 1080, 60, 12_345),
    ] {
        let p = StreamParams::new("h264", w, h, f, b).unwrap();
        start.push(json!({
            "params": {"codec": "h264", "width": w, "height": h, "fps": f, "bitrate_kbps": b},
            "wire": hex(&encode_start(&p)),
        }));
    }
    let stop: Vec<Value> = STOP_CODES
        .iter()
        .map(|&c| json!({"code": stop_code_name(c), "wire": hex(&encode_stop(c))}))
        .collect();
    let mut frames = Vec::new();
    for length in [
        0,
        1,
        5,
        data,
        data + 1,
        2 * data,
        3 * data + 7,
        max,
        max + 1,
    ] {
        let messages = encode_frame(&Frame::new(pattern(length)), max);
        let mut case = json!({"length": length, "count": messages.len()});
        if length <= 64 {
            case["wire"] = json!(messages.iter().map(|m| hex(m)).collect::<Vec<_>>());
        } else {
            case["lengths_head"] = json!(messages.iter().take(3).map(Vec::len).collect::<Vec<_>>());
            case["last_length"] = json!(messages.last().map_or(0, Vec::len));
            case["sha256"] = json!(digest(&messages));
        }
        frames.push(case);
    }

    // Scripts on one computer-side reader. A step is hex, or
    // {"frame_data_of": n}: the data messages of an n-byte pattern frame.
    let s = hex(&encode_start(
        &StreamParams::new("h264", 1280, 720, 30, 4000).unwrap(),
    ));
    let scripts: Vec<(&str, Vec<Value>)> = vec![
        (
            "start_then_frames_then_stop",
            vec![
                json!(s),
                json!("0400000005"),
                json!("050102030405"),
                json!("0400004001"),
                json!({"frame_data_of": 16385}),
                json!("0301"),
            ],
        ),
        (
            "every_start_field",
            vec![
                json!("010101 0f00 0870 3c 0000c350"),
                json!("010102 0500 02d0 1e 00000fa0"),
                json!("010101 0501 02d0 1e 00000fa0"),
                json!("010101 0500 02d0 00 00000fa0"),
                json!("010101 0500 02d0 3d 00000fa0"),
                json!("010101 0500 02d0 1e 00000063"),
                json!("010101 0500 02d0 1e ffffffff"),
                json!("010101 ffff ffff ff ffffffff"),
                json!("010101 0000 0000 00 00000000"),
            ],
        ),
        (
            "stop_codes",
            (0..=8)
                .chain([255])
                .map(|b: u8| json!(format!("03{b:02x}")))
                .collect(),
        ),
        ("bad_messages_alone_1", vec![json!("")]),
        ("bad_messages_alone_2", vec![json!("09")]),
        ("bad_messages_alone_3", vec![json!("02")]),
        (
            "bad_messages_alone_4",
            vec![json!("010101 0500 02d0 1e 00000f")],
        ),
        (
            "bad_messages_alone_5",
            vec![json!("010201 0500 02d0 1e 00000fa0")],
        ),
        ("bad_messages_alone_6", vec![json!("03")]),
        ("bad_messages_alone_7", vec![json!("030101")]),
        (
            "bad_messages_alone_8",
            vec![json!(s.clone()), json!("0400000000")],
        ),
        (
            "bad_messages_alone_9",
            vec![json!(s.clone()), json!("0400400001")],
        ),
        (
            "bad_messages_alone_10",
            vec![json!(s.clone()), json!("04ffffffff")],
        ),
        (
            "bad_messages_alone_11",
            vec![json!(s.clone()), json!("04000001")],
        ),
        ("bad_messages_alone_12", vec![json!("0501")]),
        (
            "too_large_message",
            vec![json!({"repeat": "05", "length": MAX_CAMERA_MESSAGE_BYTES + 1})],
        ),
        (
            "largest_frame_accepted",
            vec![
                json!(s.clone()),
                json!("0400400000"),
                json!({"frame_data_of": max}),
            ],
        ),
        (
            "overrun",
            vec![
                json!(s.clone()),
                json!("0400000002"),
                json!("05010203"),
                json!("0501"),
            ],
        ),
        (
            "empty_data_inside_frame",
            vec![
                json!(s.clone()),
                json!("0400000002"),
                json!("05"),
                json!("0501"),
            ],
        ),
        (
            "frame_inside_frame",
            vec![
                json!(s.clone()),
                json!("0400000002"),
                json!("0400000002"),
                json!("0501"),
            ],
        ),
        (
            "stop_inside_frame",
            vec![json!(s.clone()), json!("0400000002"), json!("0301")],
        ),
        (
            "start_inside_frame",
            vec![json!(s.clone()), json!("0400000002"), json!(s)],
        ),
        (
            "error_then_more",
            vec![
                json!(s.clone()),
                json!("0501"),
                json!("0400000001"),
                json!("05aa"),
            ],
        ),
        (
            "frame_before_start",
            vec![
                json!("0400000001"),
                json!("0501"),
                json!(s.clone()),
                json!("0400000001"),
                json!("0501"),
            ],
        ),
    ];
    let mut phone = Vec::new();
    for (name, steps) in scripts {
        let mut reader = CameraReader::new(max);
        let mut out = Vec::new();
        for step in steps {
            let messages: Vec<Vec<u8>> = if let Some(n) = step.get("frame_data_of") {
                let n = n.as_u64().unwrap() as usize;
                encode_frame(&Frame::new(pattern(n)), max).split_off(1)
            } else if let Some(r) = step.get("repeat") {
                let byte = unhex(r.as_str().unwrap())[0];
                vec![vec![byte; step["length"].as_u64().unwrap() as usize]]
            } else {
                vec![unhex(&step.as_str().unwrap().replace(' ', ""))]
            };
            let step = if step.is_string() {
                json!(step.as_str().unwrap().replace(' ', ""))
            } else {
                step
            };
            let results: Vec<Value> = messages
                .iter()
                .map(|m| from_phone_json(reader.read(m)))
                .collect();
            // A frame's data messages: every result but the last is "nothing".
            let result = results.last().cloned().unwrap_or(Value::Null);
            assert!(results[..results.len() - 1].iter().all(|r| r == "nothing"));
            out.push(json!({"step": step, "result": result}));
        }
        phone.push(json!({"name": name, "max_frame_bytes": max, "steps": out}));
    }

    let mut computer = Vec::new();
    for text in [
        "02",
        "0301",
        "0300",
        "03ff",
        "",
        "0200",
        "03",
        "030101",
        "01",
        "0400000001",
        "0501",
        "09",
    ] {
        let result = match read_from_computer(&unhex(text)) {
            Ok(FromComputer::Started) => json!("started"),
            Ok(FromComputer::Stop(c)) => json!({"stop": stop_code_name(c)}),
            Err(e) => json!({"error": camera_wire_error(e)}),
        };
        computer.push(json!({"wire": text, "result": result}));
    }

    check_fixture(
        "camera/wire.json",
        json!({
            "label": CAMERA_CHANNEL_LABEL,
            "max_message_bytes": MAX_CAMERA_MESSAGE_BYTES,
            "max_frame_bytes": max,
            "started": hex(&encode_started()),
            "start": start,
            "stop": stop,
            "frames": frames,
            "from_phone": phone,
            "from_computer": computer,
        }),
    );
}
