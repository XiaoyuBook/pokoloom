//! 键鼠归属和手柄状态。属性测试失败时用 PC_INPUT_SEED=<种子> 重放。

use input_port::manual::{Buttons, PadButton, PadState, StickPosition};
use pc_input::{Action, Config, Direction, Input, Key, Mapper, MouseInput, Phase, Side, Wants};
use std::collections::HashMap;
use std::time::Duration;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn key(name: &str) -> Key {
    match name {
        "Escape" => Key::ESCAPE,
        "Tab" => Key::TAB,
        name => Key::named(name).unwrap(),
    }
}
fn button(button: PadButton) -> Action {
    Action::Button(button)
}
fn at(x: i16, y: i16) -> StickPosition {
    StickPosition { x, y }
}
fn holding(buttons: &[PadButton]) -> PadState {
    PadState {
        buttons: buttons.iter().copied().collect(),
        ..PadState::default()
    }
}
fn config() -> Config {
    let left = |direction| Action::Stick(Side::Left, direction);
    let shared = [
        (key("KeyW"), left(Direction::Up)),
        (key("KeyS"), left(Direction::Down)),
        (key("KeyA"), left(Direction::Left)),
        (key("KeyD"), left(Direction::Right)),
        (key("Digit1"), button(PadButton::Left)),
        (key("Digit2"), button(PadButton::Right)),
        (key("Digit3"), button(PadButton::Up)),
        (key("Digit4"), button(PadButton::Down)),
        (key("KeyC"), button(PadButton::C)),
    ];
    let with = |own: &[(Key, Action)]| shared.iter().chain(own).copied().collect();
    Config {
        keyboard: with(&[(key("KeyL"), button(PadButton::A))]),
        with_mouse: with(&[(key("KeyE"), button(PadButton::A))]),
        mouse: vec![
            (MouseInput::Left, button(PadButton::R)),
            (MouseInput::Right, button(PadButton::Zr)),
            (MouseInput::Middle, button(PadButton::RightStick)),
            (MouseInput::Back, button(PadButton::B)),
            (MouseInput::WheelUp, button(PadButton::Left)),
            (MouseInput::WheelDown, button(PadButton::Right)),
        ],
        middle_drag: true,
        gain: 1.0,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Nothing,
    Leave,
    Stop,
}
/// 一双手：按真实系统的规矩发出事件，时间由测试推进。
struct Hands {
    mapper: Mapper,
    now: Duration,
}
impl Hands {
    fn new(pointer: bool, phase: Phase) -> Self {
        let mut mapper = Mapper::default();
        mapper.configure(config());
        mapper.set_device(pointer, Buttons::ALL);
        mapper.enter(phase, Duration::ZERO);
        Self {
            mapper,
            now: Duration::ZERO,
        }
    }
    fn send(&mut self, input: Input) -> bool {
        self.mapper.input(input, self.now)
    }
    fn key(&mut self, name: &str, down: bool) -> bool {
        self.send(Input::Key {
            key: Some(key(name)),
            down,
            held_by_pc: false,
            shortcut: false,
        })
    }
    fn mouse(&mut self, button: MouseInput, down: bool) -> bool {
        self.send(Input::Button { button, down })
    }
    fn wait(&mut self, time: Duration) {
        self.now += time;
        self.mapper.tick(self.now);
    }
    /// 取走全部变化，返回经过的状态。
    fn steps(&mut self) -> Vec<PadState> {
        std::iter::from_fn(|| self.mapper.take())
            .map(|step| step.0)
            .collect()
    }
    fn state(&mut self) -> PadState {
        self.steps();
        self.mapper.current()
    }
    /// Esc 要求做的事，取走后就没有了。
    fn asked(&mut self) -> Asked {
        match (self.mapper.take_stop(), self.mapper.take_leave()) {
            (false, false) => Asked::Nothing,
            (false, true) => Asked::Leave,
            (true, false) => Asked::Stop,
            (true, true) => panic!("急停和关闭只能有一个"),
        }
    }
    fn motion(&mut self) -> (i32, i32) {
        std::iter::from_fn(|| self.mapper.take())
            .fold((0, 0), |sum, (_, step)| (sum.0 + step.0, sum.1 + step.1))
    }
}

#[test]
fn every_tap_is_reported_however_short() {
    let mut hands = Hands::new(false, Phase::Keys);
    for name in ["KeyL", "KeyL", "KeyW"] {
        assert!(hands.key(name, true) && hands.key(name, false));
    }
    let up = PadState {
        left: at(0, 1000),
        ..PadState::default()
    };
    let (a, none) = (holding(&[PadButton::A]), PadState::default());
    assert_eq!(hands.steps(), [a, none, a, none, up, none]);
}

#[test]
fn sticks_stay_in_a_circle_and_opposites_cancel() {
    let mut hands = Hands::new(false, Phase::Keys);
    hands.key("KeyW", true);
    hands.key("KeyD", true);
    assert_eq!(hands.state().left, at(707, 707));
    hands.key("KeyS", true);
    assert_eq!(hands.state().left, at(1000, 0));
    hands.key("KeyA", true);
    assert_eq!(hands.state().left, at(0, 0));
    hands.key("Digit1", true);
    hands.key("KeyL", true);
    assert_eq!(
        hands.state().buttons,
        holding(&[PadButton::Left, PadButton::A]).buttons
    );
    hands.key("Digit2", true);
    assert_eq!(hands.state(), holding(&[PadButton::A]));
    hands.key("Digit1", false);
    assert_eq!(hands.state(), holding(&[PadButton::Right, PadButton::A]));
    hands.key("Digit3", true);
    assert_eq!(
        hands.state(),
        holding(&[PadButton::Up, PadButton::Right, PadButton::A])
    );
    hands.key("Digit4", true);
    assert_eq!(hands.state(), holding(&[PadButton::Right, PadButton::A]));
}

#[test]
fn the_computer_keeps_shortcuts_unbound_keys_and_what_it_already_holds() {
    let mut hands = Hands::new(false, Phase::Keys);
    let press = |key, held_by_pc, shortcut| Input::Key {
        key,
        down: true,
        held_by_pc,
        shortcut,
    };
    let c = Some(key("KeyC"));
    for input in [
        press(None, false, false),
        press(c, false, true),
        press(c, true, false),
        press(Some(key("KeyM")), false, false),
    ] {
        assert!(!hands.send(input), "{input:?}");
    }
    assert!(!hands.key("KeyC", false), "放行的按下，松开也要放行");
    // 主机已经按着的键不会因为后来按了 Ctrl 就漏给电脑。
    assert!(hands.key("KeyC", true));
    assert!(hands.send(press(c, false, true)));
    assert!(hands.key("KeyC", false));
    // 设备没有的键归电脑。
    hands
        .mapper
        .set_device(false, Buttons::NONE.with(PadButton::A));
    assert!(!hands.key("KeyC", true));
    assert!(hands.key("KeyL", true));
}

/// 按下就暂停，一秒内松开是关闭，按满一秒是急停。
#[test]
fn escape_always_pauses_then_leaves_or_stops() {
    for (held_by_pc, shortcut) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut hands = Hands::new(true, Phase::All);
        hands.key("KeyW", true);
        hands.mouse(MouseInput::Left, true);
        hands.steps();
        let taken = hands.send(Input::Key {
            key: Some(Key::ESCAPE),
            down: true,
            held_by_pc,
            shortcut,
        });
        assert_eq!(taken, !shortcut, "带 Ctrl 等的组合键仍交给电脑");
        assert_eq!(hands.mapper.phase(), Phase::Paused);
        assert_eq!(hands.steps(), [PadState::default()]);
        assert_eq!(hands.mapper.stopping(), !shortcut);
        hands.wait(ms(999));
        assert_eq!(hands.asked(), Asked::Nothing, "还没松开，也没按满一秒");
        hands.wait(ms(1));
        let stop = if shortcut {
            Asked::Nothing
        } else {
            Asked::Stop
        };
        assert_eq!(hands.asked(), stop);
        assert!(!hands.mapper.stopping());
        hands.wait(ms(5000));
        assert_eq!(hands.key("Escape", false), !shortcut);
        assert_eq!(
            hands.asked(),
            Asked::Nothing,
            "只报告一次，急停之后也不再关闭"
        );
    }
    let mut hands = Hands::new(false, Phase::Keys);
    hands.key("Escape", true);
    hands.wait(ms(900));
    assert!(hands.key("Escape", false));
    assert_eq!(hands.asked(), Asked::Leave);
    hands.wait(ms(900));
    assert_eq!(hands.asked(), Asked::Nothing);
    assert!(!hands.key("Escape", true), "暂停之后 Esc 归电脑");
    assert!(!hands.key("Escape", false));
    assert_eq!(hands.asked(), Asked::Nothing);
}

