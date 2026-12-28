//! Manual test tool. Same policy, session and worker as the library; there is
//! deliberately no way to send a raw command or an arbitrary button.
#![forbid(unsafe_code)]
use input_port::{
    cli::{
        CONNECTION_VALUE_FLAGS, ConnectionConfig, Console, ConsoleObserver, FAILED, Interrupt,
        Line, Next, ServeOutcome, USAGE, list_available_ports, parse_connection_config, parse_line,
        policy_error_text, port_device_path, port_short_name, read_lines, report,
    },
    easycon::sim::SimEasyCon,
    port::{Clock, ConnectError, ConnectOptions, DeviceKind, InputPort},
    serial::SerialTransport,
    sim::SimLink,
};
use std::{
    collections::HashMap,
    io::{IsTerminal, Write},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// A closed output must not turn into a panic that hides the release result.
macro_rules! say {
    ($($text:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($text)*); }};
}
macro_rules! complain {
    ($($text:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($text)*); }};
}

const HELP: &str = "\
用法：
  pokoloom-input ports
  pokoloom-input [连接选项] <六项上限> [命令]

连接选项（默认使用模拟器）：
  --sim                                使用模拟器
  --port <串口> --confirm-real-device  操作真实设备，两项缺一不可
  --device <twinjoy|easycon>           开发板类型，默认 twinjoy；easycon 只支持 controller

六项上限（全部必填，没有默认值）：
  --route <controller|mouse>    路线
  --place-button <A|R|L>        放置键：controller 用 A，mouse 用 R 或 L
  --place-hold-ms <毫秒>        放置按住时长，最长 150，easycon 最短 45
  --max-move-ms <毫秒>          单次移动最长时间，easycon 不能小于 45
  --max-axis <1..1500>          摇杆最大幅度
  --max-nudge <单位>            单次最大位移
  --mouse-gain <10..1000>       鼠标增益

命令（不写命令则从标准输入逐行读取，全程保持同一次连接）：
  status              显示连接信息
  steer <x> <y> <毫秒>  移动
  pan <x> <y> <毫秒>    平移，仅 controller
  nudge <dx> <dy>     指针位移，仅 mouse
  tap-place           按一次放置键
  wait <毫秒>         等待
  stop                急停，立即打断正在执行的命令
  quit                结束

停止与关闭窗口：
  Ctrl+C、关闭窗口都会触发急停，先松键并归中再退出（关闭窗口等待有上限）。
  注销、关机不保证松键，请先停止程序；用伊机控时先断开开发板电源。
  请勿强制结束进程；若松键未确认，请立即断开开发板电源。

退出码：0 正常，1 失败，2 用法错误，3 未确认松键";

struct Setup {
    connection: ConnectionConfig,
    command: Option<Line>,
}

fn parse_setup(args: &[String]) -> Result<Setup, String> {
    let mut values = HashMap::new();
    let (mut sim, mut confirmed) = (false, false);
    let mut args = args.iter().map(String::as_str).peekable();
    while let Some(name) = args.next_if(|arg| arg.starts_with("--")) {
        match name {
            "--sim" => sim = true,
            "--confirm-real-device" => confirmed = true,
            _ if CONNECTION_VALUE_FLAGS.contains(&name) => {
                let value = args.next().ok_or_else(|| format!("{name} 缺少数值"))?;
                if values.insert(name, value).is_some() {
                    return Err(format!("{name} 重复"));
                }
            }
            _ => return Err("未知选项".into()),
        }
    }
    let connection = parse_connection_config(&values, sim, confirmed)?;
    let rest: Vec<_> = args.collect();
    let command = match parse_line(&rest.join(" "))? {
        Line::Empty => None,
        line => Some(line),
    };
    Ok(Setup {
        connection,
        command,
    })
}

