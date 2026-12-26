//! 从界面提交的 JSON 到模拟开发板收到的报文，走完整条真实链路：接线层、串口线程和协议都是真的，
//! 只有开发板是模拟的，时间由测试推进。不打开、也不依赖本机的任何串口。

#![allow(dead_code)] // 每个测试文件只用到其中一部分

use input_port::easycon::sim::{
    Injection as EasyFault, Observed as EasyObserved, Report, SimEasyCon,
};
use input_port::policy::{Button, Limits, Route};
use input_port::port::{Clock, Closed, ConnectError, InputPort, ManualGrant, SharedOptions};
use input_port::serial::SerialTransport;
use input_port::sim::{Injection, Observed, PadReport, SimLink};
use pokoloom_desktop::gamepad::{
    Attachment, Backend, DeviceKind, EndCause, Gamepad, Mode, Phase, Rejection, Release, Silence,
    Submitted, View,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{io, thread};

pub const PERIOD: Duration = Duration::from_millis(15);
/// 推迟的短按先松开、再按下，各保持两个报告周期，再加一次采样和轮询间隔。
pub const LAG: Duration = Duration::from_millis(90);
/// 断线后只能靠开发板自己过期。
pub const BOARD_EXPIRY: Duration = Duration::from_millis(200);
pub const TTL: Duration = Duration::from_millis(500);

/// 等待一定会发生的事。只为避免卡死，放宽到机器停顿几秒也不误报。
pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

pub fn automation_limits(kind: DeviceKind) -> (Route, Limits) {
    let (route, place_button) = match kind {
        DeviceKind::Twinjoy | DeviceKind::SimulatedTwinjoy => (Route::Mouse, Button::R),
        DeviceKind::Easycon | DeviceKind::SimulatedEasycon => (Route::Controller, Button::A),
    };
    (
        route,
        Limits {
            place_button,
            place_hold: ms(60),
            max_move: ms(500),
            max_axis: 900,
            max_nudge: 12_000,
            mouse_gain: 240,
        },
    )
}

type Hook = Box<dyn Fn() + Send + Sync>;

/// 主机采样到的一次输入，两种开发板共用的说法。
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub at: Duration,
    /// 按着的键，只认 `Board::KEYS` 里的。
    pub keys: Vec<&'static str>,
    pub neutral: bool,
}
/// 模拟的开发板。两种开发板的差别只写在这里。
pub trait Board: Clock + Clone {
    const KIND: DeviceKind;
    const SIMULATED: DeviceKind;
    const BEST: Release;
    /// 断线后一直按着最后的键。
    const HOLDS: bool;
    /// 设备支持的模式里切换起来要经过串口的一种。
    const OTHER_MODE: Mode;
    /// 测试用的四个键。
    const KEYS: [&'static str; 4];
    fn fresh() -> Self;
    fn transport(&self) -> impl SerialTransport;
    fn advance(&self, time: Duration);
    fn elapsed(&self) -> Duration;
    fn is_open(&self) -> bool;
    fn unplug(&self);
    /// 下一次写入卡住这么久。
    fn block(&self, time: Duration);
    /// 丢掉设备的下一次回应。
    fn lose_reply(&self);
    fn samples(&self) -> Vec<Seen>;
    /// 开发板最后处理的是归中。
    fn is_centered(&self) -> bool;
}
impl Board for SimLink {
    const KIND: DeviceKind = DeviceKind::Twinjoy;
    const SIMULATED: DeviceKind = DeviceKind::SimulatedTwinjoy;
    const BEST: Release = Release::FirmwareProcessed;
    const HOLDS: bool = false;
    const OTHER_MODE: Mode = Mode::Pointer;
    const KEYS: [&'static str; 4] = ["a", "zl", "home", "leftSl"];
    fn fresh() -> Self {
        SimLink::manual(PERIOD)
    }
    fn transport(&self) -> impl SerialTransport {
        self.transport()
    }
    fn advance(&self, time: Duration) {
        self.advance(time)
    }
    fn elapsed(&self) -> Duration {
        self.with_device(|d| d.now())
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn unplug(&self) {
        self.inject(Injection::Unplug)
    }
    fn block(&self, time: Duration) {
        self.inject(Injection::Block(time))
    }
    fn lose_reply(&self) {
        self.inject(Injection::DropReply)
    }
    fn samples(&self) -> Vec<Seen> {
        // 协议里的位，左右两侧各一组。
        let bits = [(1, 0x0002), (0, 0x0020), (1, 0x0100), (0, 0x8000)];
        self.with_device(|d| {
            let seen = d.samples().iter().map(|s| Seen {
                at: s.at,
                keys: named::<Self>(|i| s.pad.keys[bits[i].0] & bits[i].1 != 0),
                neutral: s.pad == PadReport::default(),
            });
            seen.collect()
        })
    }
    fn is_centered(&self) -> bool {
        self.with_device(|d| matches!(d.trace().last(), Some(Observed::Center)))
    }
}
pub type EasyLink = SimLink<SimEasyCon>;
impl Board for EasyLink {
    const KIND: DeviceKind = DeviceKind::Easycon;
    const SIMULATED: DeviceKind = DeviceKind::SimulatedEasycon;
    const BEST: Release = Release::HostWritten;
    const HOLDS: bool = true;
    const OTHER_MODE: Mode = Mode::Gamepad;
    const KEYS: [&'static str; 4] = ["a", "zl", "home", "up"];
    /// 用较慢的 9600，每次都要先试错一次速率。
    fn fresh() -> Self {
        SimLink::manual_with(SimEasyCon::new(9_600, PERIOD))
    }
    fn transport(&self) -> impl SerialTransport {
        self.transport()
    }
    fn advance(&self, time: Duration) {
        self.advance(time)
    }
    fn elapsed(&self) -> Duration {
        self.with_device(|d| d.now())
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn unplug(&self) {
        self.inject(EasyFault::Unplug)
    }
    fn block(&self, time: Duration) {
        self.inject(EasyFault::Block(time))
    }
    fn lose_reply(&self) {
        self.inject(EasyFault::DropReply)
    }
    fn samples(&self) -> Vec<Seen> {
        self.with_device(|d| {
            let seen = d.samples().iter().map(|s| Seen {
                at: s.at,
                keys: named::<Self>(|i| match i {
                    3 => s.report.hat == 0,
                    _ => s.report.buttons >> [2, 6, 12][i] & 1 == 1,
                }),
                neutral: s.report == Report::NEUTRAL,
            });
            seen.collect()
        })
    }
    fn is_centered(&self) -> bool {
        let neutral = EasyObserved::Applied(Report::NEUTRAL);
        self.with_device(|d| d.trace().last().is_some_and(|(_, seen)| *seen == neutral))
    }
}
fn named<B: Board>(on: impl Fn(usize) -> bool) -> Vec<&'static str> {
    (0..4).filter(|i| on(*i)).map(|i| B::KEYS[i]).collect()
}
/// 两种开发板跑同一组测试。
#[macro_export]
macro_rules! on_each_board {
    ($($name:ident)*) => {
        mod twinjoy { $(#[test] fn $name() { super::$name::<input_port::sim::SimLink>() })* }
        mod easycon { $(#[test] fn $name() { super::$name::<super::rig::EasyLink>() })* }
    };
}
#[derive(Clone)]
pub struct Bench<B> {
    pub link: Arc<Mutex<B>>,
    pub refuse: Arc<Mutex<Option<io::ErrorKind>>>,
    /// 端口打开了，但握手没有完成。
    pub breaks: Arc<Mutex<Option<Closed>>>,
    /// 为真时卡在打开端口之前。
    pub hold: Arc<AtomicBool>,
    pub automation: Option<(Route, Limits)>,
    pub before_connected_hook: Arc<Mutex<Option<Hook>>>,
}
impl<B: Board> Backend for Bench<B> {
    fn ports(&self) -> io::Result<Vec<String>> {
        Ok(vec!["COM3".into(), "COM12".into()])
    }
    fn open(&self, kind: DeviceKind, port: &str) -> Result<(InputPort, ManualGrant), ConnectError> {
        while self.hold.load(Ordering::SeqCst) {
            thread::sleep(ms(1));
        }
        if let Some(kind) = *self.refuse.lock().unwrap() {
            return Err(ConnectError::Open(kind));
        }
        if let Some(closed) = *self.breaks.lock().unwrap() {
            return Err(ConnectError::Closed(closed));
        }
        let link = self.link.lock().unwrap().clone();
        let options = SharedOptions {
            device: kind.board(),
            port: port.into(),
            automation: self.automation,
        };
        InputPort::connect_shared_with(options, link.transport(), link)
    }
    fn before_connected(&self) {
        let hook = self.before_connected_hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}
pub struct Rig<B> {
    pub bench: Bench<B>,
    pub gamepad: Gamepad,
    pub views: Arc<Mutex<Vec<View>>>,
}
impl Rig<SimLink> {
    pub fn pad(&self) -> PadReport {
        self.link().with_device(|d| d.samples().last().unwrap().pad)
    }
    pub fn travelled(&self) -> (i64, i64) {
        self.link().with_device(|d| {
            d.trace().iter().fold((0, 0), |sum, seen| match seen {
                Observed::Move(x, y) => (sum.0 + i64::from(*x), sum.1 + i64::from(*y)),
                _ => sum,
            })
        })
    }
}
impl<B: Board> Rig<B> {
    pub fn new() -> Self {
        let never = Duration::from_secs(3600);
        Self::build(
            Silence {
                visible: never,
                hidden: never,
            },
            None,
        )
    }
    pub fn with_automation() -> Self {
        let never = Duration::from_secs(3600);
        Self::build(
            Silence {
                visible: never,
                hidden: never,
            },
            Some(automation_limits(B::KIND)),
        )
    }
    pub fn with_silence(silence: Silence) -> Self {
        Self::build(silence, None)
    }
    fn build(silence: Silence, automation: Option<(Route, Limits)>) -> Self {
        let bench = Bench {
            link: Arc::new(Mutex::new(B::fresh())),
            refuse: Arc::default(),
            breaks: Arc::default(),
            hold: Arc::default(),
            automation,
            before_connected_hook: Arc::default(),
        };
        let views: Arc<Mutex<Vec<View>>> = Arc::default();
        let log = views.clone();
        let notify = move |view: &View| log.lock().unwrap().push(view.clone());
        Self {
            gamepad: Gamepad::with_ui_silence(bench.clone(), notify, silence),
            bench,
            views,
        }
    }
    pub fn link(&self) -> B {
        self.bench.link.lock().unwrap().clone()
    }
    /// 每次连接都是一块新的开发板，时间从头开始。
    pub fn connect(&self, mode: Mode) -> Page {
        self.connect_to(B::KIND, "COM3", mode)
    }
    pub fn connect_to(&self, kind: DeviceKind, port: &str, mode: Mode) -> Page {
        *self.bench.link.lock().unwrap() = B::fresh();
        self.gamepad.connect(kind, port.into(), mode).unwrap();
        self.during(|| {
            while self.gamepad.state().connection == Phase::Connecting {
                thread::sleep(ms(1));
            }
        });
        assert_eq!(self.gamepad.state().connection, Phase::Connected);
        self.page()
    }
    pub fn page(&self) -> Page {
        let attached = self.gamepad.attach();
        Page::new(attached.state.generation, attached.attachment.unwrap())
    }
    /// 在模拟时间不断前进的同时执行会等待设备的调用。机器忙时，调用开始之前时间可能已经前进。
    pub fn during<T: Send>(&self, call: impl FnOnce() -> T + Send) -> T {
        thread::scope(|scope| {
            let call = scope.spawn(call);
            while !call.is_finished() {
                self.step();
            }
            call.join().unwrap()
        })
    }
    /// 写入卡住时执行会等待设备的调用。时间不前进，所以一定是调用先等到自己的时限，
    /// 而不是连接先因超时断开。约需 4 秒。
    pub fn while_stuck<T>(&self, call: impl FnOnce() -> T) -> T {
        self.link().block(ms(60_000));
        call()
    }
    /// Windows 上最短的休眠可能有十几毫秒，每次只推进 1 毫秒会等很久。
    pub fn step(&self) {
        self.advance(ms(10));
        thread::sleep(ms(1));
    }
    /// 卡住期间急停，等到时限也没有结果。
    pub fn stop_unanswered(&self) {
        let result = self.while_stuck(|| {
            self.gamepad.request_end(EndCause::EmergencyStop);
            self.gamepad.ended()
        });
        assert_eq!(result, Some(Release::Unconfirmed));
    }
    pub fn end(&self, cause: EndCause) -> Option<Release> {
        self.gamepad.request_end(cause);
        self.during(|| self.gamepad.ended())
    }
    pub fn advance(&self, time: Duration) {
        self.link().advance(time);
    }
    pub fn now(&self) -> Duration {
        self.link().elapsed()
    }
    pub fn seen(&self) -> Seen {
        self.link().samples().pop().unwrap()
    }
    pub fn keys(&self) -> Vec<&'static str> {
        self.seen().keys
    }
    pub fn is_neutral(&self) -> bool {
        self.seen().neutral
    }
    /// 状态由另一个线程推送，等它到达。
    pub fn until(&self, what: &str, holds: impl Fn(&View) -> bool) -> View {
        let start = Instant::now();
        loop {
            let view = self.gamepad.state();
            if holds(&view) {
                return view;
            }
            assert!(start.elapsed() < PATIENCE, "没有等到：{what}，{view:?}");
            self.step();
        }
    }
}

/// 一个界面：只记自己的凭据和续号，与前端相同。
#[derive(Clone)]
pub struct Page {
    pub generation: u64,
    pub attachment: u64,
    pub seq: u64,
    pub next_lock: u64,
    pub pointer: (i64, i64),
}
impl Page {
    pub fn new(generation: u64, from: Attachment) -> Self {
        Self {
            generation,
            attachment: from.id,
            seq: from.seq,
            next_lock: from.lock_id + 1,
            pointer: (from.pointer.x, from.pointer.y),
        }
    }
    pub fn snapshot(&mut self, buttons: &[&str], locks: &[(u64, &str, u64)]) -> Value {
        self.seq += 1;
        let locks: Vec<_> = locks
            .iter()
            .map(|(id, button, left)| json!({"id": id, "button": button, "remainingMs": left}))
            .collect();
        json!({
            "generation": self.generation, "attachment": self.attachment, "seq": self.seq,
            "buttons": buttons, "locks": locks,
            "sticks": {"left": {"x": 0, "y": 0}, "right": {"x": 0, "y": 0}},
            "pointer": {"x": self.pointer.0, "y": self.pointer.1}, "hidden": false,
        })
    }
    pub fn lock(&mut self) -> u64 {
        self.next_lock += 1;
        self.next_lock - 1
    }
}
pub fn refused(result: Submitted) -> Rejection {
    match result {
        Submitted::Rejected { reason, .. } => reason,
        Submitted::Accepted => panic!("不应接受"),
    }
}
