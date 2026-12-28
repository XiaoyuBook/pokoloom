#![forbid(unsafe_code)]

use input_port::{
    Frame,
    cli::{FAILED, Interrupt, UNCONFIRMED, USAGE},
    easycon::sim::{
        Injection as EasyInjection, Observed as EasyObserved, Report as EasyReport, SimEasyCon,
    },
    policy::{Button, Limits, Route},
    port::{Clock, CloseReason, Closed, ConnectError, ConnectOptions, DeviceKind, InputPort},
    serial::SerialTransport,
    session::{Fault as InputFault, StopResult},
    sim::{Injection, SimLink, SimSerialTransport},
};
use pokoloom_record::{
    CommandSource, SessionConfig, assert_sanitized, export_action, export_window, run_session,
};
use serde_json::Value;
use std::{
    fs,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use video_hub::{
    BoundedRecorder, CaptureSource, RecordingLimits, RecordingManifest, SessionStatus,
    recording::read_manifest,
    synthetic::{Fault as VideoFault, SyntheticSource},
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_out(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_record_sess_{name}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn controller_limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_millis(5_000),
        max_axis: 100,
        max_nudge: 10_000,
        mouse_gain: 240,
    }
}

fn mouse_limits() -> Limits {
    Limits {
        place_button: Button::R,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_millis(5_000),
        max_axis: 100,
        max_nudge: 10_000,
        mouse_gain: 240,
    }
}

fn base_config(out: PathBuf, route: Route, limits: Limits) -> SessionConfig {
    SessionConfig {
        out,
        route,
        limits,
        device: DeviceKind::TwinJoy,
        real_device: false,
        video_backend: "synthetic",
        requested_video: Some((32, 24, 60)),
        commit: "testcommit".into(),
        interactive: false,
        first_frame_timeout: Duration::from_secs(2),
        slow_disk_drop_threshold: 30,
        finalize_timeout: Duration::from_secs(2),
        recording_limits: RecordingLimits::default(),
    }
}

#[test]
fn zero_slow_disk_threshold_is_rejected_before_side_effects() {
    let out = temp_out("zero_drop_threshold");
    let mut config = base_config(out, Route::Mouse, mouse_limits());
    config.slow_disk_drop_threshold = 0;
    let code = pokoloom_record::run_session(
        config,
        |_| panic!("video opener must not run"),
        || panic!("input connector must not run"),
        |_, _, _| panic!("recorder opener must not run"),
        CommandSource::Commands(Vec::new()),
        Interrupt::default(),
    );
    assert_eq!(code, input_port::cli::USAGE);
}

#[test]
fn sensitive_config_is_rejected_before_recorder_creation() {
    let cases = [
        ("private_ip", "192.168.1.10", "synthetic"),
        ("credential", "token=secret", "synthetic"),
        ("serial", "cu.usbmodem123", "synthetic"),
        ("video_backend", "safe", "rtsp://192.168.1.10/cam"),
    ];
    for (name, commit, video_backend) in cases {
        let out = temp_out(name);
        let mut config = base_config(out.clone(), Route::Mouse, mouse_limits());
        config.commit = commit.into();
        config.video_backend = video_backend;
        let called = Arc::new(AtomicBool::new(false));
        let video_called = Arc::clone(&called);
        let code = run_session(
            config,
            move |_| {
                video_called.store(true, Ordering::Release);
                panic!("video opener must not run")
            },
            || panic!("input connector must not run"),
            |_, _, _| panic!("recorder opener must not run"),
            CommandSource::Commands(Vec::new()),
            Interrupt::default(),
        );
        assert_eq!(code, USAGE, "{name}");
        assert!(!called.load(Ordering::Acquire), "{name}");
        assert!(!out.exists(), "{name}");
    }
    let out = temp_out("newline");
    let mut config = base_config(out.clone(), Route::Mouse, mouse_limits());
    config.commit = format!("abc{}injected", char::from(10));
    let code = run_session(
        config,
        |_| panic!("video opener must not run"),
        || panic!("input connector must not run"),
        |_, _, _| panic!("recorder opener must not run"),
        CommandSource::Commands(Vec::new()),
        Interrupt::default(),
    );
    assert_eq!(code, USAGE);
    assert!(!out.exists());
}

fn open_sim_video(fault: VideoFault) -> impl FnOnce(u64) -> Result<Box<dyn CaptureSource>, String> {
    move |generation| {
        SyntheticSource::color_bars("synthetic", generation, 32, 24, 60, fault)
            .map(|source| Box::new(source) as Box<dyn CaptureSource>)
            .map_err(|e| e.to_string())
    }
}

fn connect_sim_link(
    link: SimLink,
    route: Route,
    limits: Limits,
) -> impl FnOnce() -> Result<InputPort, ConnectError> {
    move || {
        InputPort::connect_with(
            ConnectOptions {
                device: DeviceKind::TwinJoy,
                port: "sim".into(),
                route,
                limits,
            },
            link.transport(),
            link,
        )
    }
}

fn open_default_recorder(
    dir: &Path,
    manifest: RecordingManifest,
    limits: RecordingLimits,
) -> Result<BoundedRecorder, video_hub::RecordingError> {
    BoundedRecorder::open_dir(dir, manifest, limits, None)
}

fn read_events(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("events.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect()
}

/// Verifies that every event written by `session.rs` passes the export schema
/// whitelist without stripping or dropping fields (`EVENTS_TRUNCATED: false`).
fn assert_export_preserves_all_events(dir: &Path, label: &str) {
    let events = read_events(dir);
    assert!(!events.is_empty(), "{label}: expected recorded events");
    let min_at = events
        .iter()
        .filter_map(|e| e["at_ms"].as_u64())
        .min()
        .unwrap_or(0);
    let max_at = events
        .iter()
        .filter_map(|e| e["at_ms"].as_u64())
        .max()
        .unwrap_or(min_at);
    let from = min_at;
    let to = max_at.max(min_at + 1);
    let exp = temp_out(&format!("exp_check_{label}"));
    export_window(dir, from, to, &exp).unwrap();
    let summary = fs::read_to_string(exp.join("summary.txt")).unwrap();
    assert!(
        summary.contains("EVENTS_TRUNCATED: false"),
        "{label}: export truncated events (writer/export whitelist drift?)\n{summary}"
    );
    let exported_events: Vec<Value> = fs::read_to_string(exp.join("timeline.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|row| row["timeline_kind"] == "event")
        .collect();
    assert_eq!(
        exported_events.len(),
        events.len(),
        "{label}: exported event count mismatch"
    );
    let _ = fs::remove_dir_all(&exp);
}

/// Channel-backed byte stream so tests can drip lines asynchronously while an
/// action is running (e.g. sending `stop` mid-`steer`).
struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl ChannelReader {
    fn pair() -> (mpsc::Sender<Vec<u8>>, Self) {
        let (tx, rx) = mpsc::channel();
        (
            tx,
            Self {
                rx,
                buf: Vec::new(),
                pos: 0,
            },
        )
    }
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(next) => {
                    self.buf = next;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn wait_for_action_accepted(dir: &Path, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(text) = fs::read_to_string(dir.join("events.jsonl"))
            && text.contains("\"action_accepted\"")
        {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for action_accepted in {}", dir.display());
}

/// P0 #1 (Trigger 1): `stop` command immediately interrupts an in-progress
/// `steer 50 0 2000` via `StopHandle`, records `interrupted`, and prevents
/// queued subsequent commands (`tap-place`) from running.
#[test]
fn p0_1_stop_command_interrupts_running_action_immediately_and_blocks_queued_commands() {
    let out = temp_out("p0_1_stop");
    let limits = controller_limits();
    let config = base_config(out.clone(), Route::Controller, limits);
    let link = SimLink::realtime(Duration::from_millis(15));
    let (tx, reader) = ChannelReader::pair();

    let dir_for_feeder = out.clone();
    let feeder = thread::spawn(move || {
        tx.send(b"steer 50 0 2000\n".to_vec()).unwrap();
        wait_for_action_accepted(&dir_for_feeder, Duration::from_secs(3));
        thread::sleep(Duration::from_millis(100));
        let stop_sent = Instant::now();
        tx.send(b"stop\ntap-place\n".to_vec()).unwrap();
        drop(tx);
        stop_sent
    });

    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_link(link, Route::Controller, limits),
        open_default_recorder,
        CommandSource::Reader(Box::new(BufReader::new(reader))),
        Interrupt::default(),
    );
    let stop_sent = feeder.join().unwrap();
    let elapsed_after_stop = stop_sent.elapsed();

    assert_eq!(code, FAILED);
    assert!(
        elapsed_after_stop < Duration::from_millis(1000),
        "stop did not interrupt running steer promptly: {elapsed_after_stop:?}"
    );
    let manifest = read_manifest(&out).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);

    let events = read_events(&out);
    let receipts: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "action_receipt")
        .collect();
    assert_eq!(receipts.len(), 1, "queued tap-place must not execute");
    assert_eq!(receipts[0]["command"], "steer");
    assert_eq!(receipts[0]["outcome"], "interrupted");
    let estop = events
        .iter()
        .find(|e| e["kind"] == "emergency_stop")
        .expect("emergency_stop event must be recorded");
    let triggered_at_ms = estop["triggered_at_ms"]
        .as_u64()
        .expect("emergency_stop must record triggered_at_ms");
    assert_eq!(estop["at_ms"].as_u64(), Some(triggered_at_ms));
    assert!(
        triggered_at_ms <= receipts[0]["at_ms"].as_u64().unwrap(),
        "emergency_stop trigger time must not be later than action_receipt log time"
    );
    assert_export_preserves_all_events(&out, "p0_1_stop");
    let _ = fs::remove_dir_all(&out);
}

/// P0 #1 (Trigger 2): Ctrl+C (`Interrupt::raise()`) immediately interrupts an
/// in-progress `steer 50 0 2000` and blocks queued commands.
#[test]
fn p0_1_ctrl_c_interrupts_running_action_immediately_and_blocks_queued_commands() {
    let out = temp_out("p0_1_ctrlc");
    let limits = controller_limits();
    let config = base_config(out.clone(), Route::Controller, limits);
    let link = SimLink::realtime(Duration::from_millis(15));
    let interrupt = Interrupt::default();

    let dir_for_trigger = out.clone();
    let irq = interrupt.clone();
    let trigger = thread::spawn(move || {
        wait_for_action_accepted(&dir_for_trigger, Duration::from_secs(3));
        thread::sleep(Duration::from_millis(100));
        let raised_at = Instant::now();
        irq.raise();
        raised_at
    });

    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_link(link, Route::Controller, limits),
        open_default_recorder,
        CommandSource::Commands(vec!["steer 50 0 2000".into(), "tap-place".into()]),
        interrupt,
    );
    let raised_at = trigger.join().unwrap();
    assert_eq!(code, FAILED);
    assert!(
        raised_at.elapsed() < Duration::from_millis(1000),
        "Ctrl+C took too long: {:?}",
        raised_at.elapsed()
    );

    let events = read_events(&out);
    let receipts: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "action_receipt")
        .collect();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["outcome"], "interrupted");
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "emergency_stop" && e["source"] == "ctrl_c")
    );
    assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Failed);
    assert_export_preserves_all_events(&out, "p0_1_ctrlc");
    let _ = fs::remove_dir_all(&out);
}

