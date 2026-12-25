//! 从界面提交的 JSON 到模拟开发板收到的报文，走完整条真实链路：接线层、串口线程和协议都是真的，
//! 只有开发板是模拟的，时间由测试推进。不打开、也不依赖本机的任何串口。

#![allow(dead_code)] // 每个测试文件只用到其中一部分

use input_port::policy::{Button, Limits, Route};
use input_port::port::{
    ConnectError, DeviceKind as PortDevice, InputPort, ManualGrant, SharedOptions,
};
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
/// 短按至少保持两个报告周期，加一次采样和轮询间隔。
pub const LAG: Duration = Duration::from_millis(60);
/// 断线后只能靠开发板自己过期。
pub const BOARD_EXPIRY: Duration = Duration::from_millis(200);
pub const TTL: Duration = Duration::from_millis(500);

/// 等待一定会发生的事。只为避免卡死，放宽到机器停顿几秒也不误报。
pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

pub fn automation_limits() -> (Route, Limits) {
    (
        Route::Mouse,
        Limits {
            place_button: Button::R,
            place_hold: ms(45),
            max_move: ms(500),
            max_axis: 900,
            max_nudge: 12_000,
            mouse_gain: 240,
        },
    )
}

type Hook = Box<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Bench {
    pub link: Arc<Mutex<SimLink>>,
    pub refuse: Arc<Mutex<Option<io::ErrorKind>>>,
    /// 为真时卡在打开端口之前。
    pub hold: Arc<AtomicBool>,
    pub automation: Option<(Route, Limits)>,
    pub before_connected_hook: Arc<Mutex<Option<Hook>>>,
}
impl Backend for Bench {
    fn ports(&self) -> io::Result<Vec<String>> {
        Ok(vec!["COM3".into(), "COM12".into()])
    }
    fn open(&self, _: DeviceKind, port: &str) -> Result<(InputPort, ManualGrant), ConnectError> {
        while self.hold.load(Ordering::SeqCst) {
            thread::sleep(ms(1));
        }
        if let Some(kind) = *self.refuse.lock().unwrap() {
            return Err(ConnectError::Open(kind));
        }
        let link = self.link.lock().unwrap().clone();
        let options = SharedOptions {
            device: PortDevice::TwinJoy,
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
pub struct Rig {
    pub bench: Bench,
    pub gamepad: Gamepad,
    pub views: Arc<Mutex<Vec<View>>>,
}
impl Rig {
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
            Some(automation_limits()),
        )
    }
    pub fn with_silence(silence: Silence) -> Self {
        Self::build(silence, None)
    }
    fn build(silence: Silence, automation: Option<(Route, Limits)>) -> Self {
        let bench = Bench {
            link: Arc::new(Mutex::new(SimLink::manual(PERIOD))),
            refuse: Arc::default(),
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
    pub fn link(&self) -> SimLink {
        self.bench.link.lock().unwrap().clone()
    }
    /// 每次连接都是一块新的开发板，时间从头开始。
    pub fn connect(&self, mode: Mode) -> Page {
        *self.bench.link.lock().unwrap() = SimLink::manual(PERIOD);
        self.gamepad
            .connect(DeviceKind::Twinjoy, "COM3".into(), mode)
            .unwrap();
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
        self.link().inject(Injection::Block(ms(60_000)));
        call()
    }
    /// Windows 上最短的休眠可能有十几毫秒，每次只推进 1 毫秒会等很久。
    pub fn step(&self) {
        self.advance(ms(10));
        thread::sleep(ms(1));
    }
    pub fn end(&self, cause: EndCause) -> Release {
        self.gamepad.request_end(cause);
        self.during(|| self.gamepad.ended())
    }
    pub fn advance(&self, time: Duration) {
        self.link().advance(time);
    }
    pub fn now(&self) -> Duration {
        self.link().with_device(|d| d.now())
    }
    pub fn pad(&self) -> PadReport {
        self.link().with_device(|d| d.samples().last().unwrap().pad)
    }
    pub fn is_neutral(&self) -> bool {
        self.pad() == PadReport::default()
    }
    pub fn travelled(&self) -> (i64, i64) {
        self.link().with_device(|d| {
            d.trace().iter().fold((0, 0), |sum, seen| match seen {
                Observed::Move(x, y) => (sum.0 + i64::from(*x), sum.1 + i64::from(*y)),
                _ => sum,
            })
        })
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
