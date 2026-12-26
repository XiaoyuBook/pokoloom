//! The real binary against its built-in simulator. Never names a serial port.
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

const LIMITS: &str = "--sim --route mouse --place-button R --place-hold-ms 45 \
    --max-move-ms 60000 --max-axis 900 --max-nudge 12000 --mouse-gain 240";
fn start() -> Child {
    Command::new(env!("CARGO_BIN_EXE_pokoloom-input"))
        .args(LIMITS.split_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn run(script: impl AsRef<[u8]>) -> (Output, String) {
    let mut child = start();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script.as_ref()).unwrap();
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
    assert!(text.contains("动作 2：主机写入完成，设备未确认"), "{text}");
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
fn invalid_script_diagnostic_does_not_echo_input() {
    let secret = "SECRET_DEVICE_PATH";
    let (output, text) = run(format!("unknown {secret}\n"));
    assert_eq!(output.status.code(), Some(1), "{text}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!text.contains(secret));
    assert!(!stderr.contains(secret));
}
#[test]
fn setup_diagnostics_do_not_echo_option_values() {
    for args in [
        vec!["--sim", "--route", "SECRET_ROUTE"],
        vec![
            "--sim",
            "--route",
            "mouse",
            "--place-button",
            "SECRET_BUTTON",
        ],
        vec![
            "--sim",
            "--route",
            "mouse",
            "--place-button",
            "R",
            "--place-hold-ms",
            "SECRET_MS",
        ],
        vec![
            "--port",
            "SECRET_PORT",
            "--confirm-real-device",
            "--route",
            "mouse",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pokoloom-input"))
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stdout.contains("SECRET_"), "{stdout}");
        assert!(!stderr.contains("SECRET_"), "{stderr}");
    }
}
#[test]
fn stop_interrupts_the_running_command() {
    let mut child = start();
    let mut stdin = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    stdin.write_all(b"steer 50 0 60000\n").unwrap();
    let mut text = String::new();
    while !text.contains("动作 1：已受理，等待执行") {
        assert_ne!(output.read_line(&mut text).unwrap(), 0, "{text}");
    }
    let started = Instant::now();
    stdin.write_all(b"stop\n").unwrap();
    output.read_to_string(&mut text).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0), "{text}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(text.contains("动作 1：被中断"), "{text}");
    assert!(text.contains("线程已停止发令；固件已处理松键"), "{text}");
}
#[test]
fn an_unreadable_line_stops_instead_of_ending_quietly() {
    for script in [
        &b"steer 50 0 60000\n\xff\xfe\nstop\n"[..],
        b"\xffstop\nnudge 100 20\n",
    ] {
        let started = Instant::now();
        let (output, text) = run(script);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!text.contains("固件已接受位移"), "{text}");
    }
}
#[test]
fn a_closed_output_does_not_change_the_exit_code() {
    for (script, code) in [("status\nquit\n", 0), ("pan 1 1 100\n", 1)] {
        let mut child = start();
        drop(child.stdout.take());
        drop(child.stderr.take());
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(script.as_bytes()).unwrap();
        drop(stdin);
        assert_eq!(child.wait().unwrap().code(), Some(code), "{script}");
    }
}
#[test]
fn the_other_board_runs_the_same_script() {
    let run = |route: &str, script: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pokoloom-input"))
            .args(["--sim", "--device", "easycon", "--route", route])
            .args("--place-button A --place-hold-ms 60 --max-move-ms 500".split(' '))
            .args("--max-axis 900 --max-nudge 1 --mouse-gain 240".split(' '))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // The process may already have refused its options.
        let _ = stdin.write_all(script.as_bytes());
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        (output.status.code(), text)
    };
    let (code, text) = run("controller", "steer 500 0 100\nwait 50\ntap-place\nquit\n");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("EasyCon") && text.contains("不会自动松键"));
    assert_eq!(text.matches("主机写入完成").count(), 2, "{text}");
    assert!(
        text.contains("线程已停止发令；松键已写入串口，固件未确认"),
        "{text}"
    );
    let (code, text) = run("mouse", "status\n");
    assert_eq!(code, Some(2), "{text}");
}

#[cfg(windows)]
#[test]
fn console_close_and_ctrl_c_release_both_boards_in_hidden_console() {
    use console_shutdown::test_conpty::ConPtyChild;
    use std::{path::Path, thread};

    let bin = Path::new(env!("CARGO_BIN_EXE_pokoloom-input"));

    fn wait_marker(reader: &mut BufReader<std::fs::File>, marker: &str) -> String {
        let mut text = String::new();
        while !text.contains(marker) {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0, "{text}");
            text.push_str(&line);
        }
        text
    }

    // 1) CTRL_CLOSE_EVENT during held action on TwinJoy and EasyCon.
    for (device, expected_release) in [
        ("twinjoy", "线程已停止发令；固件已处理松键"),
        ("easycon", "线程已停止发令；松键已写入串口，固件未确认"),
    ] {
        let args = [
            "--sim",
            "--device",
            device,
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
            "12000",
            "--mouse-gain",
            "240",
        ];
        let mut child = ConPtyChild::spawn(bin, &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 500 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        let closed_at = Instant::now();
        child.trigger_console_close();
        stdout.read_to_string(&mut text).unwrap();
        assert!(
            child.wait_exit(Duration::from_secs(6)).is_some(),
            "{device}: {text}"
        );
        assert!(closed_at.elapsed() < Duration::from_secs(5), "{device}");
        assert!(text.contains("动作 1：被中断"), "{device}: {text}");
        assert!(text.contains(expected_release), "{device}: {text}");
    }

    // 2) CTRL_C_EVENT preserves existing behavior and exit code 0.
    {
        let args: Vec<&str> = LIMITS.split_whitespace().collect();
        let mut child = ConPtyChild::spawn(bin, &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 50 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        child.send_ctrl_c().unwrap();
        stdout.read_to_string(&mut text).unwrap();
        assert_eq!(child.wait_exit(Duration::from_secs(6)), Some(0), "{text}");
        assert!(text.contains("动作 1：被中断"), "{text}");
        assert!(text.contains("线程已停止发令；固件已处理松键"), "{text}");
    }

    // 3) CTRL_C_EVENT followed by CTRL_CLOSE_EVENT still confirms release cleanly.
    {
        let args: Vec<&str> = LIMITS.split_whitespace().collect();
        let mut child = ConPtyChild::spawn(bin, &args, &[]).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdin.write_all(b"steer 50 0 60000\n").unwrap();
        stdin.flush().unwrap();
        let mut text = wait_marker(&mut stdout, "动作 1：已受理，等待执行");
        thread::sleep(Duration::from_millis(40));
        child.send_ctrl_c().unwrap();
        thread::sleep(Duration::from_millis(10));
        child.trigger_console_close();
        stdout.read_to_string(&mut text).unwrap();
        assert!(child.wait_exit(Duration::from_secs(6)).is_some(), "{text}");
        assert!(text.contains("线程已停止发令；固件已处理松键"), "{text}");
    }
}
