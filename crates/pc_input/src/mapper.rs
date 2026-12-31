use crate::key::Key;
use input_port::manual::{Buttons, PadButton, PadState, StickPosition};
use std::collections::VecDeque;
use std::time::Duration;

/// 按住 Esc 这么久就是急停，不到就松开是关闭。
const STOP_HOLD: Duration = Duration::from_secs(1);
/// 滚轮每格按一下。按住和两下之间的间隔都要让主机采样得到。
const NOTCH: i32 = 120;
const PRESS: Duration = Duration::from_millis(60);
const GAP: Duration = Duration::from_millis(40);
/// 滚得再快，停手后也不会继续按太久。
const MAX_BACKLOG: Duration = Duration::from_millis(400);
/// 拖动不到这么远算单击，到这么远推满摇杆。
const DRAG_START: f64 = 8.0;
const DRAG_FULL: f64 = 160.0;
/// 鼠标这么久没动就还给电脑。键盘失灵时，这是拿回鼠标的最后办法。
const MOUSE_IDLE: Duration = Duration::from_secs(180);
/// 没人取走时只留最新的状态。
const MAX_STEPS: usize = 64;

/// 键盘和鼠标此刻归谁。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    /// 都归电脑。
    #[default]
    Paused,
    /// 键盘归主机，鼠标归电脑。
    Keys,
    /// 都归主机。
    All,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Right,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}
/// 一个键能做的事。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Button(PadButton),
    Stick(Side, Direction),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseInput {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    WheelUp,
    WheelDown,
}
/// 键位。没列出的键归电脑。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// 只用键盘时。
    pub keyboard: Vec<(Key, Action)>,
    /// 同时用鼠标时，右手不在键盘上，所以另有一套。
    pub with_mouse: Vec<(Key, Action)>,
    pub mouse: Vec<(MouseInput, Action)>,
    /// 按住中键拖动时推右摇杆，不拖动才算按下中键。
    pub middle_drag: bool,
    /// 电脑指针移动一格，主机指针移动多少。
    pub gain: f64,
}
/// 一次键鼠事件。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Key {
        /// 不能设成键位的键为空。
        key: Option<Key>,
        down: bool,
        /// 这次按下之前系统就认为它按着，也就是电脑那边的自动重复。
        held_by_pc: bool,
        /// Ctrl、Alt 或 Win 正按着。
        shortcut: bool,
    },
    Button {
        button: MouseInput,
        down: bool,
    },
    /// 一格为 120，向上为正。
    Wheel(i32),
    /// 向右、向下为正。
    Move {
        dx: i32,
        dy: i32,
    },
}
/// 要系统做的事。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wants {
    pub keyboard: bool,
    pub mouse: bool,
    /// 鼠标归主机期间，光标停在这个屏幕位置，之后回到原处。
    pub cursor: Option<(i32, i32)>,
    /// 按着东西，要不断确认系统仍把事件交给我们，否则收不到松开。
    pub check: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    Key(Key),
    Mouse(MouseInput),
}
/// 归主机的一次按下。实际松开之前一直归主机，不会漏给电脑。
#[derive(Clone, Copy, Debug)]
struct Hold {
    source: Source,
    /// 为空时已不起作用，只等它松开。
    action: Option<Action>,
}
/// 滚轮一格，或中键单击：按一下就松开。
#[derive(Clone, Copy, Debug)]
struct Tap {
    action: Action,
    from: Duration,
}
/// 按住中键拖动。离起点越远，摇杆推得越多。
#[derive(Clone, Copy, Debug, Default)]
struct Drag {
    x: f64,
    y: f64,
    moved: bool,
}
impl Drag {
    /// 推到底就停在边上，多走的不算。光标藏着，看不出拖过头多少，往回一动就要见效。
    fn pull(&mut self, dx: f64, dy: f64) {
        let (x, y) = (self.x + dx, self.y + dy);
        let reach = x.hypot(y);
        let kept = DRAG_FULL / reach.max(DRAG_FULL);
        (self.x, self.y) = (x * kept, y * kept);
        self.moved |= reach >= DRAG_START;
    }
    fn tilt(self) -> Option<StickPosition> {
        let part = |way: f64| (way / DRAG_FULL * f64::from(StickPosition::FULL)).round() as i16;
        self.moved.then(|| StickPosition {
            x: part(self.x),
            y: part(-self.y),
        })
    }
}

