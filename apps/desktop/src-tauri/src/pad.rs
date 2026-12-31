//! 悬浮手柄的后端：把电脑的键盘和鼠标换算成手柄输入，交给 `Gamepad`。
//!
//! 键鼠事件在系统的钩子线程里到达，整台电脑的键鼠都在等它，所以那里只更新 `State`，
//! 由另一个线程交给设备、推送界面。持有 `state` 期间不碰 `Gamepad`，也不回调界面。

use crate::gamepad::{
    Backend, EndCause, Gamepad, Mode, Phase as Connection, Refused, View, button,
};
use input_port::manual::PadState;
use pc_input::{
    Action, Config, Direction, Input, Key, Listener, Loss, Mapper, MouseInput, Phase, Side, Wants,
};
use serde::{Deserialize, Serialize};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// 按着东西时，每隔这么久重新提交一次，要比驱动的 500 毫秒时限短得多。
const REPEAT: Duration = Duration::from_millis(100);
/// 鼠标移动时，状态最多这么快推送一次。
const PACE: Duration = Duration::from_millis(33);
/// 接管键鼠期间，每隔这么久问一次悬浮窗还在不在。它靠事件回应，不受浏览器放慢定时器的影响。
const BEAT: Duration = Duration::from_secs(1);
/// 悬浮窗这么久没有回应就暂停：看不到状态时，不能还占着键鼠。
const SILENCE: Duration = Duration::from_secs(5);
/// 没有别的事时，最多歇这么久。
const IDLE: Duration = Duration::from_secs(60);
/// 处理时出了错，隔这么久再来一轮，才会卸掉钩子并告诉界面。一直出错也不会占满处理器。
const RETRY: Duration = Duration::from_millis(100);

/// 电脑的键盘和鼠标此刻归谁。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Grab {
    /// 都归电脑。
    Paused,
    /// 设了键位的键归主机，鼠标归电脑。
    Keys,
    /// 鼠标也归主机。
    All,
}
impl From<Phase> for Grab {
    fn from(phase: Phase) -> Self {
        match phase {
            Phase::Paused => Self::Paused,
            Phase::Keys => Self::Keys,
            Phase::All => Self::All,
        }
    }
}
/// 不是用户自己要求的变化，要在悬浮窗上说明原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Notice {
    /// 前台窗口以管理员身份运行，Windows 不让我们看到它的输入。
    Elevated,
    /// 用户不在这个桌面：锁屏、断开远程桌面，或系统的权限提示等。
    Away,
    /// 系统不再把事件交给我们，或处理输入时出了错。
    Lost,
    /// 没有连接，或连接已经结束，原因见 `View`。
    NotConnected,
    /// 切换模式、主机操作，或弹出了对话框。
    Operating,
    /// 自动施工占用。
    Occupied,
    /// 悬浮窗没有回应。
    WindowSilent,
    /// 正在 PokoLoom 自己的窗口里打字或设置键位。
    Typing,
    /// 鼠标很久没动，已经还给电脑，键盘仍归主机。
    MouseIdle,
}
impl From<Loss> for Notice {
    fn from(loss: Loss) -> Self {
        match loss {
            Loss::Elevated => Self::Elevated,
            Loss::Away => Self::Away,
            Loss::Unheard => Self::Lost,
        }
    }
}
impl Notice {
    fn code(self) -> &'static str {
        match self {
            Self::NotConnected => "connection_closed",
            Self::Operating => "device_busy",
            Self::Occupied => "device_occupied",
            _ => "pad_paused",
        }
    }
}
/// 此刻为什么不能操作。
fn obstacle(view: &View) -> Option<Notice> {
    if view.connection != Connection::Connected {
        Some(Notice::NotConnected)
    } else if view.operating {
        Some(Notice::Operating)
    } else {
        view.occupied.then_some(Notice::Occupied)
    }
}

