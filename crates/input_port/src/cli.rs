//! Shared CLI parsing, interrupt handling, and command execution loop for
//! `pokoloom-input` and `pokoloom-record`.
#![forbid(unsafe_code)]

use crate::{
    manual::LinkLoss,
    policy::{Button, Limits, PlaceTap, Pointer, PolicyError, Route, Stick},
    port::{
        Action, CloseReason, Closed, DeviceKind, Error, InputPort, Lease, Outcome, Receipt,
        StopHandle,
    },
    serial::SystemSerialTransport,
    session::StopResult,
};
pub use console_shutdown::{DEFAULT_CLOSE_WAIT_LIMIT, ShutdownEvent, ShutdownGuard};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
    str::FromStr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

pub const FAILED: u8 = 1;
pub const USAGE: u8 = 2;
pub const UNCONFIRMED: u8 = 3;

pub const CONNECTION_VALUE_FLAGS: [&str; 9] = [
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

pub fn valid_port_name(name: &str) -> bool {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|byte| byte.is_ascii_digit())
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

pub fn port_short_name(name: &str) -> &str {
    name.strip_prefix("/dev/").unwrap_or(name)
}

pub fn port_device_path_for(name: &str, windows: bool) -> String {
    if windows || name.starts_with("/dev/") {
        name.to_owned()
    } else {
        format!("/dev/{name}")
    }
}

pub fn port_device_path(name: &str) -> String {
    port_device_path_for(name, cfg!(windows))
}

pub fn list_available_ports() -> Result<Vec<String>, io::Error> {
    let ports = SystemSerialTransport::available_ports()?;
    Ok(ports
        .into_iter()
        .filter(|port| valid_port_name(port))
        .map(|port| port_short_name(&port).to_owned())
        .collect())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Line {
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

pub fn number<T: FromStr>(name: &str, text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{name} 的数值无效"))
}

pub fn parse_line(line: &str) -> Result<Line, String> {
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionConfig {
    pub device: DeviceKind,
    pub real: Option<String>,
    pub route: Route,
    pub limits: Limits,
}

pub fn parse_connection_config(
    values: &HashMap<&str, &str>,
    sim: bool,
    confirmed: bool,
) -> Result<ConnectionConfig, String> {
    let real = values.get("--port").map(|port| (*port).to_owned());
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
        Some(_) => return Err("--device 无效".into()),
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
    Ok(ConnectionConfig {
        device,
        real,
        route,
        limits,
    })
}

pub fn policy_error_text(policy: PolicyError) -> String {
    match policy {
        PolicyError::LimitTooShort { minimum } => format!(
            "上限过小，未连接：--place-hold-ms 与 --max-move-ms 都不能小于 {}",
            minimum.as_millis()
        ),
        PolicyError::WrongRoute => "路线不支持，未连接（WrongRoute）".into(),
        other => format!("上限无效，未连接（{other:?}）"),
    }
}

pub fn release_text(result: StopResult) -> &'static str {
    match result {
        StopResult::FirmwareProcessed => "固件已处理松键（不代表游戏已收到）",
        StopResult::HostWritten => "松键已写入串口，固件未确认",
        StopResult::Unconfirmed => "未确认松键，请断开电源",
    }
}

pub fn report_with(closed: Closed, out: &mut impl Write, err: &mut impl Write) -> u8 {
    let reason = match closed.reason {
        CloseReason::Stopped => "线程已停止发令".into(),
        CloseReason::Open(kind) => format!("无法打开串口（{kind}）"),
        CloseReason::Fault(fault) => format!("连接已失效（{fault:?}）"),
        CloseReason::Panicked => "串口线程异常退出".into(),
        CloseReason::Unresponsive => "串口线程没有响应".into(),
    };
    let _ = writeln!(out, "{reason}；{}", release_text(closed.release));
    if closed.release == StopResult::Unconfirmed {
        let _ = writeln!(err, "{}", release_text(closed.release));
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

pub fn report(closed: Closed) -> u8 {
    report_with(closed, &mut io::stdout(), &mut io::stderr())
}

pub fn error_text(error: Error) -> String {
    match error {
        Error::Busy => "正忙，未执行".into(),
        Error::Policy(policy) => format!("已拒绝，未发送（{policy:?}）"),
        Error::Closed => "连接已关闭，未执行".into(),
        Error::Unresponsive => "串口线程没有响应，已急停".into(),
        // Only on connections shared with manual control.
        Error::NotConfigured | Error::NotReady(_) | Error::WrongGrant => "不可用，未执行".into(),
    }
}

/// Shared with the Ctrl+C and Windows console-close handler, which may fire
/// before the connection exists.
#[derive(Clone, Default)]
pub struct Interrupt {
    raised: Arc<AtomicBool>,
    raised_at: Arc<OnceLock<Instant>>,
    first_event: Arc<OnceLock<ShutdownEvent>>,
    close_started_at: Arc<OnceLock<Instant>>,
    handle: Arc<Mutex<Option<StopHandle>>>,
}

impl Interrupt {
    /// Installs the shared OS Ctrl+C / Windows console-close handler and
    /// returns the `Interrupt` handle plus an RAII [`ShutdownGuard`].
    /// Keep the guard alive until release, teardown, and output flush finish.
    pub fn install() -> io::Result<(Self, ShutdownGuard)> {
        Self::install_with_wait_limit(DEFAULT_CLOSE_WAIT_LIMIT)
    }

    /// Same as [`Self::install`] with a custom close-handler wait cap.
    pub fn install_with_wait_limit(wait_limit: Duration) -> io::Result<(Self, ShutdownGuard)> {
        let interrupt = Self::default();
        let handler = interrupt.clone();
        let guard = console_shutdown::install_with_wait_limit(wait_limit, move |event, at| {
            handler.raise_event(event, at);
        })?;
        Ok((interrupt, guard))
    }

    pub fn raise(&self) {
        self.raise_event(ShutdownEvent::Interrupt, Instant::now());
    }

    pub fn raise_close(&self) {
        self.raise_event(ShutdownEvent::ConsoleClose, Instant::now());
    }

    pub fn raise_event(&self, event: ShutdownEvent, at: Instant) {
        let _ = self.raised_at.set(at);
        let _ = self.first_event.set(event);
        if event.requires_handler_wait() {
            let _ = self.close_started_at.set(at);
        }
        self.raised.store(true, Ordering::SeqCst);
        if let Some(handle) = &*self.handle.lock().unwrap_or_else(PoisonError::into_inner) {
            handle.request()
        }
    }

    pub fn attach(&self, handle: StopHandle) {
        *self.handle.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle.clone());
        if self.raised.load(Ordering::SeqCst) {
            handle.request()
        }
    }

    pub fn is_raised(&self) -> bool {
        self.raised.load(Ordering::SeqCst)
    }

    pub fn raised_at(&self) -> Option<Instant> {
        self.raised_at.get().copied()
    }

    pub fn is_close_requested(&self) -> bool {
        self.close_started_at.get().is_some()
    }

    pub fn close_started_at(&self) -> Option<Instant> {
        self.close_started_at.get().copied()
    }

    pub fn trigger_source(&self) -> &'static str {
        self.first_event
            .get()
            .copied()
            .unwrap_or(ShutdownEvent::Interrupt)
            .event_source()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    Continue,
    Rejected,
    Failed,
    Interrupted,
    End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServeOutcome {
    Finished,
    Rejected,
    Failed,
    Interrupted,
    Closed,
}

pub trait ConsoleObserver {
    fn should_stop(&mut self) -> bool {
        false
    }
    fn on_invalid_line(&mut self, _raw: &str, _message: &str) {}
    fn on_accepted(&mut self, _action_id: u64, _line: Line, _attempt_id: Option<u64>) {}
    fn on_receipt(&mut self, _line: Line, _attempt_id: Option<u64>, _receipt: Receipt) {}
    fn on_rejected(&mut self, _line: Line, _attempt_id: Option<u64>, _error: Error) {}
    fn on_stop_command(&mut self, _triggered_at: Instant) {}
    fn on_pointer_asleep(&mut self) {}
}

#[derive(Default)]
pub struct NoopObserver;
impl ConsoleObserver for NoopObserver {}

pub struct Console<O = io::Stdout, E = io::Stderr> {
    port: InputPort,
    lease: Lease,
    attempts: u64,
    out: O,
    err: E,
}

impl Console<io::Stdout, io::Stderr> {
    pub fn new(port: InputPort, lease: Lease) -> Self {
        Self::with_io(port, lease, io::stdout(), io::stderr())
    }
}

impl<O: Write, E: Write> Console<O, E> {
    pub fn with_io(port: InputPort, lease: Lease, out: O, err: E) -> Self {
        Self {
            port,
            lease,
            attempts: 0,
            out,
            err,
        }
    }

    pub fn close(self) -> Closed {
        let (closed, _, _) = self.close_with_io();
        closed
    }

    pub fn close_with_io(self) -> (Closed, O, E) {
        let Self {
            port,
            lease,
            out,
            err,
            ..
        } = self;
        let closed = port.close();
        drop(lease);
        (closed, out, err)
    }

    pub fn run(&mut self, line: Line, observer: &mut impl ConsoleObserver) -> Next {
        if observer.should_stop() {
            return Next::Interrupted;
        }
        let mut attempt_id = None;
        let action = match line {
            Line::Empty => return Next::Continue,
            Line::Quit => return Next::End,
            Line::Stop => {
                let triggered_at = Instant::now();
                observer.on_stop_command(triggered_at);
                self.port.stop_handle().stop();
                return Next::Interrupted;
            }
            Line::Wait(time) => {
                let started = Instant::now();
                loop {
                    if observer.should_stop() {
                        return Next::Interrupted;
                    }
                    let remaining = time.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return if self.port.wait_closed(Duration::ZERO).is_some() {
                            Next::End
                        } else {
                            Next::Continue
                        };
                    }
                    let step = remaining.min(Duration::from_millis(50));
                    if self.port.wait_closed(step).is_some() {
                        return Next::End;
                    }
                }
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
                attempt_id = Some(self.attempts);
                self.lease.place(PlaceTap {
                    attempt_id: self.attempts,
                })
            }
        };
        if let Ok(action) = &action {
            let _ = writeln!(self.out, "动作 {}：已受理，等待执行", action.id());
            observer.on_accepted(action.id(), line, attempt_id);
        }
        match action.map(Action::wait) {
            Ok(receipt) => {
                if receipt.outcome == Outcome::Skipped {
                    let _ = writeln!(
                        self.err,
                        "动作 {}：剩余时间不足，已中止后续动作；未发送松键结果",
                        receipt.action_id
                    );
                    observer.on_receipt(line, attempt_id, receipt);
                    self.port.stop_handle().stop();
                    return Next::Failed;
                }
                let outcome = match receipt.outcome {
                    Outcome::Completed => "主机写入完成，设备未确认",
                    Outcome::MoveAccepted => "固件已接受位移",
                    Outcome::Skipped => unreachable!("handled above"),
                    Outcome::Interrupted => "被中断，可能已生效，不会重发",
                };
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
                observer.on_receipt(line, attempt_id, receipt);
                match receipt.outcome {
                    Outcome::Completed | Outcome::MoveAccepted => Next::Continue,
                    Outcome::Skipped => unreachable!("handled above"),
                    Outcome::Interrupted => Next::Interrupted,
                }
            }
            Err(error) => {
                let _ = writeln!(self.out, "{}", error_text(error));
                observer.on_rejected(line, attempt_id, error);
                match error {
                    Error::Closed | Error::Unresponsive => Next::End,
                    _ => Next::Rejected,
                }
            }
        }
    }

    /// Runs commands from `lines` until EOF, quit, close, stop, skipped action,
    /// or (when `!interactive`) a rejected command.
    pub fn serve(
        &mut self,
        lines: Receiver<String>,
        interactive: bool,
        observer: &mut impl ConsoleObserver,
    ) -> ServeOutcome {
        loop {
            if observer.should_stop() {
                return ServeOutcome::Interrupted;
            }
            if self.port.wait_closed(Duration::ZERO).is_some() {
                return ServeOutcome::Closed;
            }
            if self.port.take_pointer_asleep_hint() {
                let _ = writeln!(self.out, "提示：指针可能已休眠，请先唤醒并在画面上重新定位");
                observer.on_pointer_asleep();
            }
            let line = match lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return ServeOutcome::Finished,
            };
            if observer.should_stop() {
                return ServeOutcome::Interrupted;
            }
            if self.port.wait_closed(Duration::ZERO).is_some() {
                return ServeOutcome::Closed;
            }
            let next = match parse_line(&line) {
                Ok(parsed) => self.run(parsed, observer),
                Err(message) => {
                    let _ = writeln!(self.out, "{message}");
                    observer.on_invalid_line(&line, &message);
                    Next::Rejected
                }
            };
            match next {
                Next::Continue => {}
                Next::End => return ServeOutcome::Finished,
                Next::Failed => return ServeOutcome::Failed,
                Next::Interrupted => return ServeOutcome::Interrupted,
                Next::Rejected if !interactive => return ServeOutcome::Rejected,
                Next::Rejected => {}
            }
        }
    }
}

/// `stop` acts as soon as it is read, even while an earlier command is running.
/// So does a line that cannot be read, because it might have said so.
pub fn read_lines(stop: StopHandle, unreadable: Arc<AtomicBool>) -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        let input = std::io::stdin().lock();
        pump_lines(input, stop, Some(unreadable), None, None, sender);
    });
    lines
}

