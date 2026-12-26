#![cfg(windows)]

//! Counterexample and regression tests for Windows `CTRL_CLOSE_EVENT` /
//! `CTRL_C_EVENT` handling using real child processes attached to isolated
//! headless ConPTY pseudo-consoles (`console_shutdown::test_conpty`).
//!
//! No visible window is created, foreground focus is never taken, keyboard
//! events are never synthesized, and the parent test runner's console is
//! untouched.

use console_shutdown::test_conpty::ConPtyChild;
use input_port::{
    cli::Interrupt,
    easycon::sim::{Observed as EasyObserved, Report as EasyReport, SimEasyCon},
    policy::{Button, Limits, Route},
    port::{ConnectOptions, DeviceKind, InputPort},
    sim::{Controls, Observed as TwinObserved, SimLink},
};
use pokoloom_record::{CommandSource, SessionConfig, run_session};
use serde_json::Value;
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use video_hub::{
    BoundedRecorder, CaptureSource, RecordingLimits, SessionStatus,
    recording::read_manifest,
    synthetic::{Fault as VideoFault, SyntheticSource},
};

const BIN: &str = env!("CARGO_BIN_EXE_pokoloom-record");
const CHILD_CASE_ENV: &str = "POKO_TEST_CLOSE_CASE";
const CHILD_OUT_ENV: &str = "POKO_TEST_CLOSE_OUT";
const CHILD_REPORT_ENV: &str = "POKO_TEST_CLOSE_REPORT";

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!(
        "pokoloom_close_test_{name}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn controller_limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_millis(60_000),
        max_axis: 900,
        max_nudge: 10_000,
        mouse_gain: 240,
    }
}

fn wait_for_stdout_marker(stdout: &mut BufReader<File>, marker: &str) -> String {
    let mut all = String::new();
    while !all.contains(marker) {
        let mut line = String::new();
        let n = stdout.read_line(&mut line).unwrap();
        assert_ne!(
            n, 0,
            "child stdout closed before marker `{marker}`; got:\n{all}"
        );
        all.push_str(&line);
    }
    all
}

/// Child entry point invoked inside an isolated hidden ConPTY console when
/// `POKO_TEST_CLOSE_CASE` is set. Does nothing during normal test discovery.
#[test]
fn child_entry() {
    let Ok(case) = env::var(CHILD_CASE_ENV) else {
        return;
    };
    let out_dir = PathBuf::from(env::var(CHILD_OUT_ENV).unwrap());
    let report_path = PathBuf::from(env::var(CHILD_REPORT_ENV).unwrap());
    run_child_case(&case, &out_dir, &report_path);
}