/// 一共移动了多少，右、下为正。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Moved {
    pub x: i64,
    pub y: i64,
}
/// 推送给界面的状态。设备实际收到了什么在 `gamepad::View` 里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PadView {
    /// 随每次变化增大，界面据此丢弃迟到的旧状态。
    pub version: u64,
    pub open: bool,
    pub grab: Grab,
    pub notice: Option<Notice>,
    pub moved: Moved,
    /// 每次变化时，悬浮窗都要调用 `Pad::alive`。
    pub beat: u64,
    /// 正按着 Esc，按满一秒就急停。
    pub stopping: bool,
}

/// 界面保存的键位。名称同 `pc_input::Key` 和 `gamepad::button`。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bindings {
    keyboard: Vec<(String, String)>,
    with_mouse: Vec<(String, String)>,
    mouse: Vec<(String, String)>,
    middle_drag: bool,
    gain: f64,
}
/// 有不认识的名称，或灵敏度不合理时返回空。
pub fn config(raw: serde_json::Value) -> Option<Config> {
    let Bindings {
        keyboard,
        with_mouse,
        mouse,
        middle_drag,
        gain,
    } = serde_json::from_value(raw).ok()?;
    fn all<T>(
        pairs: &[(String, String)],
        input: impl Fn(&str) -> Option<T>,
    ) -> Option<Vec<(T, Action)>> {
        let pairs = pairs.iter();
        pairs
            .map(|(from, to)| Some((input(from)?, action(to)?)))
            .collect()
    }
    let config = Config {
        keyboard: all(&keyboard, Key::named)?,
        with_mouse: all(&with_mouse, Key::named)?,
        mouse: all(&mouse, mouse_input)?,
        middle_drag,
        gain,
    };
    (0.1..=10.0).contains(&gain).then_some(config)
}
fn action(name: &str) -> Option<Action> {
    let stick = |side, direction| Some(Action::Stick(side, direction));
    match name {
        "leftStickUp" => stick(Side::Left, Direction::Up),
        "leftStickDown" => stick(Side::Left, Direction::Down),
        "leftStickLeft" => stick(Side::Left, Direction::Left),
        "leftStickRight" => stick(Side::Left, Direction::Right),
        "rightStickUp" => stick(Side::Right, Direction::Up),
        "rightStickDown" => stick(Side::Right, Direction::Down),
        "rightStickLeft" => stick(Side::Right, Direction::Left),
        "rightStickRight" => stick(Side::Right, Direction::Right),
        name => button(name).map(Action::Button),
    }
}
fn mouse_input(name: &str) -> Option<MouseInput> {
    Some(match name {
        "left" => MouseInput::Left,
        "right" => MouseInput::Right,
        "middle" => MouseInput::Middle,
        "back" => MouseInput::Back,
        "forward" => MouseInput::Forward,
        "wheelUp" => MouseInput::WheelUp,
        "wheelDown" => MouseInput::WheelDown,
        _ => return None,
    })
}