/// P0 #1 (Trigger 3): Both video source disconnect and video no-frames timeout
/// immediately interrupt an in-progress `steer 50 0 4000` and block queued
/// commands.
#[test]
fn p0_1_video_faults_interrupt_running_action_immediately() {
    for (name, fault, expected_err) in [
        ("disconnect", VideoFault::DisconnectAfter(12), "SOURCE_LOST"),
        ("no_frames", VideoFault::NoFramesAfter(6), "NO_FRAMES"),
    ] {
        let out = temp_out(&format!("p0_1_video_{name}"));
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));

        let started = Instant::now();
        let code = run_session(
            config,
            open_sim_video(fault),
            connect_sim_link(link, Route::Controller, limits),
            open_default_recorder,
            CommandSource::Commands(vec!["steer 50 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        let elapsed = started.elapsed();

        assert_eq!(code, FAILED, "video fault {name} must return non-zero");
        assert!(
            elapsed < Duration::from_millis(2500),
            "video fault {name} did not interrupt 4s steer promptly: {elapsed:?}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some(expected_err));

        let events = read_events(&out);
        let accepted: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_accepted")
            .collect();
        assert!(
            accepted.iter().all(|e| e["command"] != "tap-place"),
            "queued tap-place must not execute after {name}"
        );
        assert_export_preserves_all_events(&out, &format!("p0_1_video_{name}"));
        let _ = fs::remove_dir_all(&out);
    }
}

/// P0 #1 (Trigger 4) & P1 #4: A completely stalled disk writer (blocked inside
/// `write()`, so the writer thread never fires backpressure callbacks) AND a
/// failing disk writer both interrupt an in-progress `steer 50 0 4000` via
/// polling `recorder.stats()`, neutralize input, mark manifest failed, and
/// block queued commands.
#[test]
fn p0_1_and_p1_4_stalled_and_failing_disk_writers_interrupt_running_action() {
    struct StalledWriter {
        inner: fs::File,
        writes: usize,
        release: Arc<(Mutex<bool>, Condvar)>,
    }
    impl Write for StalledWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            // Allow stream header + first frame (header + payload = 3 writes),
            // then stall completely until released by the test.
            if self.writes >= 4 {
                let (lock, cv) = &*self.release;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
            }
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    // 1) Completely stalled writer (writer thread callback never fires!)
    {
        let out = temp_out("p1_4_stalled_writer");
        let limits = controller_limits();
        let mut config = base_config(out.clone(), Route::Controller, limits);
        config.recording_limits = RecordingLimits {
            max_buffered_frames: 2,
            max_buffered_bytes: 1024 * 1024,
        };
        config.slow_disk_drop_threshold = 8;
        config.finalize_timeout = Duration::from_millis(200);
        let link = SimLink::realtime(Duration::from_millis(15));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let writer_release = release.clone();

        let started = Instant::now();
        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_link(link, Route::Controller, limits),
            move |dir, manifest, rec_limits| {
                BoundedRecorder::open_dir_with_writer(
                    dir,
                    manifest,
                    rec_limits,
                    None,
                    move |file| {
                        Box::new(StalledWriter {
                            inner: file,
                            writes: 0,
                            release: writer_release,
                        })
                    },
                )
            },
            CommandSource::Commands(vec!["steer 50 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        let elapsed = started.elapsed();

        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        thread::sleep(Duration::from_millis(50));

        assert_eq!(code, FAILED);
        assert!(
            elapsed < Duration::from_millis(2500),
            "stalled writer did not interrupt 4s steer promptly: {elapsed:?}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("RECORDER_SLOW_DISK"));
        let events = read_events(&out);
        assert!(
            events
                .iter()
                .filter(|e| e["kind"] == "action_accepted")
                .all(|e| e["command"] != "tap-place")
        );
        let _ = fs::remove_dir_all(&out);
    }

    // 2) Disk I/O failure mid-action
    struct FailingWriter {
        inner: fs::File,
        remaining_ok: usize,
    }
    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.remaining_ok > 0 {
                self.remaining_ok -= 1;
                self.inner.write(buf)
            } else {
                Err(io::Error::other("simulated disk full"))
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }
    {
        let out = temp_out("p1_4_failing_writer");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));

        let started = Instant::now();
        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_link(link, Route::Controller, limits),
            |dir, manifest, rec_limits| {
                BoundedRecorder::open_dir_with_writer(dir, manifest, rec_limits, None, |file| {
                    Box::new(FailingWriter {
                        inner: file,
                        remaining_ok: 12,
                    })
                })
            },
            CommandSource::Commands(vec!["steer 50 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        let elapsed = started.elapsed();

        assert_eq!(code, FAILED);
        assert!(
            elapsed < Duration::from_millis(2500),
            "disk I/O failure did not interrupt 4s steer promptly: {elapsed:?}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("RECORDER_IO"));
        let events = read_events(&out);
        assert!(
            events
                .iter()
                .filter(|e| e["kind"] == "action_accepted")
                .all(|e| e["command"] != "tap-place")
        );
        let _ = fs::remove_dir_all(&out);
    }
}

/// P0 #2 & P1 #6 & P2 #3: Property test over rejected commands in script mode.
/// Whenever any command is rejected (policy violation or invalid command,
/// including untrusted text like `COM7`), subsequent commands MUST NOT execute,
/// manifest MUST be `Failed`, exit code MUST be non-zero, structured params
/// MUST be logged for valid rejected commands, and untrusted text MUST NEVER
/// leak or trigger `EVENT_LOG_FAULT`.
#[test]
fn p0_2_property_rejected_commands_halt_script_record_params_and_stay_sanitized() {
    let cases = [
        ("out_of_range", "steer 500 0 300", "OUT_OF_RANGE", true),
        ("wrong_route", "nudge 10 10", "WRONG_ROUTE", true),
        ("too_long", "steer 50 0 99999", "TOO_LONG", true),
        ("invalid_com_port", "COM7", "INVALID_COMMAND", false),
        (
            "invalid_steer_arg",
            "steer COM7 0 100",
            "INVALID_COMMAND",
            false,
        ),
        ("legacy_place_id", "place 1", "INVALID_COMMAND", false),
    ];

    for (name, bad_cmd, expected_reason, has_params) in cases {
        let out = temp_out(&format!("p0_2_{name}"));
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_link(link, Route::Controller, limits),
            open_default_recorder,
            CommandSource::Commands(vec![bad_cmd.into(), "tap-place".into()]),
            Interrupt::default(),
        );

        assert_eq!(code, FAILED, "case {name} must return non-zero");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed, "case {name}");
        assert_eq!(
            manifest.error.as_deref(),
            Some("COMMAND_REJECTED"),
            "case {name} must report COMMAND_REJECTED (not EVENT_LOG_FAULT)"
        );

        let raw_events = fs::read_to_string(out.join("events.jsonl")).unwrap();
        assert_sanitized(&raw_events, &[]).expect("events.jsonl must be sanitized");
        assert!(
            !raw_events.contains("COM7"),
            "raw COM7 must never be logged"
        );

        let events = read_events(&out);
        assert!(
            !events.iter().any(|e| e["kind"] == "action_accepted"),
            "case {name}: tap-place must never be accepted after rejection"
        );
        let rejected = events
            .iter()
            .find(|e| e["kind"] == "action_rejected")
            .expect("action_rejected must be recorded");
        assert_eq!(rejected["reason"], expected_reason, "case {name}");
        if has_params {
            assert!(
                rejected.get("params").is_some_and(Value::is_object),
                "case {name} must record structured params"
            );
        }
        assert_export_preserves_all_events(&out, &format!("p0_2_{name}"));
        let _ = fs::remove_dir_all(&out);
    }
}

/// P1 #3: Simulated unplug immediately stops the session without waiting for
/// stdin EOF, records disconnect reason in `connection_closed`, and returns
/// exit code 3 whenever release is `Unconfirmed` (including startup connect
/// failures). Video startup failure never connects the input device.
#[test]
fn p1_3_disconnect_is_immediate_and_all_unconfirmed_paths_return_exit_3() {
    // 1) Unplug while running an active action -> Unconfirmed release -> exit 3
    {
        let out = temp_out("p1_3_unplug_active");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));
        let unplug_link = link.clone();
        let (tx, reader) = ChannelReader::pair();
        let dir_watch = out.clone();

        let driver = thread::spawn(move || {
            tx.send(b"steer 50 0 2000\n".to_vec()).unwrap();
            wait_for_action_accepted(&dir_watch, Duration::from_secs(3));
            thread::sleep(Duration::from_millis(80));
            let unplugged_at = Instant::now();
            unplug_link.inject(Injection::Unplug);
            // Keep tx alive until after session exits to prove we do not wait for EOF.
            (tx, unplugged_at)
        });

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_link(link, Route::Controller, limits),
            open_default_recorder,
            CommandSource::Reader(Box::new(BufReader::new(reader))),
            Interrupt::default(),
        );
        let (_keep_tx, unplugged_at) = driver.join().unwrap();

        assert_eq!(code, UNCONFIRMED);
        assert!(
            unplugged_at.elapsed() < Duration::from_secs(2),
            "unplug must stop immediately without waiting for EOF"
        );
        let events = read_events(&out);
        let closed = events
            .iter()
            .find(|e| e["kind"] == "connection_closed")
            .expect("connection_closed must be recorded");
        assert_eq!(closed["reason"], "fault_disconnected");
        assert_eq!(closed["release"], "unconfirmed");
        let receipt = events
            .iter()
            .find(|e| e["kind"] == "action_receipt")
            .expect("interrupted action receipt must be recorded");
        assert_eq!(receipt["outcome"], "interrupted");
        assert!(receipt["release_at_ms"].is_null());
        assert_export_preserves_all_events(&out, "p1_3_unplug_active");
        let _ = fs::remove_dir_all(&out);
    }

    // 2) Startup ConnectError::Closed { release: Unconfirmed } -> exit 3
    {
        let out = temp_out("p1_3_connect_unconfirmed");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            || {
                Err(ConnectError::Closed(Closed {
                    reason: CloseReason::Fault(InputFault::Timeout),
                    release: StopResult::Unconfirmed,
                }))
            },
            open_default_recorder,
            CommandSource::Commands(vec!["status".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, UNCONFIRMED);
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("UNCONFIRMED_RELEASE"));
        let events = read_events(&out);
        let closed = events
            .iter()
            .find(|e| e["kind"] == "connection_closed")
            .expect("connection_closed must be logged on connect failure");
        assert_eq!(closed["reason"], "fault_timeout");
        assert_eq!(closed["release"], "unconfirmed");
        assert_export_preserves_all_events(&out, "p1_3_connect_unconfirmed");
        let _ = fs::remove_dir_all(&out);
    }

    // 3) Startup ordering: video open failure MUST happen before connect_input
    {
        let out = temp_out("p1_3_video_before_input");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let input_called = Arc::new(AtomicBool::new(false));
        let flag = input_called.clone();

        let code = run_session(
            config,
            |_| Err("simulated open failure".into()),
            move || {
                flag.store(true, Ordering::SeqCst);
                Err(ConnectError::Thread)
            },
            open_default_recorder,
            CommandSource::Commands(vec!["status".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, FAILED);
        assert!(
            !input_called.load(Ordering::SeqCst),
            "input hardware must not be opened when video fails to start"
        );
        assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Failed);
        let _ = fs::remove_dir_all(&out);
    }
}

/// P1 #5: Manifest commit failure and last-batch flush failure during finalize
/// MUST return non-zero (never 0).
#[test]
fn p1_5_finalize_commit_and_flush_failures_return_nonzero() {
    // 1) Manifest commit failure: block `manifest.json.tmp` with a directory.
    {
        let out = temp_out("p1_5_manifest_commit_fail");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));
        let poison_dir = out.clone();

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            move || {
                // Recorder dir now exists; poison manifest.json.tmp before finalize.
                fs::create_dir(poison_dir.join("manifest.json.tmp")).unwrap();
                InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::TwinJoy,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    link.transport(),
                    link,
                )
            },
            open_default_recorder,
            CommandSource::Commands(vec!["wait 40".into(), "quit".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, FAILED, "manifest commit failure must return non-zero");
        assert_eq!(
            read_manifest(&out).unwrap().status,
            SessionStatus::Recording
        );
        let _ = fs::remove_dir_all(&out);
    }

    // 2) Finalize flush failure on the closing flush
    struct FailOnFinalFlush {
        inner: fs::File,
        fail_flush: Arc<AtomicBool>,
    }
    impl Write for FailOnFinalFlush {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush.load(Ordering::Acquire) {
                Err(io::Error::other("final flush failed"))
            } else {
                self.inner.flush()
            }
        }
    }
    {
        let out = temp_out("p1_5_final_flush_fail");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));
        let fail_flush = Arc::new(AtomicBool::new(false));
        let writer_flag = fail_flush.clone();
        let trigger_flag = fail_flush.clone();

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            move || {
                let port = InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::TwinJoy,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    link.transport(),
                    link,
                )?;
                trigger_flag.store(true, Ordering::Release);
                Ok(port)
            },
            move |dir, manifest, rec_limits| {
                BoundedRecorder::open_dir_with_writer(
                    dir,
                    manifest,
                    rec_limits,
                    None,
                    move |file| {
                        Box::new(FailOnFinalFlush {
                            inner: file,
                            fail_flush: writer_flag,
                        })
                    },
                )
            },
            CommandSource::Commands(vec!["wait 40".into(), "quit".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, FAILED, "flush failure must return non-zero");
        assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Failed);
        let _ = fs::remove_dir_all(&out);
    }
}