/// 处理线程来晚了，松开先到：按满了一秒就是急停，不能漏掉，更不能当成关闭。
#[test]
fn a_full_hold_stops_even_when_the_release_is_seen_first() {
    for (held, asked) in [
        (999, Asked::Leave),
        (1000, Asked::Stop),
        (30_000, Asked::Stop),
    ] {
        let mut hands = Hands::new(false, Phase::Keys);
        hands.key("Escape", true);
        hands.now += ms(held);
        assert!(hands.key("Escape", false));
        assert_eq!(hands.asked(), asked, "{held}");
        hands.wait(ms(2000));
        assert_eq!(hands.asked(), Asked::Nothing);
    }
}

/// 按过 Esc 又要继续操作，或者已经收不到松开，都不再关闭；急停则一定会报告。
#[test]
fn only_the_latest_wish_counts_but_a_stop_is_never_taken_back() {
    let returns: [fn(&mut Hands); 2] = [
        |hands| hands.mapper.enter(Phase::Keys, hands.now),
        |hands| hands.mapper.lost(),
    ];
    for again in returns {
        for held in [500, 1500] {
            let mut hands = Hands::new(false, Phase::Keys);
            hands.key("Escape", true);
            again(&mut hands);
            hands.now += ms(held);
            hands.key("Escape", false);
            hands.wait(ms(2000));
            assert_eq!(hands.asked(), Asked::Nothing, "还没松开就改了主意");

            let mut hands = Hands::new(false, Phase::Keys);
            hands.key("Escape", true);
            hands.now += ms(held);
            hands.key("Escape", false);
            again(&mut hands);
            let expected = if held < 1000 {
                Asked::Nothing
            } else {
                Asked::Stop
            };
            assert_eq!(hands.asked(), expected);
        }
    }
}