/// 键鼠事件的来源。测试换成假的。
pub trait Source: Send + Sync + 'static {
    /// 开始把事件交给 `listener`。返回值丢弃后不再有事件，也不再拦截。
    fn start(&self, listener: Arc<dyn Listener>) -> io::Result<Box<dyn Running>>;
}
pub trait Running: Send {
    /// `Listener::wants` 的答案变了。
    fn wake(&self);
}
/// 系统的键鼠。
pub struct SystemSource;
impl Source for SystemSource {
    #[cfg(windows)]
    fn start(&self, listener: Arc<dyn Listener>) -> io::Result<Box<dyn Running>> {
        Ok(Box::new(pc_input::hook::Hooks::start(listener)?))
    }
    #[cfg(not(windows))]
    fn start(&self, _: Arc<dyn Listener>) -> io::Result<Box<dyn Running>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
#[cfg(windows)]
impl Running for pc_input::hook::Hooks {
    fn wake(&self) {
        pc_input::hook::Hooks::wake(self)
    }
}

struct State {
    mapper: Mapper,
    /// 开着的是第几次打开的，关着时为空。
    session: Option<u64>,
    opened: u64,
    /// 刚打开，悬浮窗还没有显示出来。
    starting: bool,
    notice: Option<Notice>,
    /// 见过的最新的 `View::version`。
    device: u64,
    /// 见 `Gamepad::drive`。
    epoch: u64,
    /// 悬浮窗中心在屏幕上的位置。
    center: Option<(i32, i32)>,
    beat: u64,
    asked_at: Duration,
    answered_at: Duration,
    submitted_at: Duration,
    pushed_at: Duration,
    /// 上次告诉事件来源的要求。
    wanted: Wants,
    /// 有新的事要处理。
    work: bool,
    last: Option<PadView>,
}
impl State {
    fn active(&self) -> bool {
        self.mapper.phase() != Phase::Paused
    }
    /// 松开全部并把键鼠还给电脑。
    fn pause(&mut self, notice: Option<Notice>, now: Duration) {
        if self.active() {
            self.mapper.enter(Phase::Paused, now);
            self.notice = notice;
        }
    }
    /// 用户要用键盘，或者系统不再把键鼠交给我们。悬浮窗刚打开、正在切换模式时已经是暂停的，
    /// 但接下来会自动接管键盘，也要作废。
    fn interrupt(&mut self, notice: Option<Notice>, now: Duration) {
        self.pause(notice, now);
        if std::mem::take(&mut self.starting) || self.notice == Some(Notice::Operating) {
            self.notice = notice;
        }
    }
    /// 设备上的输入已经被清空：还按着的键不再起作用，还没提交的也不要了。
    fn forget(&mut self) {
        self.mapper.release();
        while self.mapper.take().is_some() {}
    }
    fn wants(&self) -> Wants {
        let cursor = self.center.filter(|_| self.mapper.phase() == Phase::All);
        Wants {
            cursor,
            ..self.mapper.wants()
        }
    }
}

type Notify = Box<dyn Fn(&PadView) + Send + Sync>;
type Leave = Box<dyn Fn() + Send + Sync>;
type Clock = Box<dyn Fn() -> Duration + Send + Sync>;
struct Inner {
    gamepad: Gamepad,
    source: Box<dyn Source>,
    notify: Notify,
    leave: Leave,
    clock: Clock,
    /// 自己开线程处理。测试里关掉，由测试调用 `Pad::step`。
    threaded: bool,
    state: Mutex<State>,
    changed: Condvar,
    running: Mutex<Option<Box<dyn Running>>>,
}

/// 悬浮手柄。只在用户打开后才监听键鼠，任何意外都松开全部并暂停，不自动恢复。
#[derive(Clone)]
pub struct Pad(Arc<Inner>);

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pad {
    /// 连同 `Gamepad` 一起建好：设备状态的每次变化都先让悬浮手柄知道，再告诉界面。
    /// `on_device` 和 `on_pad` 在状态变化时调用，可能来自任意线程。`on_leave` 在用户按 Esc
    /// 要关掉悬浮窗时调用，这时已经全部松开并暂停，由调用方关窗口和调用 `close`。
    pub fn wire(
        backend: impl Backend,
        source: impl Source,
        on_device: impl Fn(&View) + Send + Sync + 'static,
        on_pad: impl Fn(&PadView) + Send + Sync + 'static,
        on_leave: impl Fn() + Send + Sync + 'static,
    ) -> (Gamepad, Self) {
        let start = Instant::now();
        let (leave, clock) = (Box::new(on_leave), Box::new(move || start.elapsed()));
        Self::wire_with(backend, source, on_device, on_pad, leave, clock, true)
    }
    /// 时间由 `clock` 给出，要由调用方不断调用 `step`，不开线程。
    pub fn wire_stepped(
        backend: impl Backend,
        source: impl Source,
        on_device: impl Fn(&View) + Send + Sync + 'static,
        on_pad: impl Fn(&PadView) + Send + Sync + 'static,
        on_leave: impl Fn() + Send + Sync + 'static,
        clock: impl Fn() -> Duration + Send + Sync + 'static,
    ) -> (Gamepad, Self) {
        let (leave, clock) = (Box::new(on_leave), Box::new(clock));
        Self::wire_with(backend, source, on_device, on_pad, leave, clock, false)
    }
    fn wire_with(
        backend: impl Backend,
        source: impl Source,
        on_device: impl Fn(&View) + Send + Sync + 'static,
        on_pad: impl Fn(&PadView) + Send + Sync + 'static,
        leave: Leave,
        clock: Clock,
        threaded: bool,
    ) -> (Gamepad, Self) {
        let follower: Arc<OnceLock<Weak<Inner>>> = Arc::default();
        let pad = follower.clone();
        let gamepad = Gamepad::new(backend, move |view| {
            if let Some(pad) = pad.get().and_then(Weak::upgrade) {
                pad.follow(view);
            }
            on_device(view);
        });
        let pad = Self(Arc::new(Inner {
            gamepad: gamepad.clone(),
            source: Box::new(source),
            notify: Box::new(on_pad),
            leave,
            clock,
            threaded,
            state: Mutex::new(State {
                mapper: Mapper::default(),
                session: None,
                opened: 0,
                starting: false,
                notice: None,
                device: 0,
                epoch: 0,
                center: None,
                beat: 0,
                asked_at: Duration::ZERO,
                answered_at: Duration::ZERO,
                submitted_at: Duration::ZERO,
                pushed_at: Duration::ZERO,
                wanted: Wants::default(),
                work: false,
                last: None,
            }),
            changed: Condvar::new(),
            running: Mutex::default(),
        }));
        let _ = follower.set(Arc::downgrade(&pad.0));
        (gamepad, pad)
    }

    /// 取当前状态，有变化时先通知界面。
    pub fn state(&self) -> PadView {
        self.0.publish()
    }
    /// 打开。先不接管键鼠，等悬浮窗显示出来调用 `ready`。已经打开时只换键位。
    pub fn open(&self, config: Config) -> Result<(), &'static str> {
        let view = self.0.gamepad.state();
        if view.connection != Connection::Connected {
            return Err(Notice::NotConnected.code());
        }
        self.0.follow(&view);
        let session = {
            let mut state = self.0.state();
            state.mapper.configure(config);
            if state.session.is_some() {
                return Ok(());
            }
            state.opened += 1;
            state.session = Some(state.opened);
            state.starting = true;
            state.notice = None;
            state.wanted = Wants::default();
            state.opened
        };
        if let Err(error) = self.run(session) {
            eprintln!("不能监听键盘和鼠标：{error}");
            self.close();
            return Err("pad_input_failed");
        }
        self.state();
        Ok(())
    }
    fn run(&self, session: u64) -> io::Result<()> {
        let running = self.0.source.start(self.0.clone())?;
        {
            let mut slot = lock(&self.0.running);
            // 打开到一半就关闭了。
            if self.0.state().session != Some(session) {
                return Ok(());
            }
            *slot = Some(running);
        }
        if self.0.threaded {
            let inner = self.0.clone();
            let thread = thread::Builder::new().name("pad".into());
            thread.spawn(move || inner.pump(session))?;
        }
        Ok(())
    }
    /// 悬浮窗显示出来了。刚打开时从这里开始接管键盘，窗口自己重新载入不会恢复操作。
    pub fn ready(&self) -> PadView {
        // 失败的原因已经记下，会显示在悬浮窗上。
        let _ = self.take_over(Phase::Keys, |state| state.starting);
        self.state()
    }
    /// 关闭并松开全部。返回时已经不再拦截任何事件。
    pub fn close(&self) {
        {
            let mut state = self.0.state();
            if state.session.take().is_none() {
                return;
            }
            state.mapper.lost();
            state.starting = false;
            state.notice = None;
        }
        // 钩子线程可能正等着 `state`，不能持有它等线程结束。
        let running = lock(&self.0.running).take();
        drop(running);
        self.0.touch(self.0.state());
        self.state();
    }
    /// 把键盘，或键盘和鼠标交给主机，或都还给电脑。只在用户明确要求时调用。
    pub fn enter(&self, grab: Grab) -> Result<(), &'static str> {
        match grab {
            Grab::Paused => {
                self.pause(None);
                Ok(())
            }
            Grab::Keys => self.take_over(Phase::Keys, |_| true),
            Grab::All => self.take_over(Phase::All, |_| true),
        }
    }
    /// `wanted` 判断此刻还要不要接管。和接管在同一次加锁里进行，中间不会再出别的事。
    fn take_over(&self, phase: Phase, wanted: fn(&State) -> bool) -> Result<(), &'static str> {
        loop {
            let view = self.0.gamepad.state();
            self.0.follow(&view);
            let now = self.0.now();
            let mut state = self.0.state();
            // 设备状态刚刚又变了，重新看一次。变化可能已经记下、还没推送过来，所以不能只看收到的推送。
            // 推送时不持有设备的锁，这里先后拿两把锁不会互相等。
            if state.device > view.version || self.0.gamepad.outdated(&view) {
                continue;
            }
            if state.session.is_none() {
                return Err("pad_closed");
            }
            if !wanted(&state) {
                return Ok(());
            }
            let problem = obstacle(&view);
            state.starting = false;
            state.notice = problem;
            if problem.is_none() {
                if state.epoch != view.epoch {
                    state.forget();
                    state.epoch = view.epoch;
                }
                state.asked_at = now;
                state.answered_at = now;
                state.mapper.enter(phase, now);
            }
            self.0.touch(state);
            return problem.map_or(Ok(()), |problem| Err(problem.code()));
        }
    }
    pub fn pause(&self, notice: Option<Notice>) {
        let mut state = self.0.state();
        state.interrupt(notice, self.0.now());
        self.0.touch(state);
    }
    /// 换键位。还按着的键不再起作用，要松开重按。
    pub fn configure(&self, config: Config) {
        let mut state = self.0.state();
        state.mapper.configure(config);
        self.0.touch(state);
    }
    /// 切换操作模式。切换时会松开全部；正在操作的话，之后键盘继续归主机，鼠标要重新交出。
    pub fn set_mode(&self, mode: Mode) -> Result<(), &'static str> {
        let active = self.0.state().active();
        self.0.gamepad.set_mode(mode)?;
        if active {
            // 模式已经换好。不能继续的话，原因已经记下，会显示在悬浮窗上。
            let paused_by_this = |state: &State| state.notice == Some(Notice::Operating);
            let _ = self.take_over(Phase::Keys, paused_by_this);
        }
        Ok(())
    }
    /// 悬浮窗回应了一次 `PadView::beat`。
    pub fn alive(&self) {
        self.0.state().answered_at = self.0.now();
    }
    /// 悬浮窗中心在屏幕上的位置。鼠标归主机期间，光标停在那里。
    pub fn set_center(&self, center: Option<(i32, i32)>) {
        let mut state = self.0.state();
        state.center = center;
        self.0.touch(state);
    }
    /// 处理一轮：到点的事、要交给设备的输入、要推送的状态。返回最多可以歇多久。
    pub fn step(&self) -> Duration {
        self.0.step()
    }
    /// 有没有还没处理的变化。处理线程歇着时靠它提前醒来；自己调用 `step` 的一方也要照着做。
    pub fn pending(&self) -> bool {
        self.0.state().work
    }
}