/// P1 #6, #8, #9, P2 #2 & #49 acceptance: Full happy-path runs across both
/// `controller` and `mouse` routes record exact limits, observed FPS,
/// parameters, active/release write timestamps, clean exports, and >64
/// commands without deadlocking.
#[test]
fn end_to_end_both_routes_conditions_params_export_and_many_commands() {
    for (name, route, limits, cmds) in [
        (
            "controller",
            Route::Controller,
            controller_limits(),
            vec![
                "status",
                "steer 50 0 80",
                "wait 40",
                "pan 40 -20 80",
                "wait 40",
                "tap-place",
                "wait 60",
                "quit",
            ],
        ),
        (
            "mouse",
            Route::Mouse,
            mouse_limits(),
            vec![
                "status",
                "nudge 100 20",
                "wait 300",
                "tap-place",
                "wait 60",
                "quit",
            ],
        ),
    ] {
        let out = temp_out(&format!("e2e_{name}"));
        let exp = temp_out(&format!("e2e_{name}_exp"));
        let config = base_config(out.clone(), route, limits);
        let link = SimLink::realtime(Duration::from_millis(15));

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_link(link, route, limits),
            open_default_recorder,
            CommandSource::Commands(cmds.into_iter().map(String::from).collect()),
            Interrupt::default(),
        );
        assert_eq!(code, 0, "route {name} must succeed");

        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Complete);
        let cond = manifest.conditions.expect("conditions must be recorded");
        assert_eq!(cond.frame_width, Some(32));
        assert_eq!(cond.frame_height, Some(24));
        assert!(
            cond.observed_fps_x100.is_some_and(|fps| fps > 0),
            "observed_fps_x100 must be populated: {cond:?}"
        );
        let lim = cond.limits.expect("limits snapshot must be recorded");
        assert_eq!(
            lim.place_button,
            if route == Route::Controller { "A" } else { "R" }
        );
        assert_eq!(lim.max_axis, limits.max_axis);

        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert!(!receipts.is_empty());
        for receipt in &receipts {
            assert!(receipt["params"].is_object(), "params missing: {receipt}");
            assert!(
                receipt["active_at_ms"].as_u64().is_some(),
                "active_at_ms missing: {receipt}"
            );
            if receipt["command"] != "nudge" {
                assert!(
                    receipt["release_at_ms"].as_u64().is_some(),
                    "release_at_ms missing: {receipt}"
                );
            }
        }

        // Export action 1 and verify sanitization of every text artifact.
        export_action(&out, 1, 500, 500, &exp).unwrap();
        for path in [
            out.join("manifest.json"),
            out.join("events.jsonl"),
            exp.join("manifest.json"),
            exp.join("summary.txt"),
            exp.join("timeline.jsonl"),
        ] {
            let text = fs::read_to_string(&path).unwrap();
            assert_sanitized(&text, &[]).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }

        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&exp);
    }

    // P2 #2: >64 commands must NOT deadlock on a bounded channel.
    let out = temp_out("p2_2_many_commands");
    let limits = controller_limits();
    let config = base_config(out.clone(), Route::Controller, limits);
    let link = SimLink::realtime(Duration::from_millis(15));
    let mut many = vec!["status".to_owned(); 80];
    many.push("quit".to_owned());

    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_link(link, Route::Controller, limits),
        open_default_recorder,
        CommandSource::Commands(many),
        Interrupt::default(),
    );
    assert_eq!(code, 0);
    assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Complete);
    let _ = fs::remove_dir_all(&out);
}