#[test]
fn tab_takes_the_mouse_back_while_the_keyboard_goes_on() {
    let mut hands = Hands::new(true, Phase::All);
    hands.key("KeyW", true);
    hands.mouse(MouseInput::Right, true);
    hands.send(Input::Move { dx: 30, dy: 0 });
    assert!(hands.key("Tab", true));
    assert_eq!(hands.mapper.phase(), Phase::Keys);
    assert_eq!(hands.motion(), (0, 0), "没发出的位移作废");
    assert_eq!(hands.mapper.current().left, at(0, 1000), "键盘不受影响");
    assert_eq!(hands.mapper.current().buttons, Buttons::NONE);
    assert!(hands.key("Tab", true), "按住不放只算一次");
    assert_eq!(hands.mapper.phase(), Phase::Keys);
    // 右键松开前还要拦着，否则电脑上会弹出菜单。
    let still = hands.mapper.wants();
    assert!(still.mouse && still.keyboard);
    assert!(!hands.send(Input::Move { dx: 1, dy: 0 }), "光标已经归电脑");
    assert!(hands.mouse(MouseInput::Right, false));
    assert!(!hands.mapper.wants().mouse);
    assert!(!hands.mouse(MouseInput::Right, true));
    hands.key("Tab", false);
    hands.key("Tab", true);
    assert_eq!(hands.mapper.phase(), Phase::All);

    let mut keyboard_only = Hands::new(false, Phase::Keys);
    assert!(!keyboard_only.key("Tab", true));
    keyboard_only.mapper.enter(Phase::All, Duration::ZERO);
    assert_eq!(
        keyboard_only.mapper.phase(),
        Phase::Keys,
        "没有鼠标模式就不接管鼠标"
    );
}