impl Inner {
    fn now(&self) -> Duration {
        (self.clock)()
    }
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
    /// 改过状态之后，让处理线程马上来看。
    fn touch(&self, mut state: MutexGuard<'_, State>) {
        state.work = true;
        drop(state);
        self.changed.notify_all();
    }
    /// 设备状态变化时调用。
    fn follow(&self, view: &View) {
        let now = self.now();
        let mut state = self.state();
        if view.version < state.device {
            return;
        }
        state.device = view.version;
        if let Some(capabilities) = &view.capabilities {
            let buttons = capabilities.buttons.iter();
            let buttons = buttons.filter_map(|name| button(name)).collect();
            let pointer = view.mode == Mode::Pointer;
            state.mapper.set_device(pointer, buttons);
        }
        if let Some(problem) = obstacle(view) {
            state.pause(Some(problem), now);
        }
        self.touch(state);
    }
    fn pump(&self, session: u64) {
        loop {
            // 先看有没有关闭，再处理一轮，关闭时的松开才一定会提交。
            let open = self.state().session == Some(session);
            let rest = catch_unwind(AssertUnwindSafe(|| self.step())).unwrap_or_else(|_| {
                // 出错时没有人提交输入，不能还占着键鼠。设备上的由驱动到时限松开。
                let now = self.now();
                let mut state = self.state();
                state.interrupt(Some(Notice::Lost), now);
                state.mapper.lost();
                RETRY
            });
            if !open {
                return;
            }
            let state = self.state();
            if !state.work {
                let _ = self.changed.wait_timeout(state, rest);
            }
        }
    }
    fn step(&self) -> Duration {
        let now = self.now();
        let (stop, leave) = {
            let mut state = self.state();
            state.work = false;
            let before = state.mapper.phase();
            state.mapper.tick(now);
            if (before, state.mapper.phase()) == (Phase::All, Phase::Keys) {
                state.notice = Some(Notice::MouseIdle);
            }
            if state.active() && now >= state.answered_at + SILENCE {
                state.pause(Some(Notice::WindowSilent), now);
            } else if state.active() && now >= state.asked_at + BEAT {
                state.asked_at = now;
                state.beat += 1;
            }
            (state.mapper.take_stop(), state.mapper.take_leave())
        };
        if stop {
            self.gamepad.request_end(EndCause::EmergencyStop);
        }
        while let Some((epoch, held, motion)) = self.next(now) {
            self.submit(epoch, held, motion, now);
        }
        self.wake();
        self.publish();
        // 松开已经交给设备，这时才关。
        if leave {
            (self.leave)();
        }

        let state = self.state();
        let repeat = !state.mapper.current().is_neutral();
        let pushed = state.last.as_ref().map(|last| last.moved);
        let moving = pushed.is_some_and(|moved| moved != travelled(&state.mapper));
        [
            state.mapper.deadline(),
            repeat.then_some(state.submitted_at + REPEAT),
            state.active().then_some(state.asked_at + BEAT),
            moving.then_some(state.pushed_at + PACE),
        ]
        .into_iter()
        .flatten()
        .min()
        .map_or(IDLE, |at| at.saturating_sub(now))
    }
    /// 接下来要交给设备的输入：有变化时依次取出，没有变化时按时重复。
    fn next(&self, now: Duration) -> Option<(u64, PadState, (i32, i32))> {
        let mut state = self.state();
        let (held, motion) = state.mapper.take().or_else(|| {
            let held = state.mapper.current();
            let due = !held.is_neutral() && now >= state.submitted_at + REPEAT;
            due.then_some((held, (0, 0)))
        })?;
        state.submitted_at = now;
        Some((state.epoch, held, motion))
    }
    fn submit(&self, epoch: u64, held: PadState, motion: (i32, i32), now: Duration) {
        match self.gamepad.drive(epoch, held, motion) {
            Ok(()) => {}
            Err(Refused::Cleared(epoch)) => {
                let mut state = self.state();
                state.epoch = epoch;
                state.forget();
            }
            Err(Refused::Unavailable) => {
                // 先按设备的状态说明原因；它还没来得及更新时也不能继续。
                self.follow(&self.gamepad.state());
                let mut state = self.state();
                state.pause(Some(Notice::NotConnected), now);
                state.forget();
            }
        }
    }
    /// 要求变了就告诉事件来源。
    fn wake(&self) {
        let changed = {
            let mut state = self.state();
            let wants = state.wants();
            std::mem::replace(&mut state.wanted, wants) != wants
        };
        if changed && let Some(running) = &*lock(&self.running) {
            running.wake();
        }
    }
    fn publish(&self) -> PadView {
        let now = self.now();
        let (view, changed) = {
            let mut state = self.state();
            let last = state.last.as_ref();
            // 只是移动时不必逐次推送。
            let moved = match last {
                Some(last) if now < state.pushed_at + PACE => last.moved,
                _ => travelled(&state.mapper),
            };
            let mut view = PadView {
                version: last.map_or(0, |last| last.version),
                open: state.session.is_some(),
                grab: state.mapper.phase().into(),
                notice: state.notice,
                moved,
                beat: state.beat,
                stopping: state.mapper.stopping(),
            };
            let changed = last != Some(&view);
            if changed {
                view.version += 1;
                state.pushed_at = now;
                state.last = Some(view.clone());
            }
            (view, changed)
        };
        if changed {
            (self.notify)(&view);
        }
        view
    }
}
fn travelled(mapper: &Mapper) -> Moved {
    let (x, y) = mapper.travelled();
    Moved { x, y }
}