fn run_child_case(case: &str, out_dir: &Path, report_path: &Path) {
    if case == "d_wait_cap" {
        let (interrupt, _guard) =
            Interrupt::install_with_wait_limit(Duration::from_millis(120)).expect("install");
        let _ = writeln!(io::stdout(), "READY_WAIT_CAP");
        let _ = io::stdout().flush();
        while !interrupt.is_raised() {
            thread::sleep(Duration::from_millis(5));
        }
        // Intentionally never finish: the close handler must hit its 120 ms wait
        // cap and return to the OS so Windows terminates the process promptly.
        loop {
            thread::sleep(Duration::from_secs(10));
        }
    }

    let (interrupt, shutdown_guard) = Interrupt::install().expect("install interrupt");
    let limits = controller_limits();
    let open_video = |generation| {
        SyntheticSource::color_bars("synthetic", generation, 32, 24, 60, VideoFault::None)
            .map(|s| Box::new(s) as Box<dyn CaptureSource>)
            .map_err(|e| e.to_string())
    };

    match case {
        "a_twinjoy" => {
            let link = SimLink::realtime(Duration::from_millis(15));
            let observer_link = link.clone();
            let watcher = thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    let active = observer_link.with_device(|d| {
                        d.trace()
                            .iter()
                            .any(|obs| matches!(obs, TwinObserved::Dual(c) if c.stick != (0, 0)))
                    });
                    if active {
                        let _ = writeln!(io::stdout(), "READY_ACTIVE");
                        let _ = io::stdout().flush();
                        return true;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                false
            });

            let config = SessionConfig {
                out: out_dir.to_path_buf(),
                route: Route::Controller,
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
            };
            let link_for_connect = link.clone();
            let code = run_session(
                config,
                open_video,
                move || {
                    InputPort::connect_with(
                        ConnectOptions {
                            device: DeviceKind::TwinJoy,
                            port: "sim".into(),
                            route: Route::Controller,
                            limits,
                        },
                        link_for_connect.transport(),
                        link_for_connect,
                    )
                },
                |dir, manifest, lim| BoundedRecorder::open_dir(dir, manifest, lim, None),
                CommandSource::Commands(vec!["steer 500 0 60000".into()]),
                interrupt,
            );
            let saw_active = watcher.join().unwrap();
            let (last_neutral, last_obs) = link.with_device(|d| {
                let last = d.trace().last().copied();
                let neutral = matches!(
                    last,
                    Some(TwinObserved::Center)
                        | Some(TwinObserved::Dual(Controls {
                            key: None,
                            stick: (0, 0)
                        }))
                );
                (neutral, format!("{last:?}"))
            });
            let report = serde_json::json!({
                "code": code,
                "saw_active": saw_active,
                "last_neutral": last_neutral,
                "last_obs": last_obs,
            });
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        "a_easycon" => {
            let link = SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
            let observer_link = link.clone();
            let watcher = thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    let active = observer_link.with_device(|d| {
                        d.trace().iter().any(|(_, obs)| {
                            matches!(obs, EasyObserved::Applied(r) if *r != EasyReport::NEUTRAL)
                        })
                    });
                    if active {
                        let _ = writeln!(io::stdout(), "READY_ACTIVE");
                        let _ = io::stdout().flush();
                        return true;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                false
            });

            let config = SessionConfig {
                out: out_dir.to_path_buf(),
                route: Route::Controller,
                limits,
                device: DeviceKind::EasyCon,
                real_device: false,
                video_backend: "synthetic",
                requested_video: Some((32, 24, 60)),
                commit: "testcommit".into(),
                interactive: false,
                first_frame_timeout: Duration::from_secs(2),
                slow_disk_drop_threshold: 30,
                finalize_timeout: Duration::from_secs(2),
                recording_limits: RecordingLimits::default(),
            };
            let link_for_connect = link.clone();
            let code = run_session(
                config,
                open_video,
                move || {
                    InputPort::connect_with(
                        ConnectOptions {
                            device: DeviceKind::EasyCon,
                            port: "sim".into(),
                            route: Route::Controller,
                            limits,
                        },
                        link_for_connect.transport(),
                        link_for_connect,
                    )
                },
                |dir, manifest, lim| BoundedRecorder::open_dir(dir, manifest, lim, None),
                CommandSource::Commands(vec!["steer 500 0 60000".into()]),
                interrupt,
            );
            let saw_active = watcher.join().unwrap();
            let (last_neutral, report_neutral, last_obs) = link.with_device(|d| {
                let last = d.trace().last().map(|(_, obs)| *obs);
                let neutral =
                    matches!(last, Some(EasyObserved::Applied(r)) if r == EasyReport::NEUTRAL);
                (
                    neutral,
                    d.report() == EasyReport::NEUTRAL,
                    format!("{last:?}"),
                )
            });
            let report = serde_json::json!({
                "code": code,
                "saw_active": saw_active,
                "last_neutral": last_neutral && report_neutral,
                "last_obs": last_obs,
            });
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        "b_finalize" => {
            struct SlowFinalFlush {
                inner: File,
                wrote_since_flush: bool,
                signaled: bool,
            }
            impl Write for SlowFinalFlush {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.wrote_since_flush = true;
                    self.inner.write(buf)
                }
                fn flush(&mut self) -> io::Result<()> {
                    self.inner.flush()?;
                    if !self.wrote_since_flush && !self.signaled {
                        self.signaled = true;
                        let _ = writeln!(io::stdout(), "READY_FINALIZING");
                        let _ = io::stdout().flush();
                        thread::sleep(Duration::from_millis(250));
                    }
                    self.wrote_since_flush = false;
                    Ok(())
                }
            }
            let link = SimLink::realtime(Duration::from_millis(15));
            let config = SessionConfig {
                out: out_dir.to_path_buf(),
                route: Route::Controller,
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
            };
            let code = run_session(
                config,
                open_video,
                move || {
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
                |dir, manifest, lim| {
                    BoundedRecorder::open_dir_with_writer(dir, manifest, lim, None, |file| {
                        Box::new(SlowFinalFlush {
                            inner: file,
                            wrote_since_flush: false,
                            signaled: false,
                        })
                    })
                },
                CommandSource::Commands(vec!["steer 100 0 80".into(), "quit".into()]),
                interrupt,
            );
            let report = serde_json::json!({ "code": code });
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        "c_stalled_easycon" | "c_stalled_twinjoy" | "c_stalled_manifest_blocked" => {
            struct StallAfterFirstFrame {
                inner: File,
                flushes: usize,
                stalled: Arc<AtomicBool>,
                gate: Arc<(Mutex<bool>, Condvar)>,
            }
            impl Write for StallAfterFirstFrame {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    if self.flushes >= 2 {
                        self.stalled.store(true, Ordering::Release);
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
            let stalled = Arc::new(AtomicBool::new(false));
            let stalled_for_watch = stalled.clone();
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            let gate_for_writer = gate.clone();
            let finalize_ms: u64 = 900;

            let (code, saw_active, last_neutral, last_obs, release_ms) = if case
                == "c_stalled_twinjoy"
            {
                let link = SimLink::realtime(Duration::from_millis(15));
                let observer_link = link.clone();
                let irq_watch = interrupt.clone();
                let watcher = thread::spawn(move || {
                    let start = Instant::now();
                    let mut saw_active = false;
                    while start.elapsed() < Duration::from_secs(5) {
                        let active = observer_link.with_device(|d| {
                            d.trace().iter().any(
                                |obs| matches!(obs, TwinObserved::Dual(c) if c.stick != (0, 0)),
                            )
                        });
                        if active && stalled_for_watch.load(Ordering::Acquire) {
                            saw_active = true;
                            let _ = writeln!(io::stdout(), "READY_STALLED_ACTIVE");
                            let _ = io::stdout().flush();
                            break;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    if !saw_active {
                        return (false, u64::MAX);
                    }
                    // Poll when neutral is observed after close arrives to prove
                    // release happens BEFORE disk finalize times out.
                    let wait_rel = Instant::now();
                    while wait_rel.elapsed() < Duration::from_secs(5) {
                        if let Some(close_at) = irq_watch.close_started_at() {
                            let neutral_now = observer_link.with_device(|d| {
                                matches!(
                                    d.trace().last(),
                                    Some(TwinObserved::Center)
                                        | Some(TwinObserved::Dual(Controls {
                                            key: None,
                                            stick: (0, 0)
                                        }))
                                )
                            });
                            if neutral_now {
                                return (true, close_at.elapsed().as_millis() as u64);
                            }
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    (true, u64::MAX)
                });
                let config = SessionConfig {
                    out: out_dir.to_path_buf(),
                    route: Route::Controller,
                    limits,
                    device: DeviceKind::TwinJoy,
                    real_device: false,
                    video_backend: "synthetic",
                    requested_video: Some((32, 24, 60)),
                    commit: "testcommit".into(),
                    interactive: false,
                    first_frame_timeout: Duration::from_secs(2),
                    slow_disk_drop_threshold: u64::MAX,
                    finalize_timeout: Duration::from_millis(finalize_ms),
                    recording_limits: RecordingLimits::default(),
                };
                let link_for_connect = link.clone();
                let code = run_session(
                    config,
                    open_video,
                    move || {
                        InputPort::connect_with(
                            ConnectOptions {
                                device: DeviceKind::TwinJoy,
                                port: "sim".into(),
                                route: Route::Controller,
                                limits,
                            },
                            link_for_connect.transport(),
                            link_for_connect,
                        )
                    },
                    move |dir, manifest, lim| {
                        let stalled = stalled.clone();
                        let gate = gate_for_writer.clone();
                        BoundedRecorder::open_dir_with_writer(
                            dir,
                            manifest,
                            lim,
                            None,
                            move |file| {
                                Box::new(StallAfterFirstFrame {
                                    inner: file,
                                    flushes: 0,
                                    stalled,
                                    gate,
                                })
                            },
                        )
                    },
                    CommandSource::Commands(vec!["steer 500 0 60000".into()]),
                    interrupt,
                );
                let (saw_active, release_ms) = watcher.join().unwrap();
                let (last_neutral, last_obs) = link.with_device(|d| {
                    let last = d.trace().last().copied();
                    let neutral = matches!(
                        last,
                        Some(TwinObserved::Center)
                            | Some(TwinObserved::Dual(Controls {
                                key: None,
                                stick: (0, 0)
                            }))
                    );
                    (neutral, format!("{last:?}"))
                });
                (code, saw_active, last_neutral, last_obs, release_ms)
            } else {
                let link =
                    SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(15)));
                let observer_link = link.clone();
                let irq_watch = interrupt.clone();
                let block_manifest = case == "c_stalled_manifest_blocked";
                let out_for_block = out_dir.to_path_buf();
                let watcher = thread::spawn(move || {
                    let start = Instant::now();
                    let mut saw_active = false;
                    while start.elapsed() < Duration::from_secs(5) {
                        let active = observer_link.with_device(|d| {
                                d.trace().iter().any(|(_, obs)| {
                                    matches!(obs, EasyObserved::Applied(r) if *r != EasyReport::NEUTRAL)
                                })
                            });
                        if active && stalled_for_watch.load(Ordering::Acquire) {
                            if block_manifest {
                                // Create a directory at `manifest.json.tmp` so
                                // final manifest commit cannot overwrite `recording`.
                                let _ = fs::create_dir(out_for_block.join("manifest.json.tmp"));
                            }
                            saw_active = true;
                            let _ = writeln!(io::stdout(), "READY_STALLED_ACTIVE");
                            let _ = io::stdout().flush();
                            break;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    if !saw_active {
                        return (false, u64::MAX);
                    }
                    let wait_rel = Instant::now();
                    while wait_rel.elapsed() < Duration::from_secs(5) {
                        if let Some(close_at) = irq_watch.close_started_at() {
                            let neutral_now = observer_link.with_device(|d| {
                                d.report() == EasyReport::NEUTRAL
                                    && matches!(
                                        d.trace().last().map(|(_, obs)| *obs),
                                        Some(EasyObserved::Applied(r)) if r == EasyReport::NEUTRAL
                                    )
                            });
                            if neutral_now {
                                return (true, close_at.elapsed().as_millis() as u64);
                            }
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    (true, u64::MAX)
                });
                let config = SessionConfig {
                    out: out_dir.to_path_buf(),
                    route: Route::Controller,
                    limits,
                    device: DeviceKind::EasyCon,
                    real_device: false,
                    video_backend: "synthetic",
                    requested_video: Some((32, 24, 60)),
                    commit: "testcommit".into(),
                    interactive: false,
                    first_frame_timeout: Duration::from_secs(2),
                    slow_disk_drop_threshold: u64::MAX,
                    finalize_timeout: Duration::from_millis(finalize_ms),
                    recording_limits: RecordingLimits::default(),
                };
                let link_for_connect = link.clone();
                let code = run_session(
                    config,
                    open_video,
                    move || {
                        InputPort::connect_with(
                            ConnectOptions {
                                device: DeviceKind::EasyCon,
                                port: "sim".into(),
                                route: Route::Controller,
                                limits,
                            },
                            link_for_connect.transport(),
                            link_for_connect,
                        )
                    },
                    move |dir, manifest, lim| {
                        let stalled = stalled.clone();
                        let gate = gate_for_writer.clone();
                        BoundedRecorder::open_dir_with_writer(
                            dir,
                            manifest,
                            lim,
                            None,
                            move |file| {
                                Box::new(StallAfterFirstFrame {
                                    inner: file,
                                    flushes: 0,
                                    stalled,
                                    gate,
                                })
                            },
                        )
                    },
                    CommandSource::Commands(vec!["steer 500 0 60000".into()]),
                    interrupt,
                );
                let (saw_active, release_ms) = watcher.join().unwrap();
                let (last_neutral, report_neutral, last_obs) = link.with_device(|d| {
                    let last = d.trace().last().map(|(_, obs)| *obs);
                    let neutral =
                        matches!(last, Some(EasyObserved::Applied(r)) if r == EasyReport::NEUTRAL);
                    (
                        neutral,
                        d.report() == EasyReport::NEUTRAL,
                        format!("{last:?}"),
                    )
                });
                (
                    code,
                    saw_active,
                    last_neutral && report_neutral,
                    last_obs,
                    release_ms,
                )
            };

            let report = serde_json::json!({
                "code": code,
                "saw_active": saw_active,
                "last_neutral": last_neutral,
                "last_obs": last_obs,
                "release_ms": release_ms,
                "finalize_ms": finalize_ms,
            });
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        other => panic!("unknown case: {other}"),
    }

    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    shutdown_guard.finish();
}

fn spawn_self_case(case: &str, out_dir: &Path, report_path: &Path) -> ConPtyChild {
    let exe = env::current_exe().unwrap();
    ConPtyChild::spawn(
        &exe,
        &["--exact", "child_entry", "--nocapture"],
        &[
            (CHILD_CASE_ENV, case),
            (CHILD_OUT_ENV, out_dir.to_str().unwrap()),
            (CHILD_REPORT_ENV, report_path.to_str().unwrap()),
        ],
    )
    .unwrap()
}

#[test]
fn repro_a_console_close_during_held_action_neutralizes_twinjoy_and_easycon() {
    for case in ["a_twinjoy", "a_easycon"] {
        let root = temp_dir(case);
        let out = root.join("rec");
        let report_path = root.join("report.json");
        let mut child = spawn_self_case(case, &out, &report_path);
        let mut stdout = BufReader::new(child.stdout.take().unwrap());

        let seen = wait_for_stdout_marker(&mut stdout, "READY_ACTIVE");
        let closed_at = Instant::now();
        child.trigger_console_close();

        let exit_code = child.wait_exit(Duration::from_secs(6));
        let elapsed = closed_at.elapsed();
        assert!(
            exit_code.is_some(),
            "{case}: child did not exit after CTRL_CLOSE_EVENT; stdout:\n{seen}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "{case}: child exceeded 5s OS close limit ({elapsed:?})"
        );

        let report_text = fs::read_to_string(&report_path).unwrap_or_else(|e| {
            panic!(
                "{case}: child died in {elapsed:?} before writing completion report ({e}); \
                 manifest={:?}",
                fs::read_to_string(out.join("manifest.json"))
            )
        });
        let report: Value = serde_json::from_str(&report_text).unwrap();
        assert_eq!(report["saw_active"], true, "{case}: {report}");
        assert_eq!(
            report["last_neutral"], true,
            "{case}: simulated device last observed state was NOT neutral: {report}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_ne!(
            manifest.status,
            SessionStatus::Recording,
            "{case}: manifest stayed Recording"
        );
        assert_eq!(manifest.status, SessionStatus::Failed, "{case}");
        assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"), "{case}");
        let events = fs::read_to_string(out.join("events.jsonl")).unwrap();
        assert!(
            events.contains("\"console_close\""),
            "{case}: expected console_close emergency_stop source in {events}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn repro_b_console_close_during_finalize_reaches_terminal_manifest() {
    let root = temp_dir("b_finalize");
    let out = root.join("rec");
    let report_path = root.join("report.json");
    let mut child = spawn_self_case("b_finalize", &out, &report_path);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let seen = wait_for_stdout_marker(&mut stdout, "READY_FINALIZING");
    let closed_at = Instant::now();
    child.trigger_console_close();

    let exit_code = child.wait_exit(Duration::from_secs(6));
    let elapsed = closed_at.elapsed();
    assert!(
        exit_code.is_some(),
        "b_finalize: child did not exit after CTRL_CLOSE_EVENT; stdout:\n{seen}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "b_finalize: child exceeded 5s OS close limit ({elapsed:?})"
    );
    let manifest = read_manifest(&out).unwrap();
    assert_ne!(
        manifest.status,
        SessionStatus::Recording,
        "b_finalize: manifest remained stuck at Recording after close in {elapsed:?}"
    );
    assert_eq!(manifest.status, SessionStatus::Complete);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn repro_c_console_close_with_stalled_disk_releases_first_and_marks_incomplete() {
    for (case, expected_status) in [
        ("c_stalled_twinjoy", SessionStatus::Failed),
        ("c_stalled_easycon", SessionStatus::Failed),
        ("c_stalled_manifest_blocked", SessionStatus::Recording),
    ] {
        let root = temp_dir(case);
        let out = root.join("rec");
        let report_path = root.join("report.json");
        let mut child = spawn_self_case(case, &out, &report_path);
        let mut stdout = BufReader::new(child.stdout.take().unwrap());

        let seen = wait_for_stdout_marker(&mut stdout, "READY_STALLED_ACTIVE");
        let closed_at = Instant::now();
        child.trigger_console_close();

        // Wait for the release report line BEFORE finalize finishes: moving
        // `console.close()` after disk finalize would delay this past `finalize_ms`.
        let post_close_out = wait_for_stdout_marker(&mut stdout, "线程已停止发令");
        let report_elapsed = closed_at.elapsed();

        let exit_code = child.wait_exit(Duration::from_secs(6));
        let elapsed = closed_at.elapsed();
        assert!(
            exit_code.is_some(),
            "{case}: child did not exit within 6s; stdout:\n{seen}{post_close_out}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "{case}: child exceeded 5s OS close limit ({elapsed:?})"
        );
        let report_text = fs::read_to_string(&report_path).unwrap_or_else(|e| {
            panic!(
                "{case}: child died in {elapsed:?} before finishing release/teardown ({e}); \
                 manifest={:?}",
                fs::read_to_string(out.join("manifest.json"))
            )
        });
        let report: Value = serde_json::from_str(&report_text).unwrap();
        assert_eq!(report["saw_active"], true, "{case}: {report}");
        assert_eq!(
            report["last_neutral"], true,
            "{case}: simulated device was NOT neutralized: {report}"
        );
        // Key release AND its terminal report MUST complete strictly before the
        // 900 ms disk finalize timeout (catches moving release after disk write).
        let release_ms = report["release_ms"].as_u64().unwrap();
        let finalize_ms = report["finalize_ms"].as_u64().unwrap();
        assert!(
            release_ms < finalize_ms && (report_elapsed.as_millis() as u64) < finalize_ms,
            "{case}: release_ms={release_ms}, report_elapsed={report_elapsed:?}, \
             finalize_ms={finalize_ms} — release must finish BEFORE disk finalize!"
        );
        let events = fs::read_to_string(out.join("events.jsonl")).unwrap();
        assert!(
            events.contains("\"connection_closed\""),
            "{case}: expected connection_closed event: {events}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_ne!(
            manifest.status,
            SessionStatus::Complete,
            "{case}: recording must NEVER show Complete when disk stalled"
        );
        assert_eq!(manifest.status, expected_status, "{case}");
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn close_handler_wait_cap_bounds_stuck_child_process() {
    let root = temp_dir("d_wait_cap");
    let out = root.join("rec");
    let report_path = root.join("report.json");
    let mut child = spawn_self_case("d_wait_cap", &out, &report_path);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let _ = wait_for_stdout_marker(&mut stdout, "READY_WAIT_CAP");
    let closed_at = Instant::now();
    child.trigger_console_close();

    // With a 120 ms wait limit on a permanently stuck child, the close handler
    // must return promptly (well under Windows's 5 s OS kill timeout).
    let exit_code = child.wait_exit(Duration::from_secs(3));
    let elapsed = closed_at.elapsed();
    assert!(
        exit_code.is_some(),
        "stuck child did not exit within wait cap ({elapsed:?})"
    );
    assert!(
        elapsed >= Duration::from_millis(80),
        "close handler returned too early ({elapsed:?}), ignoring wait cap"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "close handler failed to enforce 120 ms wait cap ({elapsed:?})"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn real_pokoloom_record_cli_handles_close_ctrl_c_and_save_prompts() {
    let limits_args = [
        "--sim",
        "--route",
        "controller",
        "--place-button",
        "A",
        "--place-hold-ms",
        "45",
        "--max-move-ms",
        "60000",
        "--max-axis",
        "900",
        "--max-nudge",
        "10000",
        "--mouse-gain",
        "240",
    ];

    // 1) Clean run: prints release result, then "正在保存录像，请勿关闭窗口", then "录像已保存".
    {
        let root = temp_dir("cli_prompts_ok");
        let out = root.join("rec");
        let mut args = vec!["record", "--out", out.to_str().unwrap()];
        args.extend(limits_args);
        args.extend(["--command", "steer 100 0 80", "--command", "quit"]);
        let mut child = ConPtyChild::spawn(Path::new(BIN), &args, &[]).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut text = String::new();
        stdout.read_to_string(&mut text).unwrap();
        assert_eq!(child.wait_exit(Duration::from_secs(6)), Some(0), "{text}");
        let idx_release = text
            .find("线程已停止发令；固件已处理松键")
            .unwrap_or_else(|| panic!("missing release line: {text}"));
        let idx_saving = text
            .find("正在保存录像，请勿关闭窗口")
            .unwrap_or_else(|| panic!("missing saving prompt: {text}"));
        let idx_saved = text
            .find("录像已保存")
            .unwrap_or_else(|| panic!("missing saved confirmation: {text}"));
        assert!(idx_release < idx_saving && idx_saving < idx_saved, "{text}");
        assert_eq!(read_manifest(&out).unwrap().status, SessionStatus::Complete);
        let _ = fs::remove_dir_all(&root);
    }

    // 2) CTRL_C_EVENT during held action preserves existing behavior and exit code 1.
    {
        let root = temp_dir("cli_ctrl_c");
        let out = root.join("rec");
        let mut args = vec!["record", "--out", out.to_str().unwrap()];
        args.extend(limits_args);
        let mut child = ConPtyChild::spawn(Path::new(BIN), &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stderr = child.stderr.take().unwrap();
        stdin.write_all(b"steer 100 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_for_stdout_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        child.send_ctrl_c().unwrap();
        stdout.read_to_string(&mut text).unwrap();
        let mut err_text = String::new();
        stderr.read_to_string(&mut err_text).unwrap();
        assert_eq!(
            child.wait_exit(Duration::from_secs(6)),
            Some(1),
            "stdout={text}\nstderr={err_text}"
        );
        assert!(text.contains("动作 1：被中断"), "{text}");
        assert!(text.contains("线程已停止发令；固件已处理松键"), "{text}");
        assert!(text.contains("正在保存录像，请勿关闭窗口"), "{text}");
        assert!(err_text.contains("录像不完整"), "{err_text}");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"));
        let events = fs::read_to_string(out.join("events.jsonl")).unwrap();
        assert!(events.contains("\"ctrl_c\""), "{events}");
        let _ = fs::remove_dir_all(&root);
    }

    // 3) CTRL_C_EVENT immediately followed by CTRL_CLOSE_EVENT still finalizes cleanly.
    {
        let root = temp_dir("cli_ctrl_c_then_close");
        let out = root.join("rec");
        let mut args = vec!["record", "--out", out.to_str().unwrap()];
        args.extend(limits_args);
        let mut child = ConPtyChild::spawn(Path::new(BIN), &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 100 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_for_stdout_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        child.send_ctrl_c().unwrap();
        thread::sleep(Duration::from_millis(10));
        child.trigger_console_close();
        stdout.read_to_string(&mut text).unwrap();
        assert!(child.wait_exit(Duration::from_secs(6)).is_some(), "{text}");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"));
        let _ = fs::remove_dir_all(&root);
    }

    // 4) Real pokoloom-record binary with TwinJoy and EasyCon on CTRL_CLOSE_EVENT.
    for (device, expected_release) in [
        ("twinjoy", "线程已停止发令；固件已处理松键"),
        ("easycon", "线程已停止发令；松键已写入串口，固件未确认"),
    ] {
        let root = temp_dir(&format!("cli_close_{device}"));
        let out = root.join("rec");
        let mut args = vec!["record", "--out", out.to_str().unwrap(), "--device", device];
        args.extend(limits_args);
        let mut child = ConPtyChild::spawn(Path::new(BIN), &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 500 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_for_stdout_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        let closed_at = Instant::now();
        child.trigger_console_close();
        stdout.read_to_string(&mut text).unwrap();
        assert!(
            child.wait_exit(Duration::from_secs(6)).is_some(),
            "{device}: {text}"
        );
        assert!(
            closed_at.elapsed() < Duration::from_secs(5),
            "{device}: close exceeded 5s"
        );
        assert!(text.contains("动作 1：被中断"), "{device}: {text}");
        assert!(text.contains(expected_release), "{device}: {text}");
        assert!(
            text.contains("正在保存录像，请勿关闭窗口"),
            "{device}: {text}"
        );
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed, "{device}");
        assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"), "{device}");
        let _ = fs::remove_dir_all(&root);
    }

    // 5) Duplicate CTRL_C_EVENT during action stays clean with exit code 1.
    {
        let root = temp_dir("cli_dup_ctrl_c");
        let out = root.join("rec");
        let mut args = vec!["record", "--out", out.to_str().unwrap()];
        args.extend(limits_args);
        let mut child = ConPtyChild::spawn(Path::new(BIN), &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 100 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_for_stdout_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        child.send_ctrl_c().unwrap();
        child.send_ctrl_c().unwrap();
        stdout.read_to_string(&mut text).unwrap();
        assert_eq!(child.wait_exit(Duration::from_secs(6)), Some(1), "{text}");
        let manifest = read_manifest(&out).unwrap();
        assert_eq!(manifest.status, SessionStatus::Failed);
        assert_eq!(manifest.error.as_deref(), Some("INTERRUPTED"));
        let _ = fs::remove_dir_all(&root);
    }
}