#[test]
fn slow_movement_is_never_lost() {
    let mut hands = Hands::new(true, Phase::All);
    let mut slow = config();
    slow.gain = 0.3;
    hands.mapper.configure(slow);
    for _ in 0..100 {
        assert!(hands.send(Input::Move { dx: 1, dy: -1 }));
        hands.steps();
    }
    let (x, y) = hands.mapper.travelled();
    assert!(
        (29..=30).contains(&x) && (-30..=-29).contains(&y),
        "{x} {y}"
    );
}

#[test]
fn the_middle_button_clicks_or_drags_the_right_stick() {
    let mut hands = Hands::new(true, Phase::All);
    // 手抖几格仍是单击：先松开中键，再按一下 RS。
    hands.mouse(MouseInput::Middle, true);
    hands.send(Input::Move { dx: 3, dy: 3 });
    assert_eq!(hands.steps(), []);
    hands.mouse(MouseInput::Middle, false);
    hands.wait(ms(60));
    assert_eq!(
        hands.steps(),
        [holding(&[PadButton::RightStick]), PadState::default()]
    );

    hands.mouse(MouseInput::Middle, true);
    hands.send(Input::Move { dx: 0, dy: -80 });
    assert_eq!(hands.state().right, at(0, 500), "向上拖就是向上推");
    hands.send(Input::Move { dx: 0, dy: -400 });
    assert_eq!(hands.state().right, at(0, 1000));
    hands.send(Input::Move { dx: 0, dy: 80 });
    assert_eq!(
        hands.state().right,
        at(0, 500),
        "推过头再多，往回一动就减小"
    );
    hands.send(Input::Move { dx: 80, dy: 0 });
    assert_eq!(hands.state().right, at(500, 500));
    assert_eq!(hands.mapper.travelled(), (0, 0), "拖动期间指针不动");
    hands.mouse(MouseInput::Middle, false);
    hands.wait(ms(60));
    assert_eq!(hands.steps(), [PadState::default()], "拖过就不算单击");

    let mut plain = config();
    plain.middle_drag = false;
    hands.mapper.configure(plain);
    hands.mouse(MouseInput::Middle, true);
    assert_eq!(hands.state(), holding(&[PadButton::RightStick]));
}

/// 像真的摇杆：推到边就停住。光标藏着，看不到拖过头多少，所以不论之前怎么拖，
/// 摇杆都不超出圆形范围；从任何位置往反方向拖一个行程，一定已经离开原来那一侧。
#[test]
fn a_dragged_stick_never_winds_up() {
    for seed in 1..=500_u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut hands = Hands::new(true, Phase::All);
        hands.mouse(MouseInput::Middle, true);
        let drag = |hands: &mut Hands, dx, dy| {
            hands.send(Input::Move { dx, dy });
            hands.state().right
        };
        for _ in 0..random.pick(20) {
            let mut step = || random.pick(601) as i32 - 300;
            let (dx, dy) = (step(), step());
            let stick = drag(&mut hands, dx, dy);
            let reach = f64::from(stick.x).hypot(stick.y.into());
            assert!(reach < 1001.0, "种子 {seed}：{stick:?}");
        }
        let before = drag(&mut hands, 500, 0);
        assert!(before.x > 0, "种子 {seed}：{before:?}");
        let less = drag(&mut hands, -8, 0);
        assert!(less.x < before.x, "种子 {seed}：{before:?} {less:?}");
        let over = drag(&mut hands, -160, 0);
        assert!(over.x <= 0, "种子 {seed}：{before:?} {over:?}");
        hands.mouse(MouseInput::Middle, false);
        assert_eq!(hands.state().right, at(0, 0), "松开中键就回中");
    }
}