fn run() -> u8 {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .unwrap_or_else(|| "<非 UTF-8 参数>".into())
        })
        .collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["--help" | "-h" | "help"] => {
            say!("{HELP}");
            return if args.is_empty() { USAGE } else { 0 };
        }
        ["ports"] => {
            return match list_available_ports() {
                Ok(ports) if ports.is_empty() => {
                    say!("没有找到串口");
                    0
                }
                Ok(ports) => {
                    say!("{}", ports.join("\n"));
                    0
                }
                Err(error) => {
                    complain!("无法列出串口（{}）", error.kind());
                    FAILED
                }
            };
        }
        _ => {}
    }
    let setup = match parse_setup(&args) {
        Ok(setup) => setup,
        Err(message) => {
            complain!("{message}\n使用 --help 查看用法");
            return USAGE;
        }
    };
    let (interrupt, _shutdown_guard) = match Interrupt::install() {
        Ok(pair) => pair,
        Err(_) => {
            complain!("无法接管 Ctrl+C，已放弃连接");
            return FAILED;
        }
    };
    if interrupt.is_raised() {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        return FAILED;
    }
    let options = |port: &str| ConnectOptions {
        device: setup.connection.device,
        port: port.into(),
        route: setup.connection.route,
        limits: setup.connection.limits,
    };
    fn simulate(
        options: ConnectOptions,
        transport: impl SerialTransport,
        clock: impl Clock,
    ) -> Result<InputPort, ConnectError> {
        say!("正在连接模拟器，不会操作真实设备");
        InputPort::connect_with(options, transport, clock)
    }
    let period = Duration::from_millis(15);
    let connected = match (setup.connection.real, setup.connection.device) {
        (Some(port), _) => {
            say!("正在连接真实设备 {}", port_short_name(&port));
            InputPort::connect(options(&port_device_path(&port)))
        }
        (None, DeviceKind::TwinJoy) => {
            let link = SimLink::realtime(period);
            simulate(options("sim"), link.transport(), link)
        }
        (None, DeviceKind::EasyCon) => {
            let link = SimLink::realtime_with(SimEasyCon::new(115_200, period));
            simulate(options("sim"), link.transport(), link)
        }
    };
    let port = match connected {
        Ok(port) => port,
        Err(ConnectError::Closed(closed)) => {
            say!("连接失败");
            return report(closed).max(FAILED);
        }
        Err(ConnectError::Open(kind)) => {
            say!("无法打开串口（{kind}）");
            return FAILED;
        }
        Err(ConnectError::Policy(policy)) => {
            say!("{}", policy_error_text(policy));
            return USAGE;
        }
        Err(ConnectError::Thread) => {
            say!("无法启动串口线程，未连接");
            return FAILED;
        }
    };
    let stop = port.stop_handle();
    interrupt.attach(stop.clone());
    let Ok(lease) = port.acquire() else {
        let code = report(port.close()).max(FAILED);
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        return code;
    };
    struct InterruptObserver(Interrupt);
    impl ConsoleObserver for InterruptObserver {
        fn should_stop(&mut self) -> bool {
            self.0.is_raised()
        }
    }
    let mut console = Console::new(port, lease);
    let mut observer = InterruptObserver(interrupt.clone());
    if !interrupt.is_raised() {
        console.run(Line::Status, &mut observer);
    }
    let unreadable = Arc::new(AtomicBool::new(false));
    let accepted = match setup.command {
        Some(line) => !matches!(
            console.run(line, &mut observer),
            Next::Rejected | Next::Failed
        ),
        None => {
            let interactive = std::io::stdin().is_terminal();
            !matches!(
                console.serve(
                    read_lines(stop, unreadable.clone()),
                    interactive,
                    &mut observer
                ),
                ServeOutcome::Rejected | ServeOutcome::Failed
            )
        }
    };
    let unreadable = unreadable.load(Ordering::SeqCst);
    if unreadable {
        say!("输入无法读取或不是 UTF-8，已急停");
    }
    let accepted = accepted && !unreadable;
    let code = report(console.close());
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    if code == 0 && !accepted { FAILED } else { code }
}
fn main() -> ExitCode {
    ExitCode::from(run())
}

