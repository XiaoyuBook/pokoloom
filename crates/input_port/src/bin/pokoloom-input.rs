//! Manual test tool. Same policy, session and worker as the library; there is
//! deliberately no way to send a raw command or an arbitrary button.
#![forbid(unsafe_code)]
use input_port::{
    easycon::sim::SimEasyCon,
    manual::LinkLoss,
    policy::{Button, Limits, PlaceTap, Pointer, PolicyError, Route, Stick},
    port::{
        Action, Clock, CloseReason, Closed, ConnectError, ConnectOptions, DeviceKind, Error,
        InputPort, Lease, Outcome, StopHandle,
    },
    serial::{SerialTransport, SystemSerialTransport},
    session::StopResult,
    sim::SimLink,
};
use std::{
    collections::HashMap,
    io::{BufRead, IsTerminal, Write},
    process::ExitCode,
    str::FromStr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// A closed output must not turn into a panic that hides the release result.
macro_rules! say {
    ($($text:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($text)*); }};
}
macro_rules! complain {
    ($($text:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($text)*); }};
}

const FAILED: u8 = 1;
const USAGE: u8 = 2;
const UNCONFIRMED: u8 = 3;
fn valid_port_name(name: &str) -> bool {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }
    if cfg!(windows) {
        name.to_ascii_uppercase()
            .strip_prefix("COM")
            .is_some_and(digits)
    } else {
        name.strip_prefix("/dev/ttyUSB")
            .or_else(|| name.strip_prefix("/dev/ttyACM"))
            .is_some_and(digits)
            || name
                .strip_prefix("ttyUSB")
                .or_else(|| name.strip_prefix("ttyACM"))
                .is_some_and(digits)
    }
}
fn port_short_name(name: &str) -> &str {
    name.strip_prefix("/dev/").unwrap_or(name)
}
fn port_device_path_for(name: &str, windows: bool) -> String {
    if windows || name.starts_with("/dev/") {
        name.to_owned()
    } else {
        format!("/dev/{name}")
    }
}
fn port_device_path(name: &str) -> String {
    port_device_path_for(name, cfg!(windows))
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

退出码：0 正常，1 失败，2 用法错误，3 未确认松键";

struct Setup {
    device: DeviceKind,
    real: Option<String>,
    route: Route,
    limits: Limits,
    command: Option<Line>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Line {
    Empty,
    Status,
    Steer(Stick),
    Pan(Stick),
    Nudge(Pointer),
    Place,
    Wait(Duration),
    Stop,
    Quit,
}
fn number<T: FromStr>(name: &str, text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{name} 的数值无效"))
}
fn parse_line(line: &str) -> Result<Line, String> {
    let words: Vec<_> = line.split_whitespace().collect();
    let stick = |x, y, hold| {
        Ok::<_, String>(Stick {
            x: number("x", x)?,
            y: number("y", y)?,
            hold: Duration::from_millis(number("时长", hold)?),
        })
    };
    Ok(match words[..] {
        [] => Line::Empty,
        ["status"] => Line::Status,
        ["steer", x, y, hold] => Line::Steer(stick(x, y, hold)?),
        ["pan", x, y, hold] => Line::Pan(stick(x, y, hold)?),
        ["nudge", dx, dy] => Line::Nudge(Pointer {
            dx: number("dx", dx)?,
            dy: number("dy", dy)?,
        }),
        ["tap-place"] => Line::Place,
        ["wait", time] => Line::Wait(Duration::from_millis(number("时长", time)?)),
        ["stop"] => Line::Stop,
        ["quit"] => Line::Quit,
        _ => return Err("无法识别的命令".into()),
    })
}
fn parse_setup(args: &[String]) -> Result<Setup, String> {
    const VALUES: [&str; 9] = [
        "--device",
        "--port",
        "--route",
        "--place-button",
        "--place-hold-ms",
        "--max-move-ms",
        "--max-axis",
        "--max-nudge",
        "--mouse-gain",
    ];
    let mut values = HashMap::new();
    let (mut sim, mut confirmed) = (false, false);
    let mut args = args.iter().map(String::as_str).peekable();
    while let Some(name) = args.next_if(|arg| arg.starts_with("--")) {
        match name {
            "--sim" => sim = true,
            "--confirm-real-device" => confirmed = true,
            _ if VALUES.contains(&name) => {
                let value = args.next().ok_or_else(|| format!("{name} 缺少数值"))?;
                if values.insert(name, value).is_some() {
                    return Err(format!("{name} 重复"));
                }
            }
            _ => return Err("未知选项".into()),
        }
    }
    let real = values.get("--port").map(|port| port.to_string());
    if let Some(port) = &real
        && !valid_port_name(port)
    {
        return Err("--port 不是允许的串口短名".into());
    }
    match (&real, sim, confirmed) {
        (Some(_), true, _) => return Err("--sim 与 --port 不能同时使用".into()),
        (Some(_), _, false) => {
            return Err("操作真实设备须同时给出 --confirm-real-device".into());
        }
        (None, _, true) => return Err("--confirm-real-device 须与 --port 同时使用".into()),
        _ => {}
    }
    let device = match values.get("--device").copied() {
        None | Some("twinjoy") => DeviceKind::TwinJoy,
        Some("easycon") => DeviceKind::EasyCon,
        Some(other) => return Err(format!("--device 无效：{other}")),
    };
    let get = |name: &str| {
        values
            .get(name)
            .copied()
            .ok_or_else(|| format!("缺少 {name}，上限没有默认值"))
    };
    let route = match get("--route")? {
        "controller" => Route::Controller,
        "mouse" => Route::Mouse,
        _ => return Err("--route 无效".into()),
    };
    let limits = Limits {
        place_button: match get("--place-button")? {
            "A" => Button::A,
            "R" => Button::R,
            "L" => Button::L,
            _ => return Err("--place-button 无效".into()),
        },
        place_hold: Duration::from_millis(number("--place-hold-ms", get("--place-hold-ms")?)?),
        max_move: Duration::from_millis(number("--max-move-ms", get("--max-move-ms")?)?),
        max_axis: number("--max-axis", get("--max-axis")?)?,
        max_nudge: number("--max-nudge", get("--max-nudge")?)?,
        mouse_gain: number("--mouse-gain", get("--mouse-gain")?)?,
    };
    let rest: Vec<_> = args.collect();
    let command = match parse_line(&rest.join(" "))? {
        Line::Empty => None,
        line => Some(line),
    };
    Ok(Setup {
        device,
        real,
        route,
        limits,
        command,
    })
}

fn release_text(result: StopResult) -> &'static str {
    match result {
        StopResult::FirmwareProcessed => "固件已处理松键（不代表游戏已收到）",
        StopResult::HostWritten => "松键已写入串口，固件未确认",
        StopResult::Unconfirmed => "未确认松键，请断开电源",
    }
}
fn report(closed: Closed) -> u8 {
    let reason = match closed.reason {
        CloseReason::Stopped => "线程已停止发令".into(),
        CloseReason::Open(kind) => format!("无法打开串口（{kind}）"),
        CloseReason::Fault(fault) => format!("连接已失效（{fault:?}）"),
        CloseReason::Panicked => "串口线程异常退出".into(),
        CloseReason::Unresponsive => "串口线程没有响应".into(),
    };
    say!("{reason}；{}", release_text(closed.release));
    if closed.release == StopResult::Unconfirmed {
        complain!("{}", release_text(closed.release));
    }
    match closed {
        Closed {
            reason: CloseReason::Stopped,
            release: StopResult::HostWritten | StopResult::FirmwareProcessed,
        } => 0,
        Closed {
            release: StopResult::Unconfirmed,
            ..
        } => UNCONFIRMED,
        _ => FAILED,
    }
}
fn error_text(error: Error) -> String {
    match error {
        Error::Busy => "正忙，未执行".into(),
        Error::Policy(policy) => format!("已拒绝，未发送（{policy:?}）"),
        Error::Closed => "连接已关闭，未执行".into(),
        Error::Unresponsive => "串口线程没有响应，已急停".into(),
        // Only on connections shared with manual control.
        Error::NotConfigured | Error::NotReady(_) | Error::WrongGrant => "不可用，未执行".into(),
    }
}

/// Shared with the Ctrl+C handler, which may fire before the connection exists.
#[derive(Clone, Default)]
struct Interrupt {
    raised: Arc<AtomicBool>,
    handle: Arc<Mutex<Option<StopHandle>>>,
}
impl Interrupt {
    fn raise(&self) {
        self.raised.store(true, Ordering::SeqCst);
        if let Some(handle) = &*self.handle.lock().unwrap_or_else(PoisonError::into_inner) {
            handle.request()
        }
    }
    fn attach(&self, handle: StopHandle) {
        *self.handle.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle.clone());
        if self.raised.load(Ordering::SeqCst) {
            handle.request()
        }
    }
}

