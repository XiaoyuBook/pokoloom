#![forbid(unsafe_code)]

use input_port::{
    cli::{FAILED, Interrupt, UNCONFIRMED},
    easycon::sim::{Observed as EasyObserved, SimEasyCon},
    policy::{Button, Limits, Route},
    port::{Clock, CloseReason, Closed, ConnectError, ConnectOptions, DeviceKind, InputPort},
    session::{Fault as InputFault, StopResult},
    sim::{Injection, SimLink},
};
use pokoloom_record::{CommandSource, SessionConfig, assert_sanitized, export_action, run_session};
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
        input_backend: "sim-twinjoy",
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
    config.input_backend = "sim-easycon";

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
    let _ = fs::remove_dir_all(&out);
}