/// Unreadable / non-UTF8 stdin interrupts a running action and fails cleanly.
#[test]
fn unreadable_stream_interrupts_running_action_and_returns_failed() {
    let out = temp_out("unreadable");
    let limits = controller_limits();
    let config = base_config(out.clone(), Route::Controller, limits);
    let link = SimLink::realtime(Duration::from_millis(15));
    let (tx, reader) = ChannelReader::pair();
    let dir_watch = out.clone();

    let feeder = thread::spawn(move || {
        tx.send(b"steer 50 0 3000\n".to_vec()).unwrap();
        wait_for_action_accepted(&dir_watch, Duration::from_secs(3));
        thread::sleep(Duration::from_millis(80));
        let sent_at = Instant::now();
        tx.send(vec![0xff, 0xfe, b'\n']).unwrap();
        drop(tx);
        sent_at
    });

    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_link(link, Route::Controller, limits),
        open_default_recorder,
        CommandSource::Reader(Box::new(BufReader::new(reader))),
        Interrupt::default(),
    );
    let sent_at = feeder.join().unwrap();
    assert_eq!(code, FAILED);
    assert!(sent_at.elapsed() < Duration::from_secs(2));
    let manifest = read_manifest(&out).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);
    assert_export_preserves_all_events(&out, "unreadable");
    let _ = fs::remove_dir_all(&out);
}

/// Rebase gate (#39 integration): When EasyCon skips an action (`Outcome::Skipped`)
/// because remaining hold fell below 30 ms, `pokoloom_record` MUST abort queued
/// commands (`tap-place` must not execute), return non-zero, mark manifest
/// `Failed` (`ACTION_SKIPPED`), record `outcome = "skipped"`, and leave
/// `release`, `active_at_ms`, and `release_at_ms` null without fabricating times.
#[test]
fn recording_outcome_skipped_aborts_following_actions_and_does_not_fabricate_times() {
    use std::sync::atomic::AtomicUsize;

    #[derive(Clone)]
    struct DriftClock {
        link: SimLink<SimEasyCon>,
        armed: Arc<AtomicBool>,
        ticks: Arc<AtomicUsize>,
    }
    impl Clock for DriftClock {
        fn now(&self) -> Instant {
            let extra = if self.armed.load(Ordering::SeqCst) {
                Duration::from_millis(self.ticks.fetch_add(1, Ordering::SeqCst) as u64)
            } else {
                Duration::ZERO
            };
            self.link.now() + extra
        }
        fn waiting(&self, blocked: bool) {
            self.link.waiting(blocked)
        }
        fn wait_ended(&self) {
            self.link.wait_ended()
        }
    }

    let out = temp_out("easycon_skipped");
    let limits = Limits {
        place_button: Button::A,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_millis(45),
        max_axis: 900,
        max_nudge: 12_000,
        mouse_gain: 240,
    };
    let mut config = base_config(out.clone(), Route::Controller, limits);
    config.device = DeviceKind::EasyCon;

    let link = SimLink::manual_with(SimEasyCon::new(115_200, Duration::from_millis(15))).in_step();
    let armed = Arc::new(AtomicBool::new(false));
    let connected = Arc::new(AtomicBool::new(false));
    let clock = DriftClock {
        link: link.clone(),
        armed: armed.clone(),
        ticks: Arc::new(AtomicUsize::new(0)),
    };
    let (tx, reader) = ChannelReader::pair();

    let code = thread::scope(|scope| {
        let connect_link = link.clone();
        let connect_clock = clock.clone();
        let connect_flag = connected.clone();
        let out_run = out.clone();
        let handle = scope.spawn(move || {
            let _ = &out_run;
            run_session(
                config,
                open_sim_video(VideoFault::None),
                move || {
                    let port = InputPort::connect_with(
                        ConnectOptions {
                            device: DeviceKind::EasyCon,
                            port: "sim".into(),
                            route: Route::Controller,
                            limits,
                        },
                        connect_link.transport(),
                        connect_clock,
                    )?;
                    connect_flag.store(true, Ordering::SeqCst);
                    Ok(port)
                },
                open_default_recorder,
                CommandSource::Reader(Box::new(BufReader::new(reader))),
                Interrupt::default(),
            )
        });

        while !connected.load(Ordering::SeqCst) && !handle.is_finished() {
            link.turn(Duration::from_millis(1));
        }
        // Let `port.acquire()` settle and park the worker before arming drift.
        for _ in 0..10 {
            link.turn(Duration::from_millis(1));
        }
        armed.store(true, Ordering::SeqCst);
        tx.send(b"steer 50 0 30\ntap-place\n".to_vec()).unwrap();
        drop(tx);

        while !handle.is_finished() {
            link.turn(Duration::from_millis(1));
        }
        handle.join().unwrap()
    });

    assert_eq!(code, FAILED, "skipped action must fail recording session");
    let manifest = read_manifest(&out).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);
    assert_eq!(manifest.error.as_deref(), Some("ACTION_SKIPPED"));
    assert_eq!(
        manifest.conditions.as_ref().unwrap().input_backend,
        "sim-easycon"
    );

    let trace: Vec<EasyObserved> =
        link.with_device(|d| d.trace().iter().map(|(_, o)| *o).collect());
    assert!(
        !trace
            .iter()
            .any(|op| matches!(op, EasyObserved::Applied(report) if report.buttons & 4 != 0)),
        "queued tap-place must never press button A after Skipped: {trace:?}"
    );

    let events = read_events(&out);
    let receipts: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "action_receipt")
        .collect();
    assert_eq!(
        receipts.len(),
        1,
        "only the skipped steer may have a receipt"
    );
    assert_eq!(receipts[0]["command"], "steer");
    assert_eq!(receipts[0]["outcome"], "skipped");
    assert!(receipts[0]["release"].is_null());
    assert!(receipts[0]["active_at_ms"].is_null());
    assert!(receipts[0]["release_at_ms"].is_null());
    assert!(
        events
            .iter()
            .filter(|e| e["kind"] == "action_accepted")
            .all(|e| e["command"] != "tap-place")
    );
    assert_export_preserves_all_events(&out, "easycon_skipped");
    let _ = fs::remove_dir_all(&out);
}

fn easycon_limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_millis(5_000),
        max_axis: 900,
        max_nudge: 10_000,
        mouse_gain: 240,
    }
}

fn easycon_config(out: PathBuf, limits: Limits) -> SessionConfig {
    let mut config = base_config(out, Route::Controller, limits);
    config.device = DeviceKind::EasyCon;
    config
}

fn connect_sim_easycon(
    link: SimLink<SimEasyCon>,
    limits: Limits,
) -> impl FnOnce() -> Result<InputPort, ConnectError> {
    move || {
        InputPort::connect_with(
            ConnectOptions {
                device: DeviceKind::EasyCon,
                port: "sim".into(),
                route: Route::Controller,
                limits,
            },
            link.transport(),
            link,
        )
    }
}

fn wait_for_easycon_active(link: &SimLink<SimEasyCon>, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if link.with_device(|d| d.report() != EasyReport::NEUTRAL) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for SimEasyCon to apply non-neutral report");
}

struct GatedFaultVideoSource {
    inner: SyntheticSource,
    link: SimLink<SimEasyCon>,
    triggered: bool,
    disconnect: bool,
    /// 触发后每次读取都收到一帧残缺画面。
    truncated: bool,
    rejected: u64,
}
impl CaptureSource for GatedFaultVideoSource {
    fn next_frame(
        &mut self,
        timeout_ms: u64,
    ) -> Result<Arc<video_hub::RawFrame>, video_hub::VideoError> {
        if !self.triggered && self.link.with_device(|d| d.report() != EasyReport::NEUTRAL) {
            self.triggered = true;
        }
        if self.triggered {
            self.rejected += u64::from(self.truncated);
            return Err(if self.disconnect {
                video_hub::VideoError::SourceLost
            } else {
                thread::sleep(Duration::from_millis(timeout_ms.min(20)));
                video_hub::VideoError::NoFrames
            });
        }
        self.inner.next_frame(timeout_ms)
    }
    fn take_incomplete_frames(&mut self) -> u64 {
        std::mem::take(&mut self.rejected)
    }
    fn stop(&mut self, timeout_ms: u64) -> Result<(), video_hub::VideoError> {
        self.inner.stop(timeout_ms)
    }
}