impl Listener for Inner {
    fn input(&self, input: Input) -> bool {
        let now = self.now();
        let mut state = self.state();
        let before = state.mapper.phase();
        let taken = state.mapper.input(input, now);
        let switched = state.mapper.phase() != before;
        if switched {
            // 用户自己用 Esc 或 Tab 换的，不用说明原因。
            state.notice = None;
        }
        // 带修饰键的 Esc 留给电脑，但已经暂停：松开和新的状态不能等到下一次重复或心跳。
        if taken || switched {
            self.touch(state);
        }
        taken
    }
    fn wants(&self) -> Wants {
        self.state().wants()
    }
    fn lost(&self, reason: Loss) {
        let now = self.now();
        let mut state = self.state();
        state.interrupt(Some(reason.into()), now);
        state.mapper.lost();
        self.touch(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::{DeviceKind, SystemBackend};

    /// 自动施工还没有接进软件，这里直接给出它占用设备时的状态。
    #[test]
    fn automation_taking_over_pauses_and_says_why() {
        struct Quiet;
        impl Source for Quiet {
            fn start(&self, _: Arc<dyn Listener>) -> io::Result<Box<dyn Running>> {
                Ok(Box::new(Quiet))
            }
        }
        impl Running for Quiet {
            fn wake(&self) {}
        }
        let clock = || Duration::ZERO;
        let (gamepad, pad) = Pad::wire_stepped(SystemBackend, Quiet, |_| {}, |_| {}, || {}, clock);
        let kind = DeviceKind::SimulatedTwinjoy;
        gamepad.connect(kind, String::new(), Mode::Gamepad).unwrap();
        while gamepad.state().connection == Connection::Connecting {
            thread::sleep(Duration::from_millis(1));
        }
        pad.open(Config::default()).unwrap();
        assert_eq!(pad.ready().grab, Grab::Keys);

        let view = View {
            version: u64::MAX,
            occupied: true,
            ..gamepad.state()
        };
        pad.0.follow(&view);
        let shown = pad.state();
        assert_eq!(
            (shown.grab, shown.notice),
            (Grab::Paused, Some(Notice::Occupied))
        );
    }
}