#[test]
fn each_wheel_notch_is_one_press_and_the_backlog_is_short() {
    let mut hands = Hands::new(true, Phase::All);
    let presses = |hands: &mut Hands, time: u64| {
        let mut seen = Vec::new();
        for _ in 0..time {
            hands.wait(ms(1));
            seen.extend(hands.steps());
        }
        seen.retain(|state| !state.is_neutral());
        seen
    };
    // 高精度滚轮凑够一格才算。
    for _ in 0..3 {
        assert!(hands.send(Input::Wheel(40)));
    }
    let mut seen = hands.steps();
    seen.extend(presses(&mut hands, 200));
    assert_eq!(seen, [holding(&[PadButton::Left])]);
    for _ in 0..3 {
        hands.send(Input::Wheel(-120));
    }
    let mut seen = hands.steps();
    seen.extend(presses(&mut hands, 400));
    assert_eq!(seen, [holding(&[PadButton::Right]); 3]);
    // 猛滚一把，停手后半秒内结束。
    for _ in 0..50 {
        hands.send(Input::Wheel(120));
    }
    hands.steps();
    assert!(presses(&mut hands, 500).len() < 5);
    assert_eq!(presses(&mut hands, 1000), []);
    // 反向滚动时，排着的不再继续。
    for _ in 0..4 {
        hands.send(Input::Wheel(120));
    }
    hands.send(Input::Wheel(-120));
    hands.steps();
    assert_eq!(presses(&mut hands, 1000), [holding(&[PadButton::Right])]);
}

#[test]
fn an_idle_mouse_goes_back_to_the_computer() {
    let mut hands = Hands::new(true, Phase::All);
    hands.wait(ms(179_000));
    hands.send(Input::Move { dx: 1, dy: 0 });
    hands.key("KeyW", true);
    hands.wait(ms(179_000));
    assert_eq!(hands.mapper.phase(), Phase::All);
    hands.wait(ms(1_000));
    assert_eq!(hands.mapper.phase(), Phase::Keys);
    assert_eq!(hands.state().left, at(0, 1000));
}

#[test]
fn keys_have_to_be_pressed_again_after_a_release() {
    let mut hands = Hands::new(false, Phase::Keys);
    hands.key("KeyL", true);
    hands.mapper.release();
    assert!(hands.key("KeyL", true), "自动重复仍归主机，但不再起作用");
    assert_eq!(hands.state(), PadState::default());
    assert!(hands.key("KeyL", false) && hands.key("KeyL", true));
    assert_eq!(hands.state(), holding(&[PadButton::A]));
    hands.mapper.lost();
    assert_eq!(hands.mapper.wants(), Wants::default(), "不再等收不到的松开");
    assert_eq!(hands.state(), PadState::default());
}

#[test]
fn only_something_held_has_to_be_checked_all_the_time() {
    let mut hands = Hands::new(false, Phase::Keys);
    assert!(!hands.mapper.wants().check, "没按着东西时电脑照常可以睡眠");
    hands.key("KeyL", true);
    hands.wait(ms(60_000));
    assert!(hands.mapper.wants().check);
    hands.key("Escape", true);
    let wants = hands.mapper.wants();
    assert!(wants.keyboard && !wants.check);
}

struct Random(u64);
impl Random {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.pick(items.len() as u64) as usize]
    }
}

/// 归主机、仍在起作用的一次按下：键盘或鼠标按钮。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Held {
    Key(&'static str),
    Mouse(MouseName),
}
type MouseName = &'static str;
const MOUSE: [(MouseName, MouseInput); 4] = [
    ("left", MouseInput::Left),
    ("right", MouseInput::Right),
    ("back", MouseInput::Back),
    ("forward", MouseInput::Forward),
];