#[derive(Clone, Copy)]
enum WriteFailKind {
    WriteZero,
    TimedOut,
    Disconnected,
}
struct FailReleaseWritesTransport {
    inner: SimSerialTransport<SimEasyCon>,
    link: SimLink<SimEasyCon>,
    kind: WriteFailKind,
}
impl SerialTransport for FailReleaseWritesTransport {
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        self.inner.open(port, baud_rate, deadline)
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        if self.link.with_device(|d| d.report() != EasyReport::NEUTRAL) {
            return match self.kind {
                WriteFailKind::WriteZero => Err(io::ErrorKind::WriteZero.into()),
                WriteFailKind::TimedOut => Err(io::ErrorKind::TimedOut.into()),
                WriteFailKind::Disconnected => {
                    self.link.inject(EasyInjection::Unplug);
                    Err(io::ErrorKind::NotConnected.into())
                }
            };
        }
        self.inner.write_all(frame, deadline)
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        self.inner.read(buffer, deadline)
    }
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.inner.clear_input(deadline)
    }
    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }
    fn close(&mut self) {
        self.inner.close()
    }
}

/// #54 acceptance 1: Normal EasyCon recording captures move (`steer`, `pan`) and
/// place (`tap-place`) with params, active/release write timestamps, `host_written`
/// (never `firmware_processed`) release status, truthful `sim-easycon` / `easycon`
/// backend label, and clean export by action ID.
#[test]
fn easycon_normal_recording_records_params_times_host_written_and_exports_by_action() {
    for backend in ["sim-easycon", "easycon"] {
        let out = temp_out(&format!("easycon_ok_{backend}"));
        let exp1 = temp_out(&format!("easycon_ok_{backend}_exp1"));
        let exp3 = temp_out(&format!("easycon_ok_{backend}_exp3"));
        let limits = easycon_limits();
        let mut config = easycon_config(out.clone(), limits);
        config.device = DeviceKind::EasyCon;
        config.real_device = backend == "easycon";
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_easycon(link.clone(), limits),
            open_default_recorder,
            CommandSource::Commands(vec![
                "status".into(),
                "steer 500 0 80".into(),
                "wait 40".into(),
                "pan 400 -200 80".into(),
                "wait 40".into(),
                "tap-place".into(),
                "wait 60".into(),
                "quit".into(),
            ]),
            Interrupt::default(),
        );
        assert_eq!(code, 0, "EasyCon happy path ({backend}) must succeed");

        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Complete);
        let cond = manifest.conditions.expect("conditions must be recorded");
        assert_eq!(cond.input_backend, backend);
        assert_eq!(cond.input_route, "controller");
        assert_eq!(cond.frame_width, Some(32));
        assert_eq!(cond.frame_height, Some(24));
        assert!(cond.observed_fps_x100.is_some_and(|fps| fps > 0));
        let lim = cond.limits.expect("limits snapshot must be recorded");
        assert_eq!(lim.place_button, "A");
        assert_eq!(lim.place_hold_ms, 45);
        assert_eq!(lim.max_move_ms, 5_000);

        let trace: Vec<EasyObserved> =
            link.with_device(|d| d.trace().iter().map(|(_, o)| *o).collect());
        assert!(
            trace.iter().any(|op| matches!(
                op,
                EasyObserved::Applied(r) if r.buttons == 0 && r.left.0 > 128
            )),
            "steer must deflect left stick: {trace:?}"
        );
        assert!(
            trace.iter().any(|op| matches!(
                op,
                EasyObserved::Applied(r) if r.buttons & 0x0040 != 0 && r.left.0 > 128
            )),
            "pan must hold ZL + left stick: {trace:?}"
        );
        assert!(
            trace
                .iter()
                .any(|op| matches!(op, EasyObserved::Applied(r) if r.buttons & 0x0004 != 0)),
            "tap-place must press button A: {trace:?}"
        );
        assert_eq!(
            link.with_device(|d| d.report()),
            EasyReport::NEUTRAL,
            "board must finish neutral"
        );

        let events = read_events(&out);
        let start = events
            .iter()
            .find(|e| e["kind"] == "session_start")
            .expect("session_start");
        assert_eq!(start["input_backend"], backend);
        assert_eq!(start["input_route"], "controller");

        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 3, "{receipts:?}");
        for receipt in &receipts {
            assert_eq!(receipt["outcome"], "completed");
            assert_eq!(
                receipt["release"], "host_written",
                "EasyCon must never claim firmware_processed: {receipt}"
            );
            assert!(receipt["params"].is_object());
            let active = receipt["active_at_ms"].as_u64().expect("active_at_ms");
            let release = receipt["release_at_ms"].as_u64().expect("release_at_ms");
            assert!(
                release >= active,
                "release_at_ms ({release}) < active_at_ms ({active})"
            );
        }
        assert_eq!(receipts[0]["command"], "steer");
        assert_eq!(receipts[0]["params"]["x"], 500);
        assert_eq!(receipts[0]["params"]["hold_ms"], 80);
        assert_eq!(receipts[2]["command"], "tap-place");
        assert_eq!(receipts[2]["params"]["attempt_id"], 1);

        let closed = events
            .iter()
            .find(|e| e["kind"] == "connection_closed")
            .expect("connection_closed");
        assert_eq!(closed["reason"], "stopped");
        assert_eq!(closed["release"], "host_written");

        for (action_id, exp) in [(1, &exp1), (3, &exp3)] {
            let rec = export_action(&out, action_id, 500, 500, exp).unwrap();
            assert!(
                !rec.incomplete,
                "action {action_id} export must be complete"
            );
            for path in [
                exp.join("manifest.json"),
                exp.join("summary.txt"),
                exp.join("timeline.jsonl"),
            ] {
                let text = fs::read_to_string(&path).unwrap();
                assert_sanitized(&text, &[]).unwrap();
                assert!(!text.contains("firmware_processed"), "{text}");
            }
        }
        for path in [out.join("manifest.json"), out.join("events.jsonl")] {
            let text = fs::read_to_string(&path).unwrap();
            assert_sanitized(&text, &[]).unwrap();
            assert!(!text.contains("firmware_processed"), "{text}");
        }

        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&exp1);
        let _ = fs::remove_dir_all(&exp3);
    }
}

