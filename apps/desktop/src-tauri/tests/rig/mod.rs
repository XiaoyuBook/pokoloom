//! 从键鼠事件到模拟开发板收到的报文，走完整条真实链路：接线层、串口线程和协议都是真的，
//! 只有键鼠和开发板是模拟的，时间由测试推进。不监听本机的键鼠，不打开、也不依赖任何串口。

#![allow(dead_code)] // 每个测试文件只用到其中一部分

use input_port::easycon::sim::{
    Injection as EasyFault, Observed as EasyObserved, Report, SimEasyCon,
};
use input_port::manual::PadState;
use input_port::policy::{Button, Limits, Route};
use input_port::port::{Abort, Clock, Closed, ConnectError, InputPort, ManualGrant, SharedOptions};
use input_port::serial::SerialTransport;
use input_port::sim::{Injection, Observed, PadReport, SimLink};
use pc_input::{Input, Key, Listener, Loss, MouseInput, Wants};
use pokoloom_desktop::gamepad::{
    Backend, DeviceKind, EndCause, Gamepad, Mode, Phase, Refused, Release, View, button,
};
use pokoloom_desktop::pad::{Grab, Pad, PadView, Running, Source, config};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

type Act = Box<dyn FnOnce()>;
thread_local!(static BEFORE_CLOCK: RefCell<Option<Act>> = RefCell::default());
/// 悬浮手柄在本线程下一次看时间之前，先做 `act`。用来固定两件事的先后，不靠碰运气。
pub fn before_next_clock(act: impl FnOnce() + 'static) {
    BEFORE_CLOCK.set(Some(Box::new(act)));
}
/// 仓库里的文件。
pub fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}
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
    /// 开发板最后做的动作是归中。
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
        // 驱动每秒查询一次状态，不算动作。
        let acts = |seen: &&Observed| **seen != Observed::Query;
        self.with_device(|d| d.trace().iter().rfind(acts) == Some(&Observed::Center))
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
    pub before_end_pushed_hook: Arc<Mutex<Option<Hook>>>,
}
impl<B: Board> Backend for Bench<B> {
    fn ports(&self) -> io::Result<Vec<String>> {
        Ok(vec!["COM3".into(), "COM12".into()])
    }
    fn open(
        &self,
        kind: DeviceKind,
        port: &str,
        abort: &Abort,
    ) -> Result<(InputPort, ManualGrant), ConnectError> {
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
        InputPort::connect_shared_abortable_with(options, link.transport(), link, abort)
    }
    fn before_connected(&self) {
        let hook = self.before_connected_hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
    fn before_end_pushed(&self) {
        let hook = self.before_end_pushed_hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// 测试用的键位，两种模式里 L 和 E 都是 A 键。
pub fn bindings() -> Value {
    let keyboard = json!([
        ["KeyW", "leftStickUp"],
        ["KeyS", "leftStickDown"],
        ["KeyD", "leftStickRight"],
        ["ArrowUp", "rightStickUp"],
        ["KeyL", "a"],
        ["KeyF", "zl"],
        ["KeyH", "home"],
        ["Digit3", "up"],
        ["Digit4", "down"],
        ["KeyV", "leftSl"],
    ]);
    json!({
        "keyboard": keyboard,
        "withMouse": keyboard,
        "mouse": [["left", "r"], ["right", "zr"], ["middle", "rs"], ["wheelUp", "left"]],
        "middleDrag": true,
        "gain": 1.0,
    })
}
/// 悬浮窗的中心。
pub const CENTER: (i32, i32) = (1700, 900);

/// 一双手，代替系统的键鼠钩子。和钩子一样：没有要求监听时事件都归电脑，
/// 每个事件之后重新问一次要求，其他时候要等 `wake`。
#[derive(Clone, Default)]
pub struct Hands {
    listener: Arc<Mutex<Option<Arc<dyn Listener>>>>,
    told: Arc<Mutex<Wants>>,
    /// 电脑认为按着的键：收到过按下，还没收到松开。
    on_pc: Arc<Mutex<BTreeSet<String>>>,
    /// 为真时不能开始监听。
    pub broken: Arc<AtomicBool>,
    /// 下一次开始监听时先做这件事。
    pub starting: Arc<Mutex<Option<First>>>,
}
type First = Box<dyn FnOnce() + Send>;
impl Source for Hands {
    fn start(&self, listener: Arc<dyn Listener>) -> io::Result<Box<dyn Running>> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let first = self.starting.lock().unwrap().take();
        if let Some(first) = first {
            first();
        }
        *self.listener.lock().unwrap() = Some(listener);
        Ok(Box::new(Listening(self.clone())))
    }
}
struct Listening(Hands);
impl Running for Listening {
    fn wake(&self) {
        self.0.ask();
    }
}
impl Drop for Listening {
    fn drop(&mut self) {
        *self.0.listener.lock().unwrap() = None;
        self.0.ask();
    }
}
impl Hands {
    fn listener(&self) -> Option<Arc<dyn Listener>> {
        self.listener.lock().unwrap().clone()
    }
    fn ask(&self) {
        let wants = self.listener().map(|listener| listener.wants());
        *self.told.lock().unwrap() = wants.unwrap_or_default();
    }
    pub fn listening(&self) -> bool {
        self.listener().is_some()
    }
    /// 现在装着哪些钩子，光标停在哪里。
    pub fn wants(&self) -> Wants {
        *self.told.lock().unwrap()
    }
    /// 返回 true 表示被拦下，电脑收不到。
    pub fn send(&self, input: Input) -> bool {
        let told = self.wants();
        let heard = match input {
            Input::Key { .. } => told.keyboard,
            _ => told.mouse,
        };
        let Some(listener) = self.listener().filter(|_| heard) else {
            return false;
        };
        let taken = listener.input(input);
        self.ask();
        taken
    }
    /// 按下或松开。按着不放时，系统会不断重复按下。
    pub fn key(&self, name: &str, down: bool) -> bool {
        let key = match name {
            "Escape" => Key::ESCAPE,
            "Tab" => Key::TAB,
            name => Key::named(name).unwrap(),
        };
        let taken = self.send(Input::Key {
            key: Some(key),
            down,
            held_by_pc: down && self.on_pc().contains(name),
            shortcut: false,
        });
        let mut on_pc = self.on_pc.lock().unwrap();
        match (taken, down) {
            (true, _) => {}
            (false, true) => drop(on_pc.insert(name.to_owned())),
            (false, false) => drop(on_pc.remove(name)),
        }
        taken
    }
    pub fn tap(&self, name: &str) {
        self.key(name, true);
        self.key(name, false);
    }
    pub fn on_pc(&self) -> BTreeSet<String> {
        self.on_pc.lock().unwrap().clone()
    }
    pub fn click(&self, button: MouseInput, down: bool) -> bool {
        self.send(Input::Button { button, down })
    }
    pub fn slide(&self, dx: i32, dy: i32) -> bool {
        self.send(Input::Move { dx, dy })
    }
    pub fn lose(&self, reason: Loss) {
        if let Some(listener) = self.listener() {
            listener.lost(reason);
            self.ask();
        }
    }
}

pub struct Rig<B> {
    pub bench: Bench<B>,
    pub gamepad: Gamepad,
    pub pad: Pad,
    pub hands: Hands,
    pub views: Arc<Mutex<Vec<View>>>,
    pub pad_views: Arc<Mutex<Vec<PadView>>>,
    /// 悬浮手柄的时钟，微秒。换开发板也不会倒退。
    time: Arc<AtomicU64>,
    /// 悬浮手柄处理过多少轮。
    pub rounds: AtomicU64,
    /// 上一轮处理完说可以歇到什么时候，微秒。
    due: AtomicU64,
    /// 悬浮窗的页面回应过的 `PadView::beat`。
    answered: AtomicU64,
    /// 为真时页面卡住，不再回应。
    pub frozen: AtomicBool,
    /// 悬浮手柄要求关掉过几次。
    leaves: Arc<AtomicU64>,
    pub pushing: Arc<Pushing>,
}
/// 设备状态推送给界面的过程，可以让它卡住。
#[derive(Default)]
pub struct Pushing {
    pub stuck: AtomicBool,
    pub waiting: AtomicBool,
}
impl Pushing {
    /// 只卡住专门负责推送的线程。
    fn pass(&self) {
        if thread::current().name() != Some("gamepad-watch") {
            return;
        }
        while self.stuck.load(Ordering::SeqCst) {
            self.waiting.store(true, Ordering::SeqCst);
            thread::sleep(ms(1));
        }
        self.waiting.store(false, Ordering::SeqCst);
    }
}
impl Rig<SimLink> {
    pub fn report(&self) -> PadReport {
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
fn log<T: Clone + Send + 'static>(to: &Arc<Mutex<Vec<T>>>) -> impl Fn(&T) + Send + Sync + 'static {
    let to = to.clone();
    move |view| to.lock().unwrap().push(view.clone())
}
impl<B: Board> Rig<B> {
    pub fn new() -> Self {
        Self::build(None)
    }
    pub fn with_automation() -> Self {
        Self::build(Some(automation_limits(B::KIND)))
    }
    fn build(automation: Option<(Route, Limits)>) -> Self {
        let bench = Bench {
            link: Arc::new(Mutex::new(B::fresh())),
            refuse: Arc::default(),
            breaks: Arc::default(),
            hold: Arc::default(),
            automation,
            before_connected_hook: Arc::default(),
            before_end_pushed_hook: Arc::default(),
        };
        let (views, pad_views) = (Arc::default(), Arc::default());
        let (hands, time) = (Hands::default(), Arc::new(AtomicU64::new(0)));
        let pushing = Arc::<Pushing>::default();
        let leaves = Arc::<AtomicU64>::default();
        let (clock, gate, keep) = (time.clone(), pushing.clone(), log(&views));
        let leaving = leaves.clone();
        let (gamepad, pad) = Pad::wire_stepped(
            bench.clone(),
            hands.clone(),
            move |view: &View| {
                keep(view);
                gate.pass();
            },
            log(&pad_views),
            move || {
                leaving.fetch_add(1, Ordering::SeqCst);
            },
            move || {
                if let Some(act) = BEFORE_CLOCK.take() {
                    act();
                }
                Duration::from_micros(clock.load(Ordering::SeqCst))
            },
        );
        Self {
            bench,
            gamepad,
            pad,
            hands,
            views,
            pad_views,
            time,
            rounds: AtomicU64::new(0),
            due: AtomicU64::new(0),
            answered: AtomicU64::new(0),
            frozen: AtomicBool::new(false),
            leaves,
            pushing,
        }
    }
    pub fn leaves(&self) -> u64 {
        self.leaves.load(Ordering::SeqCst)
    }
    pub fn link(&self) -> B {
        self.bench.link.lock().unwrap().clone()
    }
    /// 每次连接都是一块新的开发板，它的时间从头开始。返回这时的 `View::epoch`。
    pub fn connect(&self, mode: Mode) -> u64 {
        self.connect_to(B::KIND, "COM3", mode)
    }
    pub fn connect_to(&self, kind: DeviceKind, port: &str, mode: Mode) -> u64 {
        *self.bench.link.lock().unwrap() = B::fresh();
        self.gamepad.connect(kind, port.into(), mode).unwrap();
        self.during(|| {
            while self.gamepad.state().connection == Phase::Connecting {
                thread::sleep(ms(1));
            }
        });
        assert_eq!(self.gamepad.state().connection, Phase::Connected);
        self.epoch()
    }
    pub fn epoch(&self) -> u64 {
        self.gamepad.state().epoch
    }
    /// 绕过悬浮手柄，直接按住这些键，没列出的都松开。
    pub fn press(&self, epoch: u64, keys: &[&str]) -> Result<(), Refused> {
        let buttons = keys.iter().map(|name| button(name).unwrap()).collect();
        let held = PadState {
            buttons,
            ..PadState::default()
        };
        self.gamepad.drive(epoch, held, (0, 0))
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
    /// 打开悬浮手柄，像用户那样交出键盘或键盘和鼠标。
    pub fn play(&self, grab: Grab) {
        self.pad.open(config(bindings()).unwrap()).unwrap();
        self.pad.set_center(Some(CENTER));
        self.pad.ready();
        self.pad.enter(grab).unwrap();
        self.advance(Duration::ZERO);
    }
    fn answer(&self) {
        let beat = self.pad_views.lock().unwrap().last().map(|view| view.beat);
        let Some(beat) = beat.filter(|_| !self.frozen.load(Ordering::SeqCst)) else {
            return;
        };
        if self.answered.swap(beat, Ordering::SeqCst) != beat {
            self.pad.alive();
        }
    }
    /// 推进时间。悬浮手柄只在它自己要求的时刻处理，要晚了就会在测试里表现出来。
    pub fn advance(&self, time: Duration) {
        let mut left = time;
        loop {
            self.rounds.fetch_add(1, Ordering::SeqCst);
            let rest = self.pad.step();
            let due = self.time.load(Ordering::SeqCst) + rest.as_micros() as u64;
            self.due.store(due, Ordering::SeqCst);
            self.answer();
            if left.is_zero() {
                return;
            }
            let slice = rest.clamp(ms(1), left.max(ms(1))).min(left);
            let micros = slice.as_micros() as u64;
            self.time.fetch_add(micros, Ordering::SeqCst);
            self.link().advance(slice);
            left -= slice;
        }
    }
    /// 像真的处理线程那样等：没有人叫醒，就歇到上一轮说的时刻才处理。
    /// `advance` 每次都先处理一轮，该叫醒却没叫醒的地方它看不出来。
    pub fn idle(&self, time: Duration) {
        for _ in 0..time.as_millis() {
            if self.pad.pending()
                || self.time.load(Ordering::SeqCst) >= self.due.load(Ordering::SeqCst)
            {
                self.advance(Duration::ZERO);
            }
            self.stall(ms(1));
        }
        if self.pad.pending() {
            self.advance(Duration::ZERO);
        }
    }
    /// 处理线程一直没有轮到，时间照样过去。
    pub fn stall(&self, time: Duration) {
        let micros = time.as_micros() as u64;
        self.time.fetch_add(micros, Ordering::SeqCst);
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
