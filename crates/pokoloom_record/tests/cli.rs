#![forbid(unsafe_code)]

use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_pokoloom-record");
const LIMITS: &str = "--sim --route controller --place-button A --place-hold-ms 45 \
    --max-move-ms 60000 --max-axis 100 --max-nudge 10000 --mouse-gain 240";

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_record_cli_{name}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn cli_stop_interrupts_running_steer_promptly() {
    let out = temp_dir("stop_interrupt");
    let mut child = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&out)
        .args(LIMITS.split_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdin.write_all(b"steer 50 0 60000\n").unwrap();
    stdin.flush().unwrap();

    let mut text = String::new();
    while !text.contains("动作 1：已受理，等待执行") {
        assert_ne!(stdout.read_line(&mut text).unwrap(), 0, "{text}");
    }
    let started = Instant::now();
    stdin.write_all(b"stop\ntap-place\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);
    stdout.read_to_string(&mut text).unwrap();

    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "CLI stop took too long: {:?}",
        started.elapsed()
    );
    assert!(text.contains("动作 1：被中断"), "{text}");
    assert!(!text.contains("动作 2"), "{text}");

    let _ = fs::remove_dir_all(&out);
}

#[test]
fn cli_rejected_command_stops_script_and_com7_does_not_fault_event_log() {
    let out = temp_dir("rejected_script");
    let output = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&out)
        .args(LIMITS.split_whitespace())
        .args(["--command", "steer 500 0 300", "--command", "tap-place"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["status"], "failed");
    assert_eq!(manifest["error"], "COMMAND_REJECTED");
    let events = fs::read_to_string(out.join("events.jsonl")).unwrap();
    assert!(!events.contains("tap-place"));
    let _ = fs::remove_dir_all(&out);

    let out_com = temp_dir("com7_cmd");
    let output = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&out_com)
        .args(LIMITS.split_whitespace())
        .args(["--command", "COM7"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(out_com.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["error"], "COMMAND_REJECTED");
    let events = fs::read_to_string(out_com.join("events.jsonl")).unwrap();
    assert!(!events.contains("COM7"));
    let _ = fs::remove_dir_all(&out_com);
}

#[test]
fn cli_record_and_export_with_relative_out_name_succeeds() {
    let workspace = temp_dir("rel_export_ws");
    fs::create_dir_all(&workspace).unwrap();
    let rec = workspace.join("rec");

    let rec_out = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&rec)
        .args(LIMITS.split_whitespace())
        .args([
            "--command",
            "steer 50 0 80",
            "--command",
            "wait 60",
            "--command",
            "tap-place",
            "--command",
            "wait 60",
        ])
        .output()
        .unwrap();
    assert_eq!(
        rec_out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&rec_out.stdout),
        String::from_utf8_lossy(&rec_out.stderr)
    );

    // P2 #1 counterexample: `--out out` inside cwd.
    let exp_out = Command::new(BIN)
        .current_dir(&workspace)
        .args([
            "export",
            "--recording",
            rec.to_str().unwrap(),
            "--action",
            "1",
            "--out",
            "out",
        ])
        .output()
        .unwrap();
    assert_eq!(
        exp_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&exp_out.stderr)
    );
    let out_dir = workspace.join("out");
    let timeline = fs::read_to_string(out_dir.join("timeline.jsonl")).unwrap();
    let mut frame_count = 0usize;
    for line in timeline.lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["timeline_kind"] == "frame" {
            frame_count += 1;
            let rel = row["image_file"].as_str().unwrap();
            assert!(out_dir.join(rel).is_file(), "missing {rel}");
        }
    }
    assert!(frame_count > 0);
    let rec_manifest: Value =
        serde_json::from_str(&fs::read_to_string(rec.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(rec_manifest["conditions"]["input_backend"], "sim-twinjoy");
    let _ = fs::remove_dir_all(&workspace);
}

#[test]
fn cli_easycon_record_and_export_by_action_succeeds() {
    let workspace = temp_dir("easycon_cli_ws");
    fs::create_dir_all(&workspace).unwrap();
    let rec = workspace.join("rec");

    let rec_out = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&rec)
        .args(["--sim", "--device", "easycon"])
        .args(
            "--route controller --place-button A --place-hold-ms 45 \
             --max-move-ms 2000 --max-axis 900 --max-nudge 10000 --mouse-gain 240"
                .split_whitespace(),
        )
        .args([
            "--command",
            "status",
            "--command",
            "steer 500 0 80",
            "--command",
            "wait 60",
            "--command",
            "tap-place",
            "--command",
            "wait 60",
            "--command",
            "quit",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&rec_out.stdout);
    let stderr = String::from_utf8_lossy(&rec_out.stderr);
    assert_eq!(
        rec_out.status.code(),
        Some(0),
        "stdout={stdout} stderr={stderr}"
    );
    assert!(stdout.contains("EasyCon"), "{stdout}");
    assert!(stdout.contains("不会自动松键"), "{stdout}");
    assert!(stdout.contains("松键已写入串口，固件未确认"), "{stdout}");
    assert!(!stdout.contains("固件已处理"), "{stdout}");

    let rec_manifest: Value =
        serde_json::from_str(&fs::read_to_string(rec.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(rec_manifest["status"], "complete");
    assert_eq!(rec_manifest["conditions"]["input_backend"], "sim-easycon");
    assert_eq!(rec_manifest["conditions"]["input_route"], "controller");

    let events: Vec<Value> = fs::read_to_string(rec.join("events.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let receipts: Vec<&Value> = events
        .iter()
        .filter(|e| e["kind"] == "action_receipt")
        .collect();
    assert_eq!(receipts.len(), 2, "{receipts:?}");
    for r in &receipts {
        assert_eq!(r["outcome"], "completed");
        assert_eq!(r["release"], "host_written");
        assert!(r["params"].is_object());
        assert!(r["active_at_ms"].as_u64().is_some());
        assert!(r["release_at_ms"].as_u64().is_some());
    }

    for action in ["1", "2"] {
        let out_name = format!("exp-{action}");
        let exp_out = Command::new(BIN)
            .current_dir(&workspace)
            .args([
                "export",
                "--recording",
                rec.to_str().unwrap(),
                "--action",
                action,
                "--out",
                &out_name,
            ])
            .output()
            .unwrap();
        assert_eq!(
            exp_out.status.code(),
            Some(0),
            "action {action} stderr={}",
            String::from_utf8_lossy(&exp_out.stderr)
        );
        let exp_dir = workspace.join(&out_name);
        let summary = fs::read_to_string(exp_dir.join("summary.txt")).unwrap();
        assert!(summary.contains("STATUS: COMPLETE"), "{summary}");
        assert!(
            summary.contains("ANCHOR_SOURCE: active_written"),
            "{summary}"
        );
        let timeline = fs::read_to_string(exp_dir.join("timeline.jsonl")).unwrap();
        let mut frame_count = 0usize;
        for line in timeline.lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            if row["timeline_kind"] == "frame" {
                frame_count += 1;
                let rel = row["image_file"].as_str().unwrap();
                assert!(exp_dir.join(rel).is_file(), "missing {rel}");
            }
        }
        assert!(frame_count > 0);
    }

    let _ = fs::remove_dir_all(&workspace);
}

#[test]
fn cli_easycon_stop_interrupts_running_steer_promptly() {
    let out = temp_dir("easycon_stop_interrupt");
    let mut child = Command::new(BIN)
        .arg("record")
        .arg("--out")
        .arg(&out)
        .args(["--sim", "--device", "easycon"])
        .args(
            "--route controller --place-button A --place-hold-ms 45 \
             --max-move-ms 60000 --max-axis 900 --max-nudge 10000 --mouse-gain 240"
                .split_whitespace(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdin.write_all(b"steer 500 0 60000\n").unwrap();
    stdin.flush().unwrap();

    let mut text = String::new();
    while !text.contains("动作 1：已受理，等待执行") {
        assert_ne!(stdout.read_line(&mut text).unwrap(), 0, "{text}");
    }
    let started = Instant::now();
    stdin.write_all(b"stop\ntap-place\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);
    stdout.read_to_string(&mut text).unwrap();

    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "EasyCon CLI stop took too long: {:?}",
        started.elapsed()
    );
    assert!(text.contains("动作 1：被中断"), "{text}");
    assert!(text.contains("松键已写入串口，固件未确认"), "{text}");
    assert!(!text.contains("固件已处理"), "{text}");
    assert!(!text.contains("动作 2"), "{text}");

    let _ = fs::remove_dir_all(&out);
}

#[test]
fn cli_easycon_rejects_mouse_route_and_short_limits_before_connecting() {
    let real_port = if cfg!(windows) { "COM99" } else { "ttyUSB99" };
    let cases: Vec<Vec<&str>> = vec![
        vec![
            "record",
            "--sim",
            "--device",
            "easycon",
            "--route",
            "mouse",
            "--place-button",
            "R",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "900",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
        vec![
            "record",
            "--port",
            real_port,
            "--confirm-real-device",
            "--device",
            "easycon",
            "--route",
            "mouse",
            "--place-button",
            "R",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "900",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
        vec![
            "record",
            "--sim",
            "--device",
            "easycon",
            "--route",
            "controller",
            "--place-button",
            "A",
            "--place-hold-ms",
            "44",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "900",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
        vec![
            "record",
            "--sim",
            "--device",
            "easycon",
            "--route",
            "controller",
            "--place-button",
            "A",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "44",
            "--max-axis",
            "900",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
    ];
    for (idx, args) in cases.iter().enumerate() {
        let out = temp_dir(&format!("easycon_reject_{idx}"));
        let output = Command::new(BIN)
            .args(args)
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(2),
            "case {idx}: stdout={stdout} stderr={stderr}"
        );
        assert!(
            !stdout.contains("正在连接"),
            "case {idx} must reject before connecting: {stdout}"
        );
        assert!(
            !out.exists(),
            "case {idx} must not create recording dir before validation"
        );
    }
}

#[test]
fn cli_rejects_missing_or_out_of_range_limits_without_echoing_secrets() {
    let secret = "SECRET_PORT_XYZ";
    for args in [
        vec!["record", "--sim"],
        vec![
            "record",
            "--sim",
            "--route",
            "controller",
            "--place-button",
            "9",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "100",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
        vec![
            "record",
            "--sim",
            "--route",
            "controller",
            "--place-button",
            "A",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "65636",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
        vec![
            "record",
            "--port",
            secret,
            "--confirm-real-device",
            "--route",
            "controller",
            "--place-button",
            "A",
            "--place-hold-ms",
            "45",
            "--max-move-ms",
            "2000",
            "--max-axis",
            "100",
            "--max-nudge",
            "10000",
            "--mouse-gain",
            "240",
        ],
    ] {
        let output = Command::new(BIN).args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stdout.contains(secret));
        assert!(!stderr.contains(secret));
    }
}