/// 随机交错按键、快捷键、鼠标、模式切换、松开、失联和时间流逝。独立记录真实的手按着什么，核对：
/// 1. 电脑和主机各自看到的按下与松开都成对，谁也不会留下按住不放的键；
/// 2. 主机上按着的，恰好是手此刻按着、并且仍然有效的那些；
/// 3. 暂停时什么也不发，指针只在鼠标归主机时移动，位移一格不差；
/// 4. Esc 永远暂停，之后恰好要求一次关闭或急停；鼠标只会因为 Tab 或明确的要求归主机。
#[test]
fn nothing_sticks_on_either_side() {
    const KEYS: [&str; 11] = [
        "KeyW", "KeyS", "KeyA", "KeyD", "KeyE", "KeyL", "Digit1", "Digit3", "Digit4", "KeyM",
        "KeyC",
    ];
    let seeds: Vec<u64> = match std::env::var("PC_INPUT_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=2000).collect(),
    };
    for seed in seeds {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut pointer = random.pick(3) > 0;
        let mut hands = Hands::new(pointer, Phase::Paused);
        let mut phase = Phase::Paused;
        // 手按着的键 → 归电脑（true）还是归主机。
        let mut down: HashMap<Held, bool> = HashMap::new();
        let mut active: Vec<Held> = Vec::new();
        let mut travelled = (0, 0);
        // 从什么时候起按着 Esc，还算数。
        let mut escape: Option<Duration> = None;
        let mut trace = Vec::new();
        for _ in 0..80 {
            let op = random.pick(100);
            trace.push(format!("{op}"));
            let context = |trace: &[String]| format!("PC_INPUT_SEED={seed}\n{}", trace.join(" "));
            match op {
                0..=59 => {
                    let mouse = op >= 40;
                    let source = if mouse {
                        Held::Mouse(random.of(&MOUSE).0)
                    } else {
                        Held::Key(random.of(&KEYS))
                    };
                    let shortcut = !mouse && random.pick(8) == 0;
                    let owner = down.get(&source).copied();
                    // 键盘会自动重复，鼠标不会。
                    let press = owner.is_none() || !mouse && random.pick(3) == 0;
                    let input = match source {
                        Held::Key(name) => Input::Key {
                            key: Some(key(name)),
                            down: press,
                            held_by_pc: owner == Some(true),
                            shortcut,
                        },
                        Held::Mouse(name) => Input::Button {
                            button: MOUSE.iter().find(|m| m.0 == name).unwrap().1,
                            down: press,
                        },
                    };
                    let taken = hands.send(input);
                    trace.push(format!("{source:?} {press} -> {taken}"));
                    match owner {
                        Some(pc) => assert_eq!(taken, !pc, "归属中途变了 {}", context(&trace)),
                        None => {
                            let expected = match source {
                                Held::Key(_) => {
                                    phase != Phase::Paused && !shortcut && bound(source, pointer)
                                }
                                Held::Mouse(_) => phase == Phase::All,
                            };
                            assert_eq!(taken, expected, "{}", context(&trace));
                            down.insert(source, !taken);
                            if taken {
                                active.push(source);
                            }
                        }
                    }
                    if !press {
                        down.remove(&source);
                        active.retain(|held| *held != source);
                    }
                }
                60..=74 => {
                    let (dx, dy) = (random.pick(41) as i32 - 20, random.pick(41) as i32 - 20);
                    let taken = hands.send(Input::Move { dx, dy });
                    assert_eq!(taken, phase == Phase::All, "{}", context(&trace));
                    if taken {
                        travelled.0 += i64::from(dx);
                        travelled.1 += i64::from(dy);
                    }
                    // 每次都取走，换状态时就没有作废的位移。
                    hands.steps();
                }
                75..=79 => {
                    let source = Held::Key("Escape");
                    let press = !down.contains_key(&source);
                    let taken = hands.key("Escape", press);
                    let mut asked = Asked::Nothing;
                    if press {
                        assert_eq!(taken, phase != Phase::Paused, "{}", context(&trace));
                        down.insert(source, !taken);
                        escape = taken.then_some(hands.now);
                        phase = Phase::Paused;
                    } else {
                        let pc = down.remove(&source).unwrap();
                        assert_eq!(taken, !pc, "{}", context(&trace));
                        // 按着的时候时间到了，已经在流逝的那一步急停过。
                        if escape.take().is_some() {
                            asked = Asked::Leave;
                        }
                    }
                    assert_eq!(hands.asked(), asked, "{}", context(&trace));
                }
                80..=84 => {
                    let taken = hands.key("Tab", true);
                    assert_eq!(
                        taken,
                        pointer && phase != Phase::Paused,
                        "{}",
                        context(&trace)
                    );
                    assert_eq!(hands.key("Tab", false), taken);
                    if taken {
                        phase = if phase == Phase::All {
                            Phase::Keys
                        } else {
                            Phase::All
                        };
                    }
                }
                85..=91 => {
                    let wanted = random.of(&[Phase::Paused, Phase::Keys, Phase::All, Phase::All]);
                    hands.mapper.enter(wanted, hands.now);
                    if wanted != Phase::Paused {
                        escape = None;
                    }
                    phase = if wanted == Phase::All && !pointer {
                        Phase::Keys
                    } else {
                        wanted
                    };
                }
                92 | 93 => {
                    hands.mapper.release();
                    active.clear();
                }
                94 => {
                    pointer = !pointer;
                    hands.mapper.set_device(pointer, Buttons::ALL);
                    active.clear();
                    if phase == Phase::All {
                        phase = Phase::Keys;
                    }
                }
                95 => {
                    // 松开发生在别处，两边都收不到。
                    hands.mapper.lost();
                    down.clear();
                    active.clear();
                    escape = None;
                    phase = Phase::Paused;
                }
                _ => {
                    // 偶尔久一些，够按满一秒。
                    let most = if random.pick(4) == 0 { 1500 } else { 300 };
                    hands.wait(ms(random.pick(most)));
                    let full = escape.is_some_and(|since| hands.now >= since + ms(1000));
                    if full {
                        escape = None;
                    }
                    let asked = if full { Asked::Stop } else { Asked::Nothing };
                    assert_eq!(hands.asked(), asked, "{}", context(&trace));
                }
            }
            assert_eq!(hands.mapper.phase(), phase, "{}", context(&trace));
            assert_eq!(
                hands.mapper.stopping(),
                escape.is_some(),
                "{}",
                context(&trace)
            );
            active.retain(|held| match held {
                Held::Key(_) => phase != Phase::Paused,
                Held::Mouse(_) => phase == Phase::All,
            });
            assert_eq!(hands.state(), expected(&active), "{}", context(&trace));
            assert_eq!(hands.mapper.travelled(), travelled, "{}", context(&trace));
            let wants = hands.mapper.wants();
            let console = |mouse| {
                down.iter()
                    .any(|(held, pc)| !pc && matches!(held, Held::Mouse(_)) == mouse)
            };
            assert_eq!(
                wants.keyboard,
                phase != Phase::Paused || console(false),
                "{}",
                context(&trace)
            );
            assert_eq!(
                wants.mouse,
                phase == Phase::All || console(true),
                "{}",
                context(&trace)
            );
        }
    }
}
/// 测试自己的键位表，不从 `config` 推出来。
fn bound(source: Held, pointer: bool) -> bool {
    match source {
        Held::Key("KeyE") => pointer,
        Held::Key("KeyL") => !pointer,
        Held::Key(name) => name != "KeyM",
        Held::Mouse(_) => true,
    }
}
fn expected(active: &[Held]) -> PadState {
    let on = |name| active.contains(&Held::Key(name)) || active.contains(&Held::Mouse(name));
    let axis = |plus, minus| i16::from(on(plus)) - i16::from(on(minus));
    let (x, y) = (axis("KeyD", "KeyA"), axis("KeyW", "KeyS"));
    let reach = if x != 0 && y != 0 { 707 } else { 1000 };
    let buttons = [
        (PadButton::A, on("KeyE") || on("KeyL")),
        (PadButton::Left, on("Digit1")),
        (PadButton::Up, on("Digit3") && !on("Digit4")),
        (PadButton::Down, on("Digit4") && !on("Digit3")),
        (PadButton::C, on("KeyC")),
        (PadButton::R, on("left")),
        (PadButton::Zr, on("right")),
        (PadButton::B, on("back")),
    ];
    PadState {
        buttons: buttons
            .iter()
            .filter(|(_, on)| *on)
            .map(|(b, _)| *b)
            .collect(),
        left: at(x * reach, y * reach),
        right: at(0, 0),
    }
}