/// #54 acceptance 2: Mid-action emergency stop (`stop`, Ctrl+C), video faults
/// (disconnect, no-frames), and disk faults (write error, stalled writer) MUST
/// immediately interrupt EasyCon, release to neutral (`host_written`), prevent
/// queued commands from executing, mark manifest failed, and return non-zero.
#[test]
fn easycon_mid_action_stop_ctrl_c_video_and_disk_faults_interrupt_release_and_block_queued() {
    // 1) `stop` command mid-steer
    {
        let out = temp_out("easycon_stop");
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let (tx, reader) = ChannelReader::pair();
        let link_watch = link.clone();

        let feeder = thread::spawn(move || {
            tx.send(b"steer 500 0 4000\n".to_vec()).unwrap();
            wait_for_easycon_active(&link_watch, Duration::from_secs(3));
            let stop_sent = Instant::now();
            tx.send(b"stop\ntap-place\n".to_vec()).unwrap();
            drop(tx);
            stop_sent
        });

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_easycon(link.clone(), limits),
            open_default_recorder,
            CommandSource::Reader(Box::new(BufReader::new(reader))),
            Interrupt::default(),
        );
        let stop_sent = feeder.join().unwrap();
        assert_eq!(code, FAILED);
        assert!(
            stop_sent.elapsed() < Duration::from_millis(1000),
            "EasyCon stop took too long: {:?}",
            stop_sent.elapsed()
        );
        assert_eq!(link.with_device(|d| d.report()), EasyReport::NEUTRAL);
        assert!(link.with_device(|d| {
            !d.trace()
                .iter()
                .any(|(_, o)| matches!(o, EasyObserved::Applied(r) if r.buttons & 4 != 0))
        }));
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["outcome"], "interrupted");
        assert_eq!(receipts[0]["release"], "host_written");
        assert!(receipts[0]["active_at_ms"].as_u64().is_some());
        assert!(receipts[0]["release_at_ms"].as_u64().is_some());
        let _ = fs::remove_dir_all(&out);
    }

    // 2) Ctrl+C mid-steer
    {
        let out = temp_out("easycon_ctrlc");
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let interrupt = Interrupt::default();
        let irq = interrupt.clone();
        let link_watch = link.clone();

        let trigger = thread::spawn(move || {
            wait_for_easycon_active(&link_watch, Duration::from_secs(3));
            let raised = Instant::now();
            irq.raise();
            raised
        });

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_easycon(link.clone(), limits),
            open_default_recorder,
            CommandSource::Commands(vec!["steer 500 0 4000".into(), "tap-place".into()]),
            interrupt,
        );
        let raised = trigger.join().unwrap();
        assert_eq!(code, FAILED);
        assert!(raised.elapsed() < Duration::from_millis(1000));
        assert_eq!(link.with_device(|d| d.report()), EasyReport::NEUTRAL);
        assert!(link.with_device(|d| {
            !d.trace()
                .iter()
                .any(|(_, o)| matches!(o, EasyObserved::Applied(r) if r.buttons & 4 != 0))
        }));
        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["outcome"], "interrupted");
        assert_eq!(receipts[0]["release"], "host_written");
        assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Failed);
        let _ = fs::remove_dir_all(&out);
    }

    // 3) Video disconnect, no-frames and truncated-only frames (#71) triggered strictly mid-steer
    for (name, disconnect, truncated, expected_err) in [
        ("disconnect", true, false, "SOURCE_LOST"),
        ("no_frames", false, false, "NO_FRAMES"),
        ("truncated", false, true, "NO_FRAMES"),
    ] {
        let out = temp_out(&format!("easycon_video_{name}"));
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let video_link = link.clone();

        let started = Instant::now();
        let code = run_session(
            config,
            move |generation| {
                let inner = SyntheticSource::color_bars(
                    "synthetic",
                    generation,
                    32,
                    24,
                    60,
                    VideoFault::None,
                )
                .map_err(|e| e.to_string())?;
                Ok(Box::new(GatedFaultVideoSource {
                    inner,
                    link: video_link,
                    triggered: false,
                    disconnect,
                    truncated,
                    rejected: 0,
                }) as Box<dyn CaptureSource>)
            },
            connect_sim_easycon(link.clone(), limits),
            open_default_recorder,
            CommandSource::Commands(vec!["steer 500 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, FAILED, "EasyCon video fault {name}");
        assert!(
            started.elapsed() < Duration::from_millis(2500),
            "EasyCon video fault {name} did not interrupt promptly: {:?}",
            started.elapsed()
        );
        assert_eq!(link.with_device(|d| d.report()), EasyReport::NEUTRAL);
        assert!(link.with_device(|d| {
            !d.trace()
                .iter()
                .any(|(_, o)| matches!(o, EasyObserved::Applied(r) if r.buttons & 4 != 0))
        }));
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some(expected_err));
        assert_eq!(manifest.incomplete_frames.unwrap() > 0, truncated);
        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1, "case {name}: steer must be interrupted");
        assert_eq!(receipts[0]["command"], "steer");
        assert_eq!(receipts[0]["outcome"], "interrupted");
        assert_eq!(receipts[0]["release"], "host_written");
        assert!(receipts[0]["active_at_ms"].as_u64().is_some());
        assert!(receipts[0]["release_at_ms"].as_u64().is_some());
        assert!(
            events
                .iter()
                .filter(|e| e["kind"] == "action_accepted")
                .all(|e| e["command"] != "tap-place")
        );
        let _ = fs::remove_dir_all(&out);
    }

    // 4) Disk I/O failure & stalled disk writer triggered strictly mid-steer
    struct EasyFailingWriter {
        inner: fs::File,
        link: SimLink<SimEasyCon>,
        armed: bool,
    }
    impl Write for EasyFailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if !self.armed && self.link.with_device(|d| d.report() != EasyReport::NEUTRAL) {
                self.armed = true;
            }
            if self.armed {
                Err(io::Error::other("simulated disk full"))
            } else {
                self.inner.write(buf)
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }
    {
        let out = temp_out("easycon_disk_io");
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let writer_link = link.clone();

        let started = Instant::now();
        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_easycon(link.clone(), limits),
            move |dir, manifest, rec_limits| {
                BoundedRecorder::open_dir_with_writer(
                    dir,
                    manifest,
                    rec_limits,
                    None,
                    move |file| {
                        Box::new(EasyFailingWriter {
                            inner: file,
                            link: writer_link,
                            armed: false,
                        })
                    },
                )
            },
            CommandSource::Commands(vec!["steer 500 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, FAILED);
        assert!(started.elapsed() < Duration::from_millis(2500));
        assert_eq!(link.with_device(|d| d.report()), EasyReport::NEUTRAL);
        assert!(link.with_device(|d| {
            !d.trace()
                .iter()
                .any(|(_, o)| matches!(o, EasyObserved::Applied(r) if r.buttons & 4 != 0))
        }));
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("RECORDER_IO"));
        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["command"], "steer");
        assert_eq!(receipts[0]["outcome"], "interrupted");
        assert_eq!(receipts[0]["release"], "host_written");
        assert!(receipts[0]["active_at_ms"].as_u64().is_some());
        assert!(receipts[0]["release_at_ms"].as_u64().is_some());
        assert!(
            events
                .iter()
                .filter(|e| e["kind"] == "action_accepted")
                .all(|e| e["command"] != "tap-place")
        );
        let _ = fs::remove_dir_all(&out);
    }

    struct EasyStalledWriter {
        inner: fs::File,
        link: SimLink<SimEasyCon>,
        armed: bool,
        release: Arc<(Mutex<bool>, Condvar)>,
    }
    impl Write for EasyStalledWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if !self.armed && self.link.with_device(|d| d.report() != EasyReport::NEUTRAL) {
                self.armed = true;
            }
            if self.armed {
                let (lock, cv) = &*self.release;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
            }
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }
    {
        let out = temp_out("easycon_disk_stall");
        let limits = easycon_limits();
        let mut config = easycon_config(out.clone(), limits);
        config.recording_limits = RecordingLimits {
            max_buffered_frames: 2,
            max_buffered_bytes: 1024 * 1024,
        };
        config.slow_disk_drop_threshold = 8;
        config.finalize_timeout = Duration::from_millis(200);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let writer_link = link.clone();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let writer_release = release.clone();

        let started = Instant::now();
        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            connect_sim_easycon(link.clone(), limits),
            move |dir, manifest, rec_limits| {
                BoundedRecorder::open_dir_with_writer(
                    dir,
                    manifest,
                    rec_limits,
                    None,
                    move |file| {
                        Box::new(EasyStalledWriter {
                            inner: file,
                            link: writer_link,
                            armed: false,
                            release: writer_release,
                        })
                    },
                )
            },
            CommandSource::Commands(vec!["steer 500 0 4000".into(), "tap-place".into()]),
            Interrupt::default(),
        );
        let elapsed = started.elapsed();
        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        thread::sleep(Duration::from_millis(50));

        assert_eq!(code, FAILED);
        assert!(elapsed < Duration::from_millis(2500));
        assert_eq!(link.with_device(|d| d.report()), EasyReport::NEUTRAL);
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("RECORDER_SLOW_DISK"));
        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["command"], "steer");
        assert_eq!(receipts[0]["outcome"], "interrupted");
        assert_eq!(receipts[0]["release"], "host_written");
        assert!(receipts[0]["active_at_ms"].as_u64().is_some());
        assert!(receipts[0]["release_at_ms"].as_u64().is_some());
        let _ = fs::remove_dir_all(&out);
    }
}

/// #54 acceptance 3: Mid-action disconnect on EasyCon leaves the board holding
/// its last state, stops immediately without waiting for EOF, marks manifest
/// failed (`UNCONFIRMED_RELEASE`), logs `fault_disconnected` + `unconfirmed`
/// with null `release_at_ms`, and returns exit code 3.
#[test]
fn easycon_mid_action_disconnect_stops_immediately_returns_3_and_marks_failed() {
    let out = temp_out("easycon_unplug_active");
    let limits = easycon_limits();
    let config = easycon_config(out.clone(), limits);
    let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
    let unplug_link = link.clone();
    let (tx, reader) = ChannelReader::pair();

    let driver = thread::spawn(move || {
        tx.send(b"steer 500 0 2000\ntap-place\n".to_vec()).unwrap();
        wait_for_easycon_active(&unplug_link, Duration::from_secs(3));
        let unplugged_at = Instant::now();
        unplug_link.inject(EasyInjection::Unplug);
        // Keep stdin open until after run_session exits to prove immediate exit.
        (tx, unplugged_at)
    });

    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_easycon(link.clone(), limits),
        open_default_recorder,
        CommandSource::Reader(Box::new(BufReader::new(reader))),
        Interrupt::default(),
    );
    let (_keep_tx, unplugged_at) = driver.join().unwrap();

    assert_eq!(code, UNCONFIRMED);
    assert!(
        unplugged_at.elapsed() < Duration::from_secs(2),
        "EasyCon unplug must stop immediately: {:?}",
        unplugged_at.elapsed()
    );
    assert_ne!(
        link.with_device(|d| d.report()),
        EasyReport::NEUTRAL,
        "EasyCon holds its last report after unplug"
    );

    let manifest = read_manifest(&out).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);
    assert_eq!(manifest.error.as_deref(), Some("UNCONFIRMED_RELEASE"));
    assert_eq!(
        manifest.conditions.as_ref().unwrap().input_backend,
        "sim-easycon"
    );

    let events = read_events(&out);
    let closed = events
        .iter()
        .find(|e| e["kind"] == "connection_closed")
        .expect("connection_closed");
    assert_eq!(closed["reason"], "fault_disconnected");
    assert_eq!(closed["release"], "unconfirmed");

    let receipts: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "action_receipt")
        .collect();
    assert_eq!(receipts.len(), 1, "queued tap-place must not run");
    assert_eq!(receipts[0]["outcome"], "interrupted");
    assert_eq!(receipts[0]["release"], "unconfirmed");
    assert!(receipts[0]["active_at_ms"].as_u64().is_some());
    assert!(receipts[0]["release_at_ms"].is_null());
    assert_export_preserves_all_events(&out, "easycon_unplug_active");
    let _ = fs::remove_dir_all(&out);
}