/// 决定每个键鼠事件归主机还是归电脑，并算出手柄的状态。
///
/// - 按下归谁，自动重复和松开就归谁，两边都不会留下按住不放的键。
/// - 暂停、交还鼠标或 [`Mapper::release`] 之后，还按着的键不再起作用，要松开重按。
/// - 鼠标只会因为 [`Mapper::enter`] 或 Tab 交给主机。
#[derive(Debug, Default)]
pub struct Mapper {
    config: Config,
    /// 是否使用键盘加鼠标的键位，也只有这时才能交出鼠标。
    pointer: bool,
    available: Buttons,
    phase: Phase,
    now: Duration,
    holds: Vec<Hold>,
    taps: Vec<Tap>,
    drag: Option<Drag>,
    wheel: i32,
    /// 从什么时候起按着 Esc，还不知道是关闭还是急停。
    escape_since: Option<Duration>,
    stop: bool,
    leave: bool,
    mouse_used_at: Duration,
    /// 不足一格的位移留到下次，慢慢移动也不会丢。
    motion: (f64, f64),
    travelled: (i64, i64),
    /// 此刻的状态、还没取走的状态，以及最后取走的状态。
    held: PadState,
    steps: VecDeque<PadState>,
    taken: PadState,
}

impl Mapper {
    /// 换键位。先松开全部，免得按下和松开对应不同的动作。
    pub fn configure(&mut self, config: Config) {
        self.release();
        self.config = config;
    }
    /// 设备的模式和按键。设备没有的按键，对应的键归电脑。
    pub fn set_device(&mut self, pointer: bool, available: Buttons) {
        if (pointer, available) == (self.pointer, self.available) {
            return;
        }
        self.release();
        (self.pointer, self.available) = (pointer, available);
        if !pointer && self.phase == Phase::All {
            self.enter(Phase::Keys, self.now);
        }
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// 设备不支持鼠标时，要交出鼠标也只交出键盘。
    pub fn enter(&mut self, phase: Phase, now: Duration) {
        self.now = self.now.max(now);
        let phase = match phase {
            Phase::All if !self.pointer => Phase::Keys,
            phase => phase,
        };
        if phase == self.phase {
            return;
        }
        if phase == Phase::Paused {
            self.retire(|_| true);
        } else {
            self.retire(|source| matches!(source, Source::Mouse(_)));
            self.stay();
        }
        self.phase = phase;
        self.mouse_used_at = self.now;
        self.settle();
    }
    /// 松开全部。还按着的键不再起作用，要松开重按。
    pub fn release(&mut self) {
        self.retire(|_| true);
        self.settle();
    }
    /// 再也收不到松开事件：全部松开并暂停，也不再等它们松开。
    pub fn lost(&mut self) {
        self.enter(Phase::Paused, self.now);
        self.holds.clear();
        self.stay();
    }
    /// 之前的 Esc 不再算数。已经满一秒的急停不收回。
    fn stay(&mut self) {
        self.escape_since = None;
        self.leave = false;
    }

    /// 返回 true 表示归主机，不能再交给电脑。
    pub fn input(&mut self, input: Input, now: Duration) -> bool {
        self.now = self.now.max(now);
        match input {
            Input::Key {
                key,
                down,
                held_by_pc,
                shortcut,
            } => key.is_some_and(|key| self.key(key, down, held_by_pc, shortcut)),
            Input::Button { button, down } => self.button(button, down),
            Input::Wheel(delta) => self.wheel(delta),
            Input::Move { dx, dy } => self.travel(dx.into(), dy.into()),
        }
    }
    fn key(&mut self, key: Key, down: bool, held_by_pc: bool, shortcut: bool) -> bool {
        let source = Source::Key(key);
        // 处理线程可能来晚了，先看是不是已经按满。
        if key == Key::ESCAPE && !down && !self.hold_escape() {
            self.leave |= self.escape_since.take().is_some();
        }
        if let Some(taken) = self.follow(source, down) {
            return taken;
        }
        if self.phase == Phase::Paused {
            return false;
        }
        // 出口必须随时有效，不看其他条件。
        if key == Key::ESCAPE {
            self.enter(Phase::Paused, self.now);
            if shortcut {
                return false;
            }
            self.escape_since = Some(self.now);
            return self.hold(source, None);
        }
        if held_by_pc || shortcut {
            return false;
        }
        if key == Key::TAB {
            if !self.pointer {
                return false;
            }
            let all = self.phase == Phase::All;
            self.enter(if all { Phase::Keys } else { Phase::All }, self.now);
            return self.hold(source, None);
        }
        let keys = match self.pointer {
            true => &self.config.with_mouse,
            false => &self.config.keyboard,
        };
        match self.offered(keys, key) {
            Some(action) => self.hold(source, Some(action)),
            None => false,
        }
    }
    fn button(&mut self, button: MouseInput, down: bool) -> bool {
        self.mouse_used_at = self.now;
        let source = Source::Mouse(button);
        if button == MouseInput::Middle && !down && self.drag.take().is_some_and(|drag| !drag.moved)
        {
            self.tap(button);
        }
        if let Some(taken) = self.follow(source, down) {
            return taken;
        }
        if self.phase != Phase::All {
            return false;
        }
        if button == MouseInput::Middle && self.config.middle_drag {
            self.drag = Some(Drag::default());
            return self.hold(source, None);
        }
        // 没有对应动作也拦下：鼠标已经交给主机，不能点到电脑上。
        let action = self.offered(&self.config.mouse, button);
        self.hold(source, action)
    }
    fn wheel(&mut self, delta: i32) -> bool {
        if self.phase != Phase::All {
            return false;
        }
        self.mouse_used_at = self.now;
        if self.wheel.signum() != delta.signum() {
            self.wheel = 0;
        }
        self.wheel += delta;
        while self.wheel.abs() >= NOTCH {
            self.wheel -= NOTCH * self.wheel.signum();
            self.tap(match delta > 0 {
                true => MouseInput::WheelUp,
                false => MouseInput::WheelDown,
            });
        }
        true
    }
    fn travel(&mut self, dx: f64, dy: f64) -> bool {
        if self.phase != Phase::All {
            return false;
        }
        self.mouse_used_at = self.now;
        if let Some(drag) = &mut self.drag {
            drag.pull(dx, dy);
            self.settle();
        } else {
            self.motion.0 += dx * self.config.gain;
            self.motion.1 += dy * self.config.gain;
        }
        true
    }
    /// 已经归主机的按下：自动重复和松开也归主机。新的按下返回空。
    fn follow(&mut self, source: Source, down: bool) -> Option<bool> {
        let at = self.holds.iter().position(|hold| hold.source == source);
        match at {
            Some(_) if down => Some(true),
            Some(at) => {
                self.holds.remove(at);
                self.settle();
                Some(true)
            }
            None if down => None,
            None => Some(false),
        }
    }
    fn hold(&mut self, source: Source, action: Option<Action>) -> bool {
        self.holds.push(Hold { source, action });
        self.settle();
        true
    }
    fn tap(&mut self, input: MouseInput) {
        let Some(action) = self.offered(&self.config.mouse, input) else {
            return;
        };
        // 换了方向，之前排着的就不要了。
        let now = self.now;
        self.taps
            .retain(|tap| tap.from <= now || tap.action == action);
        let from = (self.taps.last()).map_or(now, |tap| now.max(tap.from + PRESS + GAP));
        if from <= now + MAX_BACKLOG {
            self.taps.push(Tap { action, from });
        }
        self.settle();
    }
    fn offered<T: PartialEq>(&self, bound: &[(T, Action)], input: T) -> Option<Action> {
        let (_, action) = bound.iter().find(|(other, _)| *other == input)?;
        match action {
            Action::Button(button) if !self.available.contains(*button) => None,
            action => Some(*action),
        }
    }
    fn retire(&mut self, which: impl Fn(Source) -> bool) {
        for hold in self.holds.iter_mut().filter(|hold| which(hold.source)) {
            hold.action = None;
        }
        self.taps.clear();
        self.drag = None;
        self.wheel = 0;
        self.motion = (0.0, 0.0);
    }

    /// 时间到了就该发生的事。
    pub fn tick(&mut self, now: Duration) {
        self.now = self.now.max(now);
        self.hold_escape();
        if self.phase == Phase::All && self.now >= self.mouse_used_at + MOUSE_IDLE {
            self.enter(Phase::Keys, self.now);
        }
        self.settle();
    }
    /// Esc 按满了时间就要急停，返回是不是刚刚按满。
    fn hold_escape(&mut self) -> bool {
        let full = (self.escape_since).is_some_and(|since| self.now >= since + STOP_HOLD);
        if full {
            self.escape_since = None;
            self.stop = true;
        }
        full
    }
    /// 最晚什么时候要再调用一次 [`Mapper::tick`]。
    pub fn deadline(&self) -> Option<Duration> {
        let taps = self
            .taps
            .iter()
            .flat_map(|tap| [tap.from, tap.from + PRESS]);
        let stop = self.escape_since.map(|since| since + STOP_HOLD);
        taps.chain(stop).filter(|at| *at > self.now).min()
    }
    /// 按住 Esc 够久了，要急停。只报告一次。
    pub fn take_stop(&mut self) -> bool {
        std::mem::take(&mut self.stop)
    }
    /// Esc 没按满就松开了，要关闭悬浮手柄。只报告一次。
    pub fn take_leave(&mut self) -> bool {
        std::mem::take(&mut self.leave)
    }
    /// 正按着 Esc，按满就急停。
    pub fn stopping(&self) -> bool {
        self.escape_since.is_some()
    }
    /// `cursor` 不由这里决定，留空。
    pub fn wants(&self) -> Wants {
        let held = |mouse| {
            let mut sources = self.holds.iter().map(|hold| hold.source);
            sources.any(|source| matches!(source, Source::Mouse(_)) == mouse)
        };
        let active = self.phase != Phase::Paused;
        Wants {
            keyboard: active || held(false),
            mouse: self.phase == Phase::All || held(true),
            cursor: None,
            check: active && !self.held.is_neutral(),
        }
    }

    fn settle(&mut self) {
        let now = self.now;
        self.taps.retain(|tap| now < tap.from + PRESS + GAP);
        let state = self.state();
        if state == self.held {
            return;
        }
        self.held = state;
        let resting =
            |state: &PadState| [state.left, state.right].map(|at| at == StickPosition::default());
        match self.steps.back_mut() {
            // 摇杆只是换了位置，中间经过哪里不要紧；按下、松开和离开中位都不能省。
            Some(last) if last.buttons == state.buttons && resting(last) == resting(&state) => {
                *last = state;
            }
            _ => {
                if self.steps.len() == MAX_STEPS {
                    self.steps.clear();
                }
                self.steps.push_back(state);
            }
        }
    }
    fn state(&self) -> PadState {
        let mut buttons = Buttons::NONE;
        let mut pushed = [[false; 4]; 2];
        let taps = self.taps.iter();
        let taps = taps.filter(|tap| (tap.from..tap.from + PRESS).contains(&self.now));
        let holds = self.holds.iter().filter_map(|hold| hold.action);
        for action in holds.chain(taps.map(|tap| tap.action)) {
            match action {
                Action::Button(button) => buttons = buttons.with(button),
                Action::Stick(side, direction) => pushed[side as usize][direction as usize] = true,
            }
        }
        let [left, right] = pushed.map(tilt);
        PadState {
            buttons: cancel_opposites(buttons),
            left,
            right: self.drag.and_then(Drag::tilt).unwrap_or(right),
        }
    }

    /// 依次取走要交给设备的状态，以及这之前累计的指针位移。没有变化时为空。
    pub fn take(&mut self) -> Option<(PadState, (i32, i32))> {
        let whole = (self.motion.0.trunc(), self.motion.1.trunc());
        let step = self.steps.pop_front();
        if step.is_none() && whole == (0.0, 0.0) {
            return None;
        }
        self.motion.0 -= whole.0;
        self.motion.1 -= whole.1;
        let motion = (whole.0 as i32, whole.1 as i32);
        self.travelled.0 += i64::from(motion.0);
        self.travelled.1 += i64::from(motion.1);
        self.taken = step.unwrap_or(self.taken);
        Some((self.taken, motion))
    }
    /// 最后取走的状态。按着东西时要不断重复提交。
    pub fn current(&self) -> PadState {
        self.taken
    }
    /// 一共取走过多少位移。
    pub fn travelled(&self) -> (i64, i64) {
        self.travelled
    }
}

/// `pushed` 依次为上、下、左、右。相反的方向互相抵消，斜推也不超出圆形范围。
fn tilt([up, down, left, right]: [bool; 4]) -> StickPosition {
    let (x, y) = (
        i16::from(right) - i16::from(left),
        i16::from(up) - i16::from(down),
    );
    let reach = match x != 0 && y != 0 {
        true => 707,
        false => StickPosition::FULL,
    };
    StickPosition {
        x: x * reach,
        y: y * reach,
    }
}
/// 方向键的上下或左右同时按住时互相抵消：有的设备不能同时按，游戏的处理也不一致。
fn cancel_opposites(buttons: Buttons) -> Buttons {
    use PadButton::{Down, Left, Right, Up};
    let both = |a, b| buttons.contains(a) && buttons.contains(b);
    let (vertical, horizontal) = (both(Up, Down), both(Left, Right));
    let kept = buttons.iter().filter(|button| match button {
        Up | Down => !vertical,
        Left | Right => !horizontal,
        _ => true,
    });
    kept.collect()
}