#[cfg(test)]
mod tests {
    use super::*;
    use input_port::{
        cli::{NoopObserver, UNCONFIRMED, port_device_path_for, valid_port_name},
        easycon::sim::Observed as EasyObserved,
        policy::{Button, Limits, Route},
        port::{CloseReason, Closed},
        session::{Fault, StopResult},
    };
    use std::sync::mpsc;
    const LIMITS: &str = "--route mouse --place-button R --place-hold-ms 45 --max-move-ms 500 \
        --max-axis 900 --max-nudge 12000 --mouse-gain 240";
    fn setup(text: &str) -> Result<Setup, String> {
        parse_setup(
            &text
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }
    #[test]
    fn every_limit_is_required_and_real_devices_need_confirmation() {
        assert!(setup(LIMITS).unwrap().connection.real.is_none());
        assert!(setup(&format!("--sim {LIMITS} status")).is_ok());
        let words: Vec<_> = LIMITS.split_whitespace().collect();
        for missing in 0..words.len() / 2 {
            let mut rest = words.clone();
            rest.drain(missing * 2..missing * 2 + 2);
            assert!(setup(&rest.join(" ")).is_err());
        }
        for refused in ["--port X", "--confirm-real-device", "--sim --port X"] {
            assert!(setup(&format!("{refused} {LIMITS}")).is_err());
        }
        assert!(setup(&format!("--sim --port X --confirm-real-device {LIMITS}")).is_err());
        let device = if cfg!(windows) { "COM42" } else { "ttyUSB42" };
        let real = setup(&format!("--port {device} --confirm-real-device {LIMITS}")).unwrap();
        assert_eq!(real.connection.real.as_deref(), Some(device));
        assert_eq!(real.connection.device, DeviceKind::TwinJoy);
        // Naming another board neither picks a port nor confirms one.
        let other = setup(&format!("--device easycon {LIMITS}")).unwrap();
        assert_eq!(
            (other.connection.device, other.connection.real),
            (DeviceKind::EasyCon, None)
        );
        for refused in ["--device easycon --port X", "--device uno", "--device"] {
            assert!(setup(&format!("{refused} {LIMITS}")).is_err());
        }
    }
    #[test]
    fn no_raw_commands() {
        for line in ["D 0 0 0 2 0 0", "MOVE 1 1", "press Y", "SAVE", "steer 1 2"] {
            assert!(parse_line(line).is_err(), "{line}");
        }
        assert_eq!(parse_line("  "), Ok(Line::Empty));
    }
    #[test]
    fn diagnostics_never_echo_untrusted_values() {
        let secret = "/dev/ttyUSB999-secret";
        let error = match setup(&format!("--port {secret} --confirm-real-device {LIMITS}")) {
            Ok(_) => panic!("secret port unexpectedly accepted"),
            Err(error) => error,
        };
        assert!(!error.contains(secret));
        let error = parse_line("steer SECRET_X SECRET_Y SECRET_HOLD").unwrap_err();
        assert!(!error.contains("SECRET_"));
    }
    #[test]
    fn port_names_are_strict_short_names() {
        if cfg!(windows) {
            assert!(valid_port_name("COM42"));
            assert!(!valid_port_name("COMX"));
            assert!(!valid_port_name("/dev/ttyUSB0"));
        } else {
            assert!(valid_port_name("ttyUSB42"));
            assert!(valid_port_name("/dev/ttyACM7"));
            assert!(!valid_port_name("ttyS0"));
            assert!(!valid_port_name("/tmp/ttyUSB42"));
        }
        assert_eq!(port_device_path_for("ttyUSB0", false), "/dev/ttyUSB0");
        assert_eq!(port_device_path_for("/dev/ttyACM7", false), "/dev/ttyACM7");
        assert_eq!(port_device_path_for("COM42", true), "COM42");
    }
    #[test]
    fn unconfirmed_release_always_has_its_own_exit_code() {
        for reason in [
            CloseReason::Stopped,
            CloseReason::Fault(Fault::Timeout),
            CloseReason::Panicked,
            CloseReason::Unresponsive,
        ] {
            let code = |release| report(Closed { reason, release });
            assert_eq!(code(StopResult::Unconfirmed), UNCONFIRMED);
            let expected = if reason == CloseReason::Stopped {
                0
            } else {
                FAILED
            };
            assert_eq!(code(StopResult::HostWritten), expected);
            assert_eq!(code(StopResult::FirmwareProcessed), expected);
        }
    }
    #[test]
    fn skipped_boundary_30ms_vs_29ms_aborts_following_actions() {
        use std::sync::atomic::AtomicUsize;
        use std::time::Instant;

        /// Advances time by `skew` right between `start_pending()` and `next_io()`.
        #[derive(Clone)]
        struct SkewClock {
            link: SimLink<SimEasyCon>,
            skew: Duration,
            armed: Arc<AtomicBool>,
            calls: Arc<AtomicUsize>,
        }
        impl Clock for SkewClock {
            fn now(&self) -> Instant {
                let offset = if self.armed.load(Ordering::SeqCst)
                    && self.calls.fetch_add(1, Ordering::SeqCst) >= 2
                {
                    self.skew
                } else {
                    Duration::ZERO
                };
                self.link.now() + offset
            }
            fn waiting(&self, blocked: bool) {
                self.link.waiting(blocked)
            }
            fn wait_ended(&self) {
                self.link.wait_ended()
            }
        }

        fn run_case(inject_ms: u64) -> (bool, String, Vec<EasyObserved>) {
            let link =
                SimLink::manual_with(SimEasyCon::new(115_200, Duration::from_millis(15))).in_step();
            let armed = Arc::new(AtomicBool::new(false));
            let clock = SkewClock {
                link: link.clone(),
                skew: Duration::from_millis(inject_ms),
                armed: armed.clone(),
                calls: Arc::new(AtomicUsize::new(0)),
            };
            let options = ConnectOptions {
                device: DeviceKind::EasyCon,
                port: "sim".into(),
                route: Route::Controller,
                limits: Limits {
                    place_button: Button::A,
                    place_hold: Duration::from_millis(45),
                    max_move: Duration::from_millis(45),
                    max_axis: 900,
                    max_nudge: 12000,
                    mouse_gain: 240,
                },
            };
            let port = std::thread::scope(|scope| {
                let l = link.clone();
                let c = clock.clone();
                let h = scope.spawn(move || InputPort::connect_with(options, l.transport(), c));
                while !h.is_finished() {
                    link.turn(Duration::from_millis(1));
                }
                h.join().unwrap().unwrap()
            });
            let lease = std::thread::scope(|scope| {
                let p = &port;
                let h = scope.spawn(move || p.acquire());
                while !h.is_finished() {
                    link.turn(Duration::from_millis(1));
                }
                h.join().unwrap().unwrap()
            });
            // Park the worker inside its idle read so the next Clock::now() sequence is exact.
            link.advance(Duration::ZERO);
            let (tx, rx) = mpsc::channel();
            for line in "steer 50 0 30\ntap-place\n".lines() {
                tx.send(line.to_owned()).unwrap();
            }
            drop(tx);
            let (served, output) = std::thread::scope(|scope| {
                let h = scope.spawn(move || {
                    let mut console = Console::with_io(port, lease, Vec::new(), Vec::new());
                    let mut observer = NoopObserver;
                    let served = !matches!(
                        console.serve(rx, false, &mut observer),
                        ServeOutcome::Rejected | ServeOutcome::Failed
                    );
                    let (_closed, out, err) = console.close_with_io();
                    let mut text = String::from_utf8(out).unwrap();
                    text.push_str(&String::from_utf8(err).unwrap());
                    (served, text)
                });
                while !link.is_waiting(h.thread().id()) && !h.is_finished() {
                    std::thread::yield_now();
                }
                armed.store(true, Ordering::SeqCst);
                while !h.is_finished() {
                    link.turn(Duration::from_millis(1));
                }
                h.join().unwrap()
            });
            let trace =
                link.with_device(|d| d.trace().iter().map(|(_, observed)| *observed).collect());
            (served, output, trace)
        }

        let (ok, _ok_out, ok_trace) = run_case(0);
        assert!(ok);
        assert!(
            ok_trace
                .iter()
                .any(|op| matches!(op, EasyObserved::Applied(report) if report.buttons & 4 != 0)),
            "0 ms case should press button A: {ok_trace:?}"
        );

        let (skipped_served, skipped_out, skipped_trace) = run_case(1);
        assert!(!skipped_served, "1 ms skew must fail script: {skipped_out}");
        assert!(
            !skipped_trace
                .iter()
                .any(|op| matches!(op, EasyObserved::Applied(report) if report.buttons & 4 != 0)),
            "1 ms skew must abort before pressing A: {skipped_trace:?}"
        );
        assert!(
            !skipped_out.contains("松键已写入串口"),
            "skipped action must not report host-written release: {skipped_out}"
        );
    }
}