/// #54 acceptance 4: When EasyCon's release write fails (`WriteZero`, `TimedOut`,
/// or `NotConnected`), `pokoloom_record` MUST NOT record `release_at_ms`, MUST
/// mark the recording failed, and MUST return exit code 3 (`UNCONFIRMED`).
/// Removing the `written &&` check in `easycon/session.rs` causes this test to fail.
#[test]
fn easycon_release_write_failure_records_no_release_time_and_returns_3() {
    for (name, kind, expected_reason) in [
        ("write_zero", WriteFailKind::WriteZero, "fault_write"),
        ("timed_out", WriteFailKind::TimedOut, "fault_timeout"),
        (
            "disconnected",
            WriteFailKind::Disconnected,
            "fault_disconnected",
        ),
    ] {
        let out = temp_out(&format!("easycon_rel_fail_{name}"));
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let connect_link = link.clone();

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            move || {
                let transport = FailReleaseWritesTransport {
                    inner: connect_link.transport(),
                    link: connect_link.clone(),
                    kind,
                };
                InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::EasyCon,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    transport,
                    connect_link,
                )
            },
            open_default_recorder,
            CommandSource::Commands(vec!["steer 500 0 80".into(), "tap-place".into()]),
            Interrupt::default(),
        );

        assert_eq!(code, UNCONFIRMED, "case {name} must return exit 3");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed, "case {name}");
        assert_eq!(
            manifest.error.as_deref(),
            Some("UNCONFIRMED_RELEASE"),
            "case {name}"
        );

        let events = read_events(&out);
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(
            receipts.len(),
            1,
            "case {name}: queued tap-place must not execute"
        );
        assert_eq!(receipts[0]["command"], "steer", "case {name}");
        assert_eq!(receipts[0]["outcome"], "interrupted", "case {name}");
        assert_eq!(receipts[0]["release"], "unconfirmed", "case {name}");
        assert!(
            receipts[0]["active_at_ms"].as_u64().is_some(),
            "case {name}: active press was written"
        );
        assert!(
            receipts[0]["release_at_ms"].is_null(),
            "case {name}: failed release write must NEVER record release_at_ms: {}",
            receipts[0]
        );
        let closed = events
            .iter()
            .find(|e| e["kind"] == "connection_closed")
            .expect("connection_closed");
        assert_eq!(closed["reason"], expected_reason, "case {name}");
        assert_eq!(closed["release"], "unconfirmed", "case {name}");

        let _ = fs::remove_dir_all(&out);
    }
}

/// Once the connection closes `Unconfirmed`, the manifest must say so no matter
/// what stopped the session first; that earlier reason stays in the
/// `emergency_stop` event.
#[test]
fn easycon_unconfirmed_release_overrides_earlier_stop_reason_in_manifest() {
    #[derive(Clone, Copy, PartialEq)]
    enum Trigger {
        StopCommand,
        CtrlC,
        VideoLost,
    }
    for (name, trigger, source) in [
        ("stop", Trigger::StopCommand, "command"),
        ("ctrlc", Trigger::CtrlC, "ctrl_c"),
        ("video", Trigger::VideoLost, "SOURCE_LOST"),
    ] {
        let out = temp_out(&format!("easycon_unconfirmed_after_{name}"));
        let limits = easycon_limits();
        let config = easycon_config(out.clone(), limits);
        let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
        let connect_link = link.clone();
        let video_link = link.clone();
        let watch_link = link.clone();
        let interrupt = Interrupt::default();
        let irq = interrupt.clone();
        let (tx, reader) = ChannelReader::pair();

        let driver = thread::spawn(move || {
            tx.send(b"steer 500 0 4000\n".to_vec()).unwrap();
            wait_for_easycon_active(&watch_link, Duration::from_secs(3));
            match trigger {
                Trigger::StopCommand => tx.send(b"stop\ntap-place\n".to_vec()).unwrap(),
                Trigger::CtrlC => irq.raise(),
                Trigger::VideoLost => {}
            }
            // Keep input open so that end of input is never the stop reason.
            tx
        });

        let code = run_session(
            config,
            move |generation| {
                let inner = SyntheticSource::color_bars(
                    "synthetic",
                    generation,
                    32,
                    24,
                    60,
                    VideoFault::None,
                )
                .map_err(|e| e.to_string())?;
                if trigger != Trigger::VideoLost {
                    return Ok(Box::new(inner) as Box<dyn CaptureSource>);
                }
                Ok(Box::new(GatedFaultVideoSource {
                    inner,
                    link: video_link,
                    triggered: false,
                    disconnect: true,
                    truncated: false,
                    rejected: 0,
                }) as Box<dyn CaptureSource>)
            },
            move || {
                // The board is only non-neutral during the steer, so every
                // write from the release onwards fails.
                let transport = FailReleaseWritesTransport {
                    inner: connect_link.transport(),
                    link: connect_link.clone(),
                    kind: WriteFailKind::WriteZero,
                };
                InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::EasyCon,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    transport,
                    connect_link,
                )
            },
            open_default_recorder,
            CommandSource::Reader(Box::new(BufReader::new(reader))),
            interrupt,
        );
        let _keep_tx = driver.join().unwrap();

        assert_eq!(code, UNCONFIRMED, "case {name}");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed, "case {name}");
        assert_eq!(
            manifest.error.as_deref(),
            Some("UNCONFIRMED_RELEASE"),
            "case {name}"
        );
        let events = read_events(&out);
        assert!(
            events
                .iter()
                .any(|e| e["kind"] == "emergency_stop" && e["source"] == source),
            "case {name}: {events:?}"
        );
        let receipts: Vec<&Value> = events
            .iter()
            .filter(|e| e["kind"] == "action_receipt")
            .collect();
        assert_eq!(receipts.len(), 1, "case {name}");
        assert_eq!(receipts[0]["outcome"], "interrupted", "case {name}");
        assert!(receipts[0]["release_at_ms"].is_null(), "case {name}");
        let _ = fs::remove_dir_all(&out);
    }
}

/// #54 acceptance 5: EasyCon rejects `mouse` route and limits below 45 ms
/// BEFORE opening video, creating files, or connecting the device.
#[test]
fn easycon_invalid_route_or_short_limits_rejected_before_connecting() {
    let cases = [
        ("mouse_r", Route::Mouse, mouse_limits()),
        (
            "mouse_l",
            Route::Mouse,
            Limits {
                place_button: Button::L,
                ..mouse_limits()
            },
        ),
        (
            "hold_44",
            Route::Controller,
            Limits {
                place_hold: Duration::from_millis(44),
                ..easycon_limits()
            },
        ),
        (
            "move_44",
            Route::Controller,
            Limits {
                max_move: Duration::from_millis(44),
                ..easycon_limits()
            },
        ),
        (
            "both_1ms",
            Route::Controller,
            Limits {
                place_hold: Duration::from_millis(1),
                max_move: Duration::from_millis(1),
                ..easycon_limits()
            },
        ),
    ];

    for backend in ["sim-easycon", "easycon"] {
        for (name, route, limits) in cases {
            let out = temp_out(&format!("easycon_reject_{backend}_{name}"));
            let mut config = base_config(out.clone(), route, limits);
            config.device = DeviceKind::EasyCon;
            config.real_device = backend == "easycon";
            let video_called = Arc::new(AtomicBool::new(false));
            let input_called = Arc::new(AtomicBool::new(false));
            let vf = video_called.clone();
            let inf = input_called.clone();

            let code = run_session(
                config,
                move |_| {
                    vf.store(true, Ordering::SeqCst);
                    Err("must not open video".into())
                },
                move || {
                    inf.store(true, Ordering::SeqCst);
                    Err(ConnectError::Thread)
                },
                open_default_recorder,
                CommandSource::Commands(vec!["status".into()]),
                Interrupt::default(),
            );

            assert_eq!(code, USAGE, "{backend}/{name} must return USAGE (2)");
            assert!(
                !input_called.load(Ordering::SeqCst),
                "{backend}/{name} must never connect device"
            );
            assert!(
                !video_called.load(Ordering::SeqCst),
                "{backend}/{name} must reject before opening video"
            );
            assert!(!out.exists(), "{backend}/{name} must not create output dir");
        }
    }
}

/// Regression (P2): If an injected `open_recorder` taints `manifest` (such as
/// `source_id` or `conditions.commit`) AND the connection returns an
/// `Unconfirmed` release, `finalize_recording` MUST preserve
/// `UNCONFIRMED_RELEASE` (never overwriting it with `SESSION_FAILED`) and MUST
/// redact every tainted free-string field so no raw sensitive value is written
/// to `manifest.json`.
#[test]
fn unconfirmed_release_with_tainted_manifest_preserves_error_and_redacts_raw_values() {
    type TaintFn = fn(&mut RecordingManifest);
    let cases: &[(&str, TaintFn, &str)] = &[
        (
            "tainted_source_id",
            |m| m.source_id = "rtsp://192.168.1.10/cam".into(),
            "192.168.1.10",
        ),
        (
            "tainted_session_id",
            |m| m.session_id = "cu.wchusbserial1410".into(),
            "wchusbserial1410",
        ),
        (
            "tainted_commit",
            |m| m.conditions.as_mut().unwrap().commit = "token: secret-xyz".into(),
            "secret-xyz",
        ),
    ];

    for (name, taint, leaked_needle) in cases {
        let out = temp_out(&format!("unconfirmed_{name}"));
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            || {
                Err(ConnectError::Closed(Closed {
                    reason: CloseReason::Fault(InputFault::Timeout),
                    release: StopResult::Unconfirmed,
                }))
            },
            move |dir, mut manifest, rec_limits| {
                taint(&mut manifest);
                BoundedRecorder::open_dir(dir, manifest, rec_limits, None)
            },
            CommandSource::Commands(vec!["status".into()]),
            Interrupt::default(),
        );

        assert_eq!(code, UNCONFIRMED, "{name}: must exit with UNCONFIRMED (3)");
        let raw = fs::read_to_string(out.join("manifest.json")).unwrap();
        assert!(
            assert_sanitized(&raw, &[]).is_ok(),
            "{name}: manifest.json leaked sensitive data:\n{raw}"
        );
        assert!(
            !raw.contains(leaked_needle),
            "{name}: raw sensitive value `{leaked_needle}` remained in manifest.json:\n{raw}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed, "{name}");
        assert_eq!(
            manifest.error.as_deref(),
            Some("UNCONFIRMED_RELEASE"),
            "{name}: UNCONFIRMED_RELEASE must be preserved"
        );
        let _ = fs::remove_dir_all(&out);
    }
}