pub fn read_lines_with(
    stop: StopHandle,
    unreadable_at: Arc<OnceLock<Instant>>,
    stop_seen_at: Option<Arc<OnceLock<Instant>>>,
) -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        let input = std::io::stdin().lock();
        pump_lines(input, stop, None, Some(unreadable_at), stop_seen_at, sender);
    });
    lines
}

pub fn read_lines_from<R: BufRead + Send + 'static>(
    input: R,
    stop: StopHandle,
    unreadable_at: Arc<OnceLock<Instant>>,
    stop_seen_at: Option<Arc<OnceLock<Instant>>>,
) -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        pump_lines(input, stop, None, Some(unreadable_at), stop_seen_at, sender);
    });
    lines
}

fn pump_lines<R: BufRead>(
    mut input: R,
    stop: StopHandle,
    unreadable_flag: Option<Arc<AtomicBool>>,
    unreadable_at: Option<Arc<OnceLock<Instant>>>,
    stop_seen_at: Option<Arc<OnceLock<Instant>>>,
    sender: mpsc::Sender<String>,
) {
    loop {
        let mut bytes = Vec::new();
        let line = match input.read_until(b'\n', &mut bytes) {
            Ok(0) => return,
            Ok(_) => String::from_utf8(bytes).ok(),
            Err(_) => None,
        };
        let Some(line) = line else {
            let now = Instant::now();
            if let Some(slot) = &unreadable_at {
                let _ = slot.set(now);
            }
            if let Some(flag) = &unreadable_flag {
                flag.store(true, Ordering::SeqCst);
            }
            return stop.request();
        };
        if parse_line(&line) == Ok(Line::Stop) {
            if let Some(slot) = &stop_seen_at {
                let _ = slot.set(Instant::now());
            }
            stop.request();
        }
        if sender.send(line).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Fault;

    #[test]
    fn report_with_prompts_power_off_on_unconfirmed_and_never_claims_firmware_for_host_written() {
        for reason in [
            CloseReason::Stopped,
            CloseReason::Fault(Fault::Disconnected),
            CloseReason::Fault(Fault::Write),
            CloseReason::Fault(Fault::Timeout),
            CloseReason::Panicked,
            CloseReason::Unresponsive,
        ] {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = report_with(
                Closed {
                    reason,
                    release: StopResult::Unconfirmed,
                },
                &mut out,
                &mut err,
            );
            assert_eq!(code, UNCONFIRMED);
            let out_text = String::from_utf8(out).unwrap();
            let err_text = String::from_utf8(err).unwrap();
            assert!(out_text.contains("未确认松键，请断开电源"), "{out_text}");
            assert!(err_text.contains("未确认松键，请断开电源"), "{err_text}");
            assert!(!out_text.contains("固件已处理"), "{out_text}");

            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = report_with(
                Closed {
                    reason,
                    release: StopResult::HostWritten,
                },
                &mut out,
                &mut err,
            );
            let expected = if reason == CloseReason::Stopped {
                0
            } else {
                FAILED
            };
            assert_eq!(code, expected);
            let out_text = String::from_utf8(out).unwrap();
            let err_text = String::from_utf8(err).unwrap();
            assert!(
                out_text.contains("松键已写入串口，固件未确认"),
                "{out_text}"
            );
            assert!(!out_text.contains("固件已处理"), "{out_text}");
            assert!(!out_text.contains("断开电源"), "{out_text}");
            assert!(err_text.is_empty(), "{err_text}");
        }
    }

    #[test]
    fn interrupt_tracks_first_source_close_timestamp_and_duplicate_triggers() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(25);
        let t2 = t0 + Duration::from_millis(50);

        // Ctrl+C then console close keeps `ctrl_c` as first source while recording close time.
        let irq = Interrupt::default();
        assert!(!irq.is_raised());
        assert!(!irq.is_close_requested());
        irq.raise_event(ShutdownEvent::Interrupt, t0);
        irq.raise_event(ShutdownEvent::Interrupt, t1);
        assert_eq!(irq.raised_at(), Some(t0));
        assert_eq!(irq.trigger_source(), "ctrl_c");
        assert_eq!(irq.close_started_at(), None);
        irq.raise_event(ShutdownEvent::ConsoleClose, t1);
        irq.raise_event(ShutdownEvent::Shutdown, t2);
        assert_eq!(irq.raised_at(), Some(t0));
        assert_eq!(irq.trigger_source(), "ctrl_c");
        assert_eq!(irq.close_started_at(), Some(t1));
        assert!(irq.is_close_requested());

        // Direct console close records `console_close` and keeps first timestamp.
        let irq2 = Interrupt::default();
        irq2.raise_event(ShutdownEvent::ConsoleClose, t1);
        irq2.raise_event(ShutdownEvent::Interrupt, t2);
        assert_eq!(irq2.raised_at(), Some(t1));
        assert_eq!(irq2.close_started_at(), Some(t1));
        assert_eq!(irq2.trigger_source(), "console_close");
    }
}