struct Console<O = std::io::Stdout, E = std::io::Stderr> {
    port: InputPort,
    lease: Lease,
    attempts: u64,
    out: O,
    err: E,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    Continue,
    Rejected,
    Failed,
    End,
}
impl<O: Write, E: Write> Console<O, E> {
    fn run(&mut self, line: Line) -> Next {
        let action = match line {
            Line::Empty => return Next::Continue,
            Line::Quit => return Next::End,
            Line::Stop => {
                self.port.stop_handle().stop();
                return Next::End;
            }
            Line::Wait(time) => {
                return if self.port.wait_closed(time).is_some() {
                    Next::End
                } else {
                    Next::Continue
                };
            }
            Line::Status => {
                let info = self.port.info();
                let period = info
                    .report_period
                    .map_or("未知".into(), |p| format!("{} 微秒", p.as_micros()));
                let link_loss = match info.capabilities.link_loss {
                    LinkLoss::ReleasesUnverified(_) => "由固件自动松键（待实机核实）",
                    LinkLoss::HoldsLastState => "不会自动松键，须断开电源",
                };
                let _ = writeln!(
                    self.out,
                    "已就绪：{}，路线 {}，报告周期 {period}，断线后{link_loss}",
                    info.capabilities.device,
                    info.route.map_or("无".into(), |route| format!("{route:?}")),
                );
                return Next::Continue;
            }
            Line::Steer(stick) => self.lease.steer(stick),
            Line::Pan(stick) => self.lease.pan(stick),
            Line::Nudge(pointer) => self.lease.nudge(pointer),
            Line::Place => {
                self.attempts += 1;
                self.lease.place(PlaceTap {
                    attempt_id: self.attempts,
                })
            }
        };
        if let Ok(action) = &action {
            let _ = writeln!(self.out, "动作 {}：已受理，等待执行", action.id());
        }
        match action.map(Action::wait) {
            Ok(receipt) => {
                let outcome = match receipt.outcome {
                    Outcome::Completed => "主机写入完成，设备未确认",
                    Outcome::MoveAccepted => "固件已接受位移",
                    Outcome::Skipped => "剩余时间不足，未按下",
                    Outcome::Interrupted => "被中断，可能已生效，不会重发",
                };
                if receipt.outcome == Outcome::Skipped {
                    let _ = writeln!(
                        self.err,
                        "动作 {}：剩余时间不足，已中止后续动作；未发送松键结果",
                        receipt.action_id
                    );
                    self.port.stop_handle().stop();
                    return next_for_outcome(receipt.outcome);
                }
                if receipt.outcome == Outcome::MoveAccepted {
                    let _ = writeln!(
                        self.out,
                        "动作 {}：{outcome}；请以画面核对",
                        receipt.action_id
                    );
                } else {
                    let _ = writeln!(
                        self.out,
                        "动作 {}：{outcome}；{}；请以画面核对",
                        receipt.action_id,
                        release_text(receipt.release)
                    );
                }
                Next::Continue
            }
            Err(error) => {
                let _ = writeln!(self.out, "{}", error_text(error));
                match error {
                    Error::Closed | Error::Unresponsive => Next::End,
                    _ => Next::Rejected,
                }
            }
        }
    }
    /// Returns false if a command was refused in a script, which ends the run:
    /// later commands would act on a position that was never reached.
    fn serve(&mut self, lines: Receiver<String>, interactive: bool) -> bool {
        loop {
            if self.port.wait_closed(Duration::ZERO).is_some() {
                return true;
            }
            if self.port.take_pointer_asleep_hint() {
                let _ = writeln!(self.out, "提示：指针可能已休眠，请先唤醒并在画面上重新定位");
            }
            let line = match lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return true,
            };
            let next = match parse_line(&line) {
                Ok(line) => self.run(line),
                Err(message) => {
                    let _ = writeln!(self.out, "{message}");
                    Next::Rejected
                }
            };
            match next {
                Next::End => return true,
                Next::Failed => return false,
                Next::Rejected if !interactive => return false,
                _ => {}
            }
        }
    }
}
/// `stop` acts as soon as it is read, even while an earlier command is running.
/// So does a line that cannot be read, because it might have said so.
fn read_lines(stop: StopHandle, unreadable: Arc<AtomicBool>) -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut bytes = Vec::new();
            let line = match input.read_until(b'\n', &mut bytes) {
                Ok(0) => return,
                Ok(_) => String::from_utf8(bytes).ok(),
                Err(_) => None,
            };
            let Some(line) = line else {
                unreadable.store(true, Ordering::SeqCst);
                return stop.request();
            };
            if parse_line(&line) == Ok(Line::Stop) {
                stop.request()
            }
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    lines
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
            return match SystemSerialTransport::available_ports() {
                Ok(ports) if ports.is_empty() => {
                    say!("没有找到串口");
                    0
                }
                Ok(ports) => {
                    let ports: Vec<_> = ports
                        .into_iter()
                        .filter(|port| valid_port_name(port))
                        .map(|port| port_short_name(&port).to_owned())
                        .collect();
                    if ports.is_empty() {
                        say!("没有找到串口");
                    } else {
                        say!("{}", ports.join("\n"));
                    }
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
    let interrupt = Interrupt::default();
    let handler = interrupt.clone();
    if ctrlc::set_handler(move || handler.raise()).is_err() {
        complain!("无法接管 Ctrl+C，已放弃连接");
        return FAILED;
    }
    let options = |port: &str| ConnectOptions {
        device: setup.device,
        port: port.into(),
        route: setup.route,
        limits: setup.limits,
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
    let connected = match (setup.real, setup.device) {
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
        Err(ConnectError::Policy(PolicyError::LimitTooShort { minimum })) => {
            let minimum = minimum.as_millis();
            say!("上限过小，未连接：--place-hold-ms 与 --max-move-ms 都不能小于 {minimum}");
            return USAGE;
        }
        Err(ConnectError::Policy(policy)) => {
            say!("上限无效，未连接（{policy:?}）");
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
        return report(port.close()).max(FAILED);
    };
    let mut console = Console {
        port,
        lease,
        attempts: 0,
        out: std::io::stdout(),
        err: std::io::stderr(),
    };
    console.run(Line::Status);
    let unreadable = Arc::new(AtomicBool::new(false));
    let accepted = match setup.command {
        Some(line) => !matches!(console.run(line), Next::Rejected | Next::Failed),
        None => {
            let interactive = std::io::stdin().is_terminal();
            console.serve(read_lines(stop, unreadable.clone()), interactive)
        }
    };
    let unreadable = unreadable.load(Ordering::SeqCst);
    if unreadable {
        say!("输入无法读取或不是 UTF-8，已急停");
    }
    let accepted = accepted && !unreadable;
    let code = report(console.port.close());
    if code == 0 && !accepted { FAILED } else { code }
}
fn main() -> ExitCode {
    ExitCode::from(run())
}
fn next_for_outcome(outcome: Outcome) -> Next {
    if outcome == Outcome::Skipped {
        Next::Failed
    } else {
        Next::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use input_port::easycon::sim::Observed as EasyObserved;
    use input_port::session::Fault;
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
        assert!(setup(LIMITS).unwrap().real.is_none());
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
        assert_eq!(real.real.as_deref(), Some(device));
        assert_eq!(real.device, DeviceKind::TwinJoy);
        // Naming another board neither picks a port nor confirms one.
        let other = setup(&format!("--device easycon {LIMITS}")).unwrap();
        assert_eq!((other.device, other.real), (DeviceKind::EasyCon, None));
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
                    let mut console = Console {
                        port,
                        lease,
                        attempts: 0,
                        out: Vec::new(),
                        err: Vec::new(),
                    };
                    let served = console.serve(rx, false);
                    let _ = console.port.close();
                    let mut text = String::from_utf8(console.out).unwrap();
                    text.push_str(&String::from_utf8(console.err).unwrap());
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