/// #49 Defect 2: Windows permanent lock on `manifest.json` (no `FILE_SHARE_DELETE`)
/// must return non-zero (`FAILED`) and clean up `manifest.json.tmp`; a stale
/// regular `manifest.json.tmp` must recover cleanly to `Complete` and exit `0`.
#[test]
fn defect2_stale_tmp_recovers_and_windows_manifest_lock_returns_failed() {
    // 1) Stale regular `manifest.json.tmp` created before finalize -> still commits `Complete`!
    {
        let out = temp_out("defect2_stale_tmp_session");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));
        let stale_dir = out.clone();

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            move || {
                fs::write(stale_dir.join("manifest.json.tmp"), b"stale").unwrap();
                InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::TwinJoy,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    link.transport(),
                    link,
                )
            },
            open_default_recorder,
            CommandSource::Commands(vec!["wait 40".into(), "quit".into()]),
            Interrupt::default(),
        );
        assert_eq!(code, 0, "stale regular manifest.json.tmp must recover");
        assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Complete);
        assert!(!out.join("manifest.json.tmp").exists());
        let _ = fs::remove_dir_all(&out);
    }

    // 2) Windows: permanent lock on manifest.json without FILE_SHARE_DELETE ->
    //    must return FAILED (non-zero) and leave no manifest.json.tmp behind.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        let out = temp_out("defect2_win_lock_session");
        let limits = controller_limits();
        let config = base_config(out.clone(), Route::Controller, limits);
        let link = SimLink::realtime(Duration::from_millis(15));
        let lock_dir = out.clone();
        let held: Arc<Mutex<Option<fs::File>>> = Arc::new(Mutex::new(None));
        let held_for_connect = held.clone();

        let code = run_session(
            config,
            open_sim_video(VideoFault::None),
            move || {
                let file = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ)
                    .open(lock_dir.join("manifest.json"))
                    .unwrap();
                *held_for_connect.lock().unwrap() = Some(file);
                InputPort::connect_with(
                    ConnectOptions {
                        device: DeviceKind::TwinJoy,
                        port: "sim".into(),
                        route: Route::Controller,
                        limits,
                    },
                    link.transport(),
                    link,
                )
            },
            open_default_recorder,
            CommandSource::Commands(vec!["wait 40".into(), "quit".into()]),
            Interrupt::default(),
        );
        held.lock().unwrap().take();

        assert_eq!(
            code, FAILED,
            "permanent Windows manifest lock must return FAILED"
        );
        assert!(
            !out.join("manifest.json.tmp").exists(),
            "failed rename must clean up manifest.json.tmp"
        );
        let _ = fs::remove_dir_all(&out);
    }
}

/// Property (#65): Even when `Interrupt` is NOT raised (normal `quit`), key
/// release (`console.close()`) MUST complete strictly before disk finalize
/// begins and MUST NOT wait on a stalled `frames.bin` writer.
#[test]
fn release_completes_before_stalled_disk_finalize_starts() {
    struct StallAfterFirstFrame {
        inner: fs::File,
        flushes: usize,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }
    impl Write for StallAfterFirstFrame {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.flushes >= 2 {
                let (lock, cv) = &*self.gate;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
            }
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()?;
            self.flushes += 1;
            Ok(())
        }
    }

    let out = temp_out("release_before_stalled_disk");
    let limits = controller_limits();
    let mut config = base_config(out.clone(), Route::Controller, limits);
    config.slow_disk_drop_threshold = u64::MAX;
    config.finalize_timeout = Duration::from_millis(800);

    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_for_writer = gate.clone();
    let link = SimLink::realtime(Duration::from_millis(15));
    let closed_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let closed_at_for_connect = closed_at.clone();
    let watch_join: Arc<Mutex<Option<thread::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let watch_join_for_connect = watch_join.clone();

    let session_started = Instant::now();
    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        move || {
            let port = InputPort::connect_with(
                ConnectOptions {
                    device: DeviceKind::TwinJoy,
                    port: "sim".into(),
                    route: Route::Controller,
                    limits,
                },
                link.transport(),
                link,
            )?;
            let status = port.status();
            let slot = closed_at_for_connect.clone();
            *watch_join_for_connect.lock().unwrap() = Some(thread::spawn(move || {
                let mut v = status.get().version;
                while let Some(next) = status.wait_newer(v, Duration::from_secs(5)) {
                    v = next.version;
                    if matches!(next.link, input_port::status::LinkState::Ended { .. }) {
                        *slot.lock().unwrap() = Some(Instant::now());
                        break;
                    }
                }
            }));
            Ok(port)
        },
        move |dir, manifest, lim| {
            let gate = gate_for_writer.clone();
            BoundedRecorder::open_dir_with_writer(dir, manifest, lim, None, move |file| {
                Box::new(StallAfterFirstFrame {
                    inner: file,
                    flushes: 0,
                    gate,
                })
            })
        },
        CommandSource::Commands(vec!["steer 50 0 60".into(), "quit".into()]),
        Interrupt::default(),
    );
    let session_finished = Instant::now();
    if let Some(h) = watch_join.lock().unwrap().take() {
        h.join().unwrap();
    }
    let (lock, cv) = &*gate;
    *lock.lock().unwrap() = true;
    cv.notify_all();

    assert_eq!(code, FAILED);
    let closed = closed_at
        .lock()
        .unwrap()
        .expect("input port must close during teardown");
    let finalize_tail = session_finished.saturating_duration_since(closed);
    // `finalize_timeout` is 800 ms; because `console.close()` runs BEFORE
    // `finalize_recording`, at least ~600 ms of stalled finalize MUST occur
    // AFTER the input port already closed! Moving `console.close()` after
    // `finalize_recording` makes `finalize_tail` ~0 ms and fails immediately.
    assert!(
        finalize_tail >= Duration::from_millis(500),
        "input port closed too late (total={:?}, after_close={finalize_tail:?}) — \
         release must precede disk finalize!",
        session_finished.saturating_duration_since(session_started)
    );
    let manifest = read_manifest(&out).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);
    assert_eq!(manifest.error.as_deref(), Some("FINALIZE_TIMEOUT"));
    let _ = fs::remove_dir_all(&out);
}

/// Property (#65): Interrupt/close triggered before connecting skips hardware
/// connection and records an honest `Failed` (`INTERRUPTED`) manifest;
/// `console_close` events pass the export whitelist cleanly.
#[test]
fn console_close_before_connect_skips_input_and_preserves_export_whitelist() {
    // 1) Pre-connect close skips connect_input entirely.
    let out_pre = temp_out("pre_connect_close");
    let limits = controller_limits();
    let config = base_config(out_pre.clone(), Route::Controller, limits);
    let interrupt = Interrupt::default();
    interrupt.raise_close();
    let connected = Arc::new(AtomicBool::new(false));
    let connected_flag = connected.clone();
    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        move || {
            connected_flag.store(true, Ordering::SeqCst);
            panic!("connect_input must not run after pre-connect close");
        },
        open_default_recorder,
        CommandSource::Commands(vec!["steer 50 0 100".into()]),
        interrupt,
    );
    assert_eq!(code, FAILED);
    assert!(!connected.load(Ordering::SeqCst));
    let manifest = read_manifest(&out_pre).unwrap();
    assert_eq!(manifest.status, SessionStatus::Failed);
    assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"));
    let _ = fs::remove_dir_all(&out_pre);

    // 2) In-session console_close records `source: "console_close"` and passes export whitelist.
    let out_close = temp_out("in_session_console_close");
    let config = base_config(out_close.clone(), Route::Controller, limits);
    let link = SimLink::realtime(Duration::from_millis(15));
    let interrupt = Interrupt::default();
    let irq = interrupt.clone();
    let dir_watch = out_close.clone();
    let trigger = thread::spawn(move || {
        wait_for_action_accepted(&dir_watch, Duration::from_secs(3));
        thread::sleep(Duration::from_millis(50));
        irq.raise_close();
    });
    let code = run_session(
        config,
        open_sim_video(VideoFault::None),
        connect_sim_link(link, Route::Controller, limits),
        open_default_recorder,
        CommandSource::Commands(vec!["steer 50 0 2000".into()]),
        interrupt,
    );
    trigger.join().unwrap();
    assert_eq!(code, FAILED);
    let events = read_events(&out_close);
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "emergency_stop" && e["source"] == "console_close"),
        "{events:?}"
    );
    assert_export_preserves_all_events(&out_close, "in_session_console_close");
    let _ = fs::remove_dir_all(&out_close);
}
