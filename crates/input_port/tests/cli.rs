//! The real binary against its built-in simulator. Never names a serial port.
use std::{
    io::Write,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const LIMITS: &str = "--sim --route mouse --place-button R --place-hold-ms 45 \
    --max-move-ms 60000 --max-axis 900 --max-nudge 12000 --mouse-gain 240";
fn run(script: &str) -> (Output, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pokoloom-input"))
        .args(LIMITS.split_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    (output, text)
}
#[test]
fn a_script_shares_one_connection() {
    let (output, text) = run("nudge 100 20\nwait 300\ntap-place\nstatus\n");
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(text.matches("正在连接").count(), 1);
    assert!(text.contains("动作 1：固件已接受位移"), "{text}");
    assert!(text.contains("动作 2：已完成"), "{text}");
    // Parsed fields only, never the firmware's own lines.
    assert!(!text.contains("MOTION") && !text.contains("muted"));
}
#[test]
fn a_refused_command_ends_the_script() {
    let (output, text) = run("pan 100 0 100\nnudge 100 20\n");
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("已拒绝") && !text.contains("动作 1"),
        "{text}"
    );
}
#[test]
fn stop_does_not_wait_for_the_running_command() {
    let started = Instant::now();
    let (output, text) = run("steer 50 0 60000\nstop\n");
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(text.contains("已停止"), "{text}");
}
