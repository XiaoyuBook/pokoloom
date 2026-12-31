//! 悬浮手柄：从键鼠事件到模拟开发板，见 `rig`。属性测试失败时用 PAD_SEED=<种子> 重放。

mod rig;

use input_port::port::Error as PortError;
use input_port::sim::{Injection, PadReport, SimLink};
use pc_input::{Input, Key, Loss, MouseInput};
use pokoloom_desktop::gamepad::{DeviceKind, EndCause, Mode, Phase, Release, SystemBackend};
use pokoloom_desktop::pad::{Grab, Notice, Pad, PadView, config};
use rig::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, thread};

on_each_board! {
    opening_needs_a_connection_and_waits_for_the_window
    a_failed_start_is_reported_and_can_be_retried
    closing_while_opening_leaves_nothing_behind
    a_held_key_stays_down_until_it_is_released
    a_tap_too_short_to_sample_still_reaches_the_game
    keys_that_are_not_mapped_stay_with_the_computer
    every_interruption_releases_and_pauses_until_the_user_returns
    a_device_lost_while_taking_over_is_never_missed
    a_loss_not_yet_pushed_still_stops_taking_over
    a_short_escape_releases_first_and_then_asks_to_leave
    holding_escape_is_an_emergency_stop
    closing_gives_everything_back
    waiting_costs_nothing
    a_shortcut_with_escape_releases_without_waiting
    nothing_sticks_on_either_side
    reloading_the_page_keeps_held_keys_released
    a_failed_automation_start_keeps_held_keys_released
    automation_pauses_the_pad_and_held_keys_stay_released
}

/// 连上设备并打开悬浮手柄。
fn playing<B: Board>(mode: Mode, grab: Grab) -> Rig<B> {
    let rig = Rig::new();
    rig.connect(mode);
    rig.play(grab);
    rig
}
fn state<B: Board>(rig: &Rig<B>) -> (Grab, Option<Notice>) {
    let view = rig.pad.state();
    (view.grab, view.notice)
}

fn opening_needs_a_connection_and_waits_for_the_window<B: Board>() {
    let rig = Rig::<B>::new();
    let keys = || config(bindings()).unwrap();
    assert_eq!(rig.pad.open(keys()), Err("connection_closed"));
    assert!(!rig.pad.state().open && !rig.hands.listening());
    assert_eq!(rig.pad.enter(Grab::Keys), Err("pad_closed"));

    rig.connect(Mode::Gamepad);
    rig.pad.open(keys()).unwrap();
    rig.advance(ms(100));
    // 悬浮窗还没显示出来，用户看不到状态，什么都不接管。
    assert!(rig.pad.state().open);
    assert_eq!(state(&rig), (Grab::Paused, None));
    assert!(!rig.hands.key("KeyL", true) && !rig.hands.key("KeyL", false));
    assert_eq!(rig.pad.ready().grab, Grab::Keys);
    rig.advance(ms(0));
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);
    assert!(rig.hands.key("KeyL", false));

    // 已经打开时再打开，只是换键位。
    let mut other = bindings();
    other["keyboard"] = json!([["KeyM", "a"]]);
    rig.pad.open(config(other).unwrap()).unwrap();
    assert_eq!(state(&rig), (Grab::Keys, None));
    assert!(!rig.hands.key("KeyL", true) && rig.hands.key("KeyM", true));
    // 悬浮窗自己重新载入，不会恢复暂停之前的操作。
    rig.hands.tap("Escape");
    assert_eq!(state(&rig), (Grab::Paused, None));
    assert_eq!(rig.pad.ready().grab, Grab::Paused);

    // 窗口显示出来之前断线了。
    rig.pad.close();
    rig.pad.open(keys()).unwrap();
    rig.end(EndCause::Disconnect);
    assert_eq!(rig.pad.ready().notice, Some(Notice::NotConnected));
    assert_eq!(state(&rig).0, Grab::Paused);
}

fn a_failed_start_is_reported_and_can_be_retried<B: Board>() {
    let rig = Rig::<B>::new();
    rig.connect(Mode::Gamepad);
    rig.hands.broken.store(true, Ordering::SeqCst);
    let opened = rig.pad.open(config(bindings()).unwrap());
    assert_eq!(opened, Err("pad_input_failed"));
    assert!(!rig.pad.state().open);
    rig.hands.broken.store(false, Ordering::SeqCst);
    rig.play(Grab::Keys);
    assert_eq!(state(&rig), (Grab::Keys, None));
}

/// 打开到一半又关掉，不能留下还在监听的钩子。
fn closing_while_opening_leaves_nothing_behind<B: Board>() {
    let rig = Rig::<B>::new();
    rig.connect(Mode::Gamepad);
    let pad = rig.pad.clone();
    *rig.hands.starting.lock().unwrap() = Some(Box::new(move || pad.close()));
    rig.pad.open(config(bindings()).unwrap()).unwrap();
    assert!(!rig.pad.state().open && !rig.hands.listening());
    assert_eq!(rig.pad.ready().grab, Grab::Paused);
    rig.pad.pause(Some(Notice::Typing));
    assert_eq!(state(&rig), (Grab::Paused, None), "关着时没有原因可说");
    rig.play(Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
}

/// 驱动 500 毫秒没有收到新的就会松开，所以按着期间要一直重复，中途不能断。
fn a_held_key_stays_down_until_it_is_released<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    assert!(rig.hands.key("KeyL", true) && rig.hands.key("KeyF", true));
    rig.advance(LAG);
    let since = rig.link().samples().len();
    rig.advance(ms(8000));
    let samples = rig.link().samples();
    assert!(samples.len() > since + 500);
    let gap = samples[since..]
        .iter()
        .find(|seen| seen.keys != ["a", "zl"]);
    assert_eq!(gap, None);
    assert_eq!(rig.gamepad.state().held.unwrap().buttons, ["a", "zl"]);
    assert!(rig.hands.key("KeyL", false));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["zl"]);
    assert!(rig.hands.key("KeyF", false));
    rig.advance(LAG);
    assert!(rig.is_neutral());
}

fn a_tap_too_short_to_sample_still_reaches_the_game<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    for _ in 0..3 {
        let since = rig.link().samples().len();
        rig.hands.tap("KeyL");
        rig.advance(ms(120));
        let samples = rig.link().samples();
        let pressed = samples[since..].iter().filter(|seen| seen.keys == ["a"]);
        assert!(pressed.count() >= 2);
        assert!(rig.is_neutral());
    }
}

/// 没有设键位的键，和这种设备没有的按键，都照常归电脑。
fn keys_that_are_not_mapped_stay_with_the_computer<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    assert!(!rig.hands.key("KeyM", true) && !rig.hands.key("KeyM", false));
    let supported = B::KEYS.contains(&"leftSl");
    assert_eq!(rig.hands.key("KeyV", true), supported);
    rig.advance(LAG);
    assert_eq!(rig.is_neutral(), !supported);
}

type Interruption<B> = (&'static str, fn(&Rig<B>), Option<Notice>);
fn interruptions<B: Board>() -> [Interruption<B>; 14] {
    [
        ("暂停", |rig| rig.pad.pause(None), None),
        ("点悬浮窗", |rig| rig.pad.enter(Grab::Paused).unwrap(), None),
        ("按 Esc", |rig| rig.hands.tap("Escape"), None),
        (
            "打字",
            |rig| rig.pad.pause(Some(Notice::Typing)),
            Some(Notice::Typing),
        ),
        (
            "管理员权限的窗口",
            |rig| rig.hands.lose(Loss::Elevated),
            Some(Notice::Elevated),
        ),
        ("锁屏", |rig| rig.hands.lose(Loss::Away), Some(Notice::Away)),
        (
            "系统不再交来按键",
            |rig| rig.hands.lose(Loss::Unheard),
            Some(Notice::Lost),
        ),
        (
            "悬浮窗卡住",
            |rig| {
                rig.frozen.store(true, Ordering::SeqCst);
                rig.advance(ms(6000));
                rig.frozen.store(false, Ordering::SeqCst);
            },
            Some(Notice::WindowSilent),
        ),
        (
            "弹出对话框",
            |rig| drop(rig.during(|| rig.gamepad.rest()).unwrap()),
            Some(Notice::Operating),
        ),
        (
            "主机操作",
            // 伊机控没有这项功能，TwinJoy 正连着主机，都会拒绝，但同样要松开。
            |rig| assert!(rig.during(|| rig.gamepad.host("wake")).is_err()),
            Some(Notice::Operating),
        ),
        (
            "别处切换模式",
            |rig| {
                rig.during(|| rig.gamepad.set_mode(B::OTHER_MODE)).unwrap();
            },
            Some(Notice::Operating),
        ),
        (
            "断开",
            |rig| assert!(rig.end(EndCause::Disconnect).is_some()),
            Some(Notice::NotConnected),
        ),
        (
            "急停",
            |rig| assert!(rig.end(EndCause::EmergencyStop).is_some()),
            Some(Notice::NotConnected),
        ),
        (
            "断线",
            |rig| {
                rig.link().unplug();
                rig.until("断线", |view| view.connection == Phase::Disconnected);
            },
            Some(Notice::NotConnected),
        ),
    ]
}

/// 不论怎么被打断：主机上全部松开，键盘和鼠标还给电脑，说明原因；之后不会自己恢复，
/// 用户回来以后，还按着的键也要松开重按。
fn every_interruption_releases_and_pauses_until_the_user_returns<B: Board>() {
    // 设备支持鼠标时，再试一遍键鼠都归主机的情况。
    let grabs = [Grab::Keys, Grab::All];
    let grabs = &grabs[..1 + usize::from(B::OTHER_MODE == Mode::Pointer)];
    let check = |(name, interrupt, notice): Interruption<B>, grab: Grab| {
        let mode = [Mode::Gamepad, Mode::Pointer][usize::from(grab == Grab::All)];
        let rig = playing::<B>(mode, grab);
        assert_eq!(state(&rig), (grab, None), "{name}");
        assert!(rig.hands.key("KeyL", true));
        if grab == Grab::All {
            assert!(rig.hands.click(MouseInput::Right, true));
            assert_eq!(rig.hands.wants().cursor, Some(CENTER));
        }
        rig.advance(LAG);
        assert!(!rig.is_neutral());

        interrupt(&rig);
        rig.advance(LAG);
        assert_eq!(state(&rig), (Grab::Paused, notice), "{name}");
        assert_eq!(rig.hands.wants().cursor, None, "{name}：光标要放回去");
        assert!(!rig.hands.slide(5, 5), "{name}：鼠标要能动");
        let connected = rig.gamepad.state().connection == Phase::Connected;
        let unplugged = name == "断线";
        if unplugged {
            rig.advance(BOARD_EXPIRY);
        }
        let stuck = unplugged && B::HOLDS;
        assert!(rig.is_neutral() || stuck, "{name}");

        // 还按着的键仍在重复，新按的键都归电脑。
        rig.hands.key("KeyL", true);
        assert!(!rig.hands.key("KeyF", true) && !rig.hands.key("KeyF", false));
        assert!(!rig.hands.click(MouseInput::Left, true));
        assert!(!rig.hands.click(MouseInput::Left, false));
        let since = rig.link().samples().len();
        rig.advance(ms(2000));
        assert_eq!(state(&rig), (Grab::Paused, notice), "{name}：不能自己恢复");
        let samples = rig.link().samples();
        let quiet = samples[since..].iter().all(|seen| seen.neutral);
        assert!(quiet || stuck, "{name}");

        if !connected {
            assert_eq!(rig.pad.enter(Grab::Keys), Err("connection_closed"));
            assert_eq!(state(&rig), (Grab::Paused, Some(Notice::NotConnected)));
            rig.connect(mode);
            rig.advance(ms(500));
            assert_eq!(state(&rig).0, Grab::Paused, "{name}：重新连上也不恢复");
        }
        rig.pad.enter(Grab::Keys).unwrap();
        rig.advance(LAG);
        assert_eq!(state(&rig), (Grab::Keys, None), "{name}");
        assert!(rig.is_neutral(), "{name}：还按着的键要松开重按");
        rig.hands.key("KeyL", false);
        assert!(rig.hands.key("KeyL", true));
        rig.advance(LAG);
        assert_eq!(rig.keys(), ["a"], "{name}");
        assert!(rig.hands.on_pc().is_empty(), "{name}");
    };
    thread::scope(|scope| {
        for grab in grabs {
            scope.spawn(|| {
                interruptions()
                    .into_iter()
                    .for_each(|one| check(one, *grab))
            });
        }
    });
}

/// 用户单击继续的同时连接断了：交出键盘的一方拿着断开之前的状态，不能因此以为还连着。
fn a_device_lost_while_taking_over_is_never_missed<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Paused);
    let entering = || {
        let gamepad = rig.gamepad.clone();
        before_next_clock(move || {
            gamepad.request_end(EndCause::Disconnect);
            gamepad.ended();
        });
        rig.pad.enter(Grab::Keys)
    };
    assert_eq!(rig.during(entering), Err("connection_closed"));
    assert_eq!(state(&rig), (Grab::Paused, Some(Notice::NotConnected)));
    rig.advance(ms(0));
    assert!(!rig.hands.key("KeyL", true), "键盘还归电脑");
}

/// 断开已经记下、推送却还卡着时单击继续：不能等推送到了才知道，也不能被卡住的推送拖住。
fn a_loss_not_yet_pushed_still_stops_taking_over<B: Board>() {
    let endings = [
        Some(EndCause::EmergencyStop),
        Some(EndCause::Disconnect),
        None,
    ];
    for ending in endings {
        let rig = playing::<B>(Mode::Gamepad, Grab::Paused);
        let recorded = Arc::new(AtomicBool::new(false));
        let answered = Arc::new(AtomicBool::new(false));
        let wait = |flag: &AtomicBool| {
            let start = Instant::now();
            while !flag.load(Ordering::SeqCst) && start.elapsed() < PATIENCE {
                thread::sleep(ms(1));
            }
            flag.load(Ordering::SeqCst)
        };
        let (reached, release) = (recorded.clone(), answered.clone());
        *rig.bench.before_end_pushed_hook.lock().unwrap() = Some(Box::new(move || {
            reached.store(true, Ordering::SeqCst);
            assert!(wait(&release), "推送卡着时，接管没有返回");
        }));
        let entered = rig.during(|| {
            let (gamepad, link) = (rig.gamepad.clone(), rig.link());
            before_next_clock(move || {
                match ending {
                    Some(cause) => gamepad.request_end(cause),
                    None => link.unplug(),
                }
                assert!(wait(&recorded), "连接没有结束");
            });
            let entered = rig.pad.enter(Grab::Keys);
            let shown = state(&rig);
            answered.store(true, Ordering::SeqCst);
            (entered, shown)
        });
        let paused = (Grab::Paused, Some(Notice::NotConnected));
        assert_eq!(entered, (Err("connection_closed"), paused), "{ending:?}");
        rig.advance(ms(0));
        assert!(!rig.hands.key("KeyL", true), "{ending:?}：键盘还归电脑");
        let cause = rig.gamepad.last_release().unwrap().cause;
        assert_eq!(cause, ending.unwrap_or(EndCause::LinkLost));
    }
}

/// 短按 Esc：按下的瞬间就全部松开、还回键盘，松开时才要求关掉悬浮窗，只要求一次。
fn a_short_escape_releases_first_and_then_asks_to_leave<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);

    assert!(rig.hands.key("Escape", true));
    rig.advance(LAG);
    assert!(rig.is_neutral(), "不等松开 Esc");
    let view = rig.pad.state();
    assert_eq!(
        (view.open, view.grab, view.stopping),
        (true, Grab::Paused, true)
    );
    assert_eq!(rig.leaves(), 0, "可能是要急停，先不关");
    assert!(rig.hands.key("Escape", false), "按下归主机，松开也归主机");
    rig.advance(ms(0));
    assert_eq!(rig.leaves(), 1);
    assert!(!rig.pad.state().stopping);
    rig.advance(ms(2000));
    assert_eq!(rig.leaves(), 1);
    assert_eq!(rig.gamepad.state().connection, Phase::Connected);

    // 还没来得及处理就已经关了，再打开时不能马上又关掉。
    rig.pad.enter(Grab::Keys).unwrap();
    rig.advance(ms(0));
    rig.hands.tap("Escape");
    rig.pad.close();
    rig.hands.key("KeyL", false);
    rig.play(Grab::Keys);
    rig.advance(ms(2000));
    assert_eq!(state(&rig), (Grab::Keys, None));
    assert_eq!(rig.leaves(), 1);
}

fn holding_escape_is_an_emergency_stop<B: Board>() {
    // 处理线程来晚了，先看到松开也一样。
    for late in [false, true] {
        let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
        rig.hands.key("KeyL", true);
        assert!(rig.hands.key("Escape", true));
        rig.advance(ms(999));
        assert!(rig.is_neutral());
        assert_eq!(rig.gamepad.state().connection, Phase::Connected);
        assert!(rig.pad.state().stopping);
        if late {
            rig.stall(ms(1));
            rig.hands.key("Escape", false);
            rig.advance(ms(0));
        } else {
            rig.advance(ms(1));
        }
        rig.during(|| rig.gamepad.ended());
        let view = rig.gamepad.state();
        assert_eq!(view.connection, Phase::Stopped);
        let report = view.release.unwrap();
        assert_eq!(
            (report.cause, report.result),
            (EndCause::EmergencyStop, B::BEST)
        );
        // 悬浮窗留着，急停的结果才看得到。
        rig.hands.key("Escape", false);
        rig.advance(ms(2000));
        assert_eq!(rig.leaves(), 0);
        let view = rig.pad.state();
        assert_eq!((view.open, view.stopping), (true, false));
    }
}

fn closing_gives_everything_back<B: Board>() {
    let rig = playing::<B>(B::OTHER_MODE, Grab::All);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);
    rig.pad.close();
    assert!(!rig.hands.listening());
    let view = rig.pad.state();
    assert_eq!(
        (view.open, view.grab, view.notice),
        (false, Grab::Paused, None)
    );
    assert!(!rig.hands.key("KeyF", true) && !rig.hands.key("KeyF", false));
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert_eq!(rig.pad.enter(Grab::Keys), Err("pad_closed"));
    // 只是关掉悬浮窗，设备还连着，可以再打开。
    assert_eq!(rig.gamepad.state().connection, Phase::Connected);
    rig.hands.key("KeyL", false);
    rig.play(Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);
}

/// 没有事做就一直歇着，按着键时也只按固定的节奏重复。
fn waiting_costs_nothing<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Paused);
    rig.advance(ms(1000));
    let rounds = || rig.rounds.swap(0, Ordering::SeqCst);
    for (grab, held, most) in [
        (Grab::Paused, false, 2),
        // 每秒问一次悬浮窗还在不在。
        (Grab::Keys, false, 12),
        (Grab::Keys, true, 130),
    ] {
        rig.pad.enter(grab).unwrap();
        rig.advance(ms(0));
        assert_eq!(rig.hands.key("KeyL", true), grab == Grab::Keys);
        if !held {
            rig.hands.key("KeyL", false);
        }
        rig.advance(LAG);
        rounds();
        let pushed = rig.pad_views.lock().unwrap().len();
        rig.advance(ms(10_000));
        let rounds = rounds();
        assert!(rounds <= most, "{grab:?} {held}：处理了 {rounds} 轮");
        let pushed = rig.pad_views.lock().unwrap().len() - pushed;
        assert!(pushed <= 11, "{grab:?} {held}：推送了 {pushed} 次");
    }
}

/// Ctrl+Esc、Alt+Esc 这类系统快捷键：键留给电脑，但主机这边马上暂停。
fn system_escape(hands: &Hands) -> bool {
    hands.send(Input::Key {
        key: Some(Key::ESCAPE),
        down: true,
        held_by_pc: false,
        shortcut: true,
    })
}
/// 最近一次推送给界面的状态。不用 `Pad::state`，它自己就会推送一次。
fn pushed<B: Board>(rig: &Rig<B>) -> (Grab, Option<Notice>) {
    let view = rig.pad_views.lock().unwrap().last().cloned().unwrap();
    (view.grab, view.notice)
}

/// 用系统快捷键暂停时，按着的键马上松开，不等下一次重复。
/// 反例：只在事件归主机时才叫醒处理线程，松开要等到下一次重复，界面要等到下一次心跳。
fn a_shortcut_with_escape_releases_without_waiting<B: Board>() {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.gamepad.state().held.unwrap().buttons, ["a"]);
    // 刚重复过一次，离下一次还有一整个间隔。
    rig.advance(ms(100));
    assert!(!system_escape(&rig.hands), "系统快捷键留给电脑");
    rig.idle(ms(2));
    assert!(rig.gamepad.state().held.unwrap().buttons.is_empty());
    assert_eq!(pushed(&rig), (Grab::Paused, None));
    rig.idle(LAG);
    assert!(rig.is_neutral());
    // 还按着的那个键松开以后，键盘就归电脑了。
    rig.hands.key("KeyL", false);
    assert!(!rig.hands.key("KeyL", true), "暂停以后键盘归电脑");
}

// ---- 鼠标 ----

/// 鼠标归主机、什么键都没按着时用系统快捷键暂停：界面马上知道，鼠标马上还回来。
#[test]
fn a_shortcut_with_escape_gives_the_mouse_back_without_waiting() {
    let rig = playing::<SimLink>(Mode::Pointer, Grab::All);
    assert_eq!(pushed(&rig), (Grab::All, None));
    assert_eq!(rig.hands.wants().cursor, Some(CENTER));
    assert!(!system_escape(&rig.hands));
    rig.idle(ms(2));
    assert_eq!(pushed(&rig), (Grab::Paused, None));
    let wants = rig.hands.wants();
    assert!(!wants.mouse && wants.cursor.is_none());
    assert!(!rig.hands.slide(5, 5) && !rig.hands.click(MouseInput::Left, true));
}

#[test]
fn the_mouse_goes_over_only_on_request_and_always_comes_back() {
    let rig = playing::<SimLink>(Mode::Pointer, Grab::Keys);
    let mouse_is_free = || {
        let wants = rig.hands.wants();
        !wants.mouse && wants.cursor.is_none()
    };
    assert!(mouse_is_free(), "打开悬浮窗只接管键盘");
    assert!(!rig.hands.slide(10, 10) && !rig.hands.click(MouseInput::Left, true));

    rig.hands.tap("Tab");
    rig.advance(ms(0));
    assert_eq!(state(&rig), (Grab::All, None));
    assert_eq!(rig.hands.wants().cursor, Some(CENTER));
    for _ in 0..50 {
        assert!(rig.hands.slide(7, -3));
        rig.advance(ms(8));
    }
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (350, -150));
    let moved = rig.pad.state().moved;
    assert_eq!((moved.x, moved.y), (350, -150));
    assert!(rig.hands.click(MouseInput::Right, true));
    rig.advance(LAG);
    assert_eq!(rig.report().keys, [0, 0x20]);

    // 只还鼠标：键盘照常，还按着的鼠标键不再起作用。
    rig.hands.tap("Tab");
    rig.advance(LAG);
    assert_eq!(state(&rig), (Grab::Keys, None));
    assert_eq!(rig.hands.wants().cursor, None);
    assert!(rig.is_neutral() && !rig.hands.slide(9, 9));
    assert!(
        rig.hands.click(MouseInput::Right, false),
        "松开归按下的一方"
    );
    rig.advance(ms(0));
    assert!(mouse_is_free());
    assert!(rig.hands.key("KeyL", true) && rig.hands.key("KeyL", false));

    // 键盘失灵时，放着不动也能拿回来。
    rig.pad.enter(Grab::All).unwrap();
    rig.advance(Duration::from_secs(179));
    assert_eq!(state(&rig), (Grab::All, None));
    rig.advance(Duration::from_secs(2));
    assert_eq!(state(&rig), (Grab::Keys, Some(Notice::MouseIdle)));
    assert!(mouse_is_free());
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (350, -150));
    // 用户自己接着操作了，原来的说明就过时了。
    rig.hands.tap("Escape");
    assert_eq!(state(&rig), (Grab::Paused, None));
}

/// 不在鼠标模式，或设备根本没有鼠标，都不会接管电脑的鼠标。
#[test]
fn without_pointer_support_only_the_keyboard_goes_over() {
    fn check<B: Board>() {
        let rig = playing::<B>(Mode::Gamepad, Grab::All);
        assert_eq!(state(&rig), (Grab::Keys, None));
        let wants = rig.hands.wants();
        assert!(wants.keyboard && !wants.mouse && wants.cursor.is_none());
        assert!(!rig.hands.key("Tab", true), "Tab 照常归电脑");
        assert_eq!(state(&rig).0, Grab::Keys);
    }
    check::<SimLink>();
    check::<EasyLink>();
}

/// 鼠标每秒能报告上千次，界面不能跟着推送上千次，但停下后显示的必须是最后的位置。
#[test]
fn fast_motion_neither_floods_the_page_nor_gets_lost() {
    let rig = playing::<SimLink>(Mode::Pointer, Grab::All);
    rig.advance(ms(500));
    let since = rig.pad_views.lock().unwrap().len();
    for _ in 0..2000 {
        assert!(rig.hands.slide(3, 1));
        rig.advance(ms(1));
    }
    // 停手后马上推送最后的位置，不等下一次询问悬浮窗。
    assert!(rig.hands.slide(3, 1));
    assert!(rig.pad.step() <= ms(33));
    rig.advance(ms(33));
    let last = || rig.pad_views.lock().unwrap().last().unwrap().moved;
    assert_eq!((last().x, last().y), (6003, 2001));
    rig.advance(ms(1000));
    assert_eq!(rig.travelled(), (6003, 2001));
    let views = rig.pad_views.lock().unwrap();
    let pushed = views.len() - since;
    assert!((40..=70).contains(&pushed), "推送了 {pushed} 次");
}

/// 切换模式要先松开全部，正在玩的话之后接着玩；鼠标不会因此自己交出去。
#[test]
fn switching_modes_keeps_the_keyboard_but_never_the_mouse() {
    for (grab, from, to, after) in [
        (Grab::Paused, Mode::Gamepad, Mode::Pointer, Grab::Paused),
        (Grab::Keys, Mode::Gamepad, Mode::Pointer, Grab::Keys),
        (Grab::Keys, Mode::Pointer, Mode::Gamepad, Grab::Keys),
        (Grab::All, Mode::Pointer, Mode::Gamepad, Grab::Keys),
        (Grab::All, Mode::Pointer, Mode::Pointer, Grab::Keys),
    ] {
        let rig = playing::<SimLink>(from, grab);
        rig.hands.key("KeyL", true);
        rig.advance(LAG);
        rig.during(|| rig.pad.set_mode(to)).unwrap();
        rig.advance(LAG);
        assert_eq!(state(&rig), (after, None), "{grab:?} {from:?} {to:?}");
        assert!(!rig.hands.wants().mouse);
        assert_eq!(rig.gamepad.state().mode, to);
        assert!(rig.is_neutral(), "还按着的键要松开重按");
        rig.hands.key("KeyL", false);
        assert_eq!(rig.hands.key("KeyL", true), after == Grab::Keys);
        rig.advance(LAG);
        assert_eq!(rig.keys().is_empty(), after == Grab::Paused);
    }
}

/// 切换模式期间又出了别的事，就不能当作切换完成而恢复。
#[test]
fn a_mode_switch_never_hides_another_interruption() {
    let rig = playing::<SimLink>(Mode::Gamepad, Grab::Keys);
    rig.link().block(ms(60_000));
    let switched = thread::scope(|scope| {
        let switching = scope.spawn(|| rig.pad.set_mode(Mode::Pointer));
        while !rig.gamepad.state().operating {
            thread::sleep(ms(1));
        }
        rig.gamepad.request_end(EndCause::EmergencyStop);
        rig.gamepad.ended();
        switching.join().unwrap()
    });
    assert!(switched.is_err());
    assert_eq!(state(&rig).0, Grab::Paused);
    assert!(!rig.hands.key("KeyL", true));

    let rig = playing::<SimLink>(Mode::Gamepad, Grab::Keys);
    rig.pad.pause(Some(Notice::Typing));
    rig.during(|| rig.pad.set_mode(Mode::Pointer)).unwrap();
    assert_eq!(state(&rig), (Grab::Paused, Some(Notice::Typing)));

    // 刚要切换，用户就按 Esc 拿回了键盘。
    let rig = playing::<SimLink>(Mode::Gamepad, Grab::Keys);
    let switching = || {
        let hands = rig.hands.clone();
        before_next_clock(move || hands.tap("Escape"));
        rig.pad.set_mode(Mode::Pointer)
    };
    rig.during(switching).unwrap();
    assert_eq!(rig.gamepad.state().mode, Mode::Pointer);
    assert_eq!(state(&rig), (Grab::Paused, None));
}

/// 键盘只在两种时候自动归主机：悬浮窗刚显示出来，和切换完模式。在这之前的任何一刻锁了屏、
/// 要在主窗口里打字、用户自己暂停或关掉了，都不能再接管，还要写明最后的原因。
#[test]
fn nothing_is_taken_over_after_another_interruption() {
    type Interruption = (&'static str, fn(&Hands, &Pad), Option<Notice>);
    type Taking = (&'static str, fn() -> Rig<SimLink>, fn(&Rig<SimLink>));
    let interruptions: [Interruption; 6] = [
        (
            "锁屏",
            |hands, _| hands.lose(Loss::Away),
            Some(Notice::Away),
        ),
        (
            "系统不再交来按键",
            |hands, _| hands.lose(Loss::Unheard),
            Some(Notice::Lost),
        ),
        (
            "前台权限更高",
            |hands, _| hands.lose(Loss::Elevated),
            Some(Notice::Elevated),
        ),
        (
            "要打字",
            |_, pad| pad.pause(Some(Notice::Typing)),
            Some(Notice::Typing),
        ),
        ("用户暂停", |_, pad| pad.pause(None), None),
        ("关掉", |_, pad| pad.close(), None),
    ];
    let takings: [Taking; 3] = [
        (
            "刚打开",
            || {
                let rig = Rig::new();
                rig.connect(Mode::Gamepad);
                rig.pad.open(config(bindings()).unwrap()).unwrap();
                rig
            },
            |rig| {
                rig.pad.ready();
            },
        ),
        (
            "换成键鼠模式",
            || playing(Mode::Gamepad, Grab::Keys),
            |rig| rig.pad.set_mode(Mode::Pointer).unwrap(),
        ),
        (
            "换成键盘模式",
            || playing(Mode::Pointer, Grab::All),
            |rig| rig.pad.set_mode(Mode::Gamepad).unwrap(),
        ),
    ];
    /// 在本线程第 `nth` 次看时间之前做，从 0 数起。
    fn at_clock(nth: usize, act: impl FnOnce() + 'static) {
        before_next_clock(move || match nth {
            0 => act(),
            _ => at_clock(nth - 1, act),
        });
    }
    /// 把中断依次放在每个时刻，直到已经接管完，中断没有机会发生。返回试过几个时刻。
    fn try_every_moment((taking, begin, take): Taking, (what, act, notice): Interruption) -> usize {
        let mut moment = 0;
        loop {
            let rig = begin();
            let happened = Arc::new(AtomicBool::new(false));
            rig.during(|| {
                let (hands, pad, happened) = (rig.hands.clone(), rig.pad.clone(), happened.clone());
                at_clock(moment, move || {
                    act(&hands, &pad);
                    happened.store(true, Ordering::SeqCst);
                });
                take(&rig);
            });
            rig.advance(ms(0));
            if !happened.load(Ordering::SeqCst) {
                assert_eq!(state(&rig), (Grab::Keys, None), "{taking}，没有中断");
                return moment;
            }
            let context = format!("{taking}，第 {moment} 个时刻{what}");
            assert_eq!(state(&rig), (Grab::Paused, notice), "{context}");
            assert!(!rig.hands.key("KeyL", true), "{context}，键盘归电脑");
            moment += 1;
        }
    }
    thread::scope(|scope| {
        for taking in takings {
            for interruption in interruptions {
                scope.spawn(move || assert!(try_every_moment(taking, interruption) >= 2));
            }
        }
    });
}

/// 一侧与主机断开时，另一侧还能用，不算中断，但按着的键要松开重按。
#[test]
fn a_side_leaving_releases_what_is_held() {
    let rig = playing::<SimLink>(Mode::Gamepad, Grab::Keys);
    rig.hands.key("KeyL", true);
    rig.advance(LAG);
    rig.link().inject(Injection::LoseLeft);
    rig.until("左侧断开", |view| {
        !view.host.as_ref().unwrap().left_ready
    });
    rig.advance(ms(300));
    let held = |rig: &Rig<SimLink>| rig.gamepad.state().held.unwrap().buttons;
    assert_eq!(held(&rig), [""; 0]);
    assert_eq!(state(&rig), (Grab::Keys, None));
    assert!(rig.hands.key("KeyL", true), "还按着，仍归主机");
    rig.advance(LAG);
    assert_eq!(held(&rig), [""; 0]);
    rig.hands.tap("KeyL");
    rig.hands.key("KeyL", true);
    rig.advance(LAG);
    assert_eq!(held(&rig), ["a"]);

    // 悬浮手柄还没有发现，用户就先交出了鼠标，也一样。
    let rig = playing::<SimLink>(Mode::Pointer, Grab::Keys);
    rig.hands.key("KeyL", true);
    rig.advance(LAG);
    assert_eq!(held(&rig), ["a"]);
    rig.link().inject(Injection::LoseLeft);
    while rig.gamepad.state().host.unwrap().left_ready {
        rig.link().advance(ms(5));
        thread::sleep(ms(1));
    }
    rig.pad.enter(Grab::All).unwrap();
    rig.advance(ms(300));
    assert_eq!(state(&rig), (Grab::All, None));
    assert_eq!(held(&rig), [""; 0]);
}

// ---- 键位 ----

/// 键位来自界面，名称不认识、多了字段或灵敏度不合理都不接受。
#[test]
fn only_known_bindings_are_accepted() {
    assert!(config(bindings()).is_some());
    let edits: [fn(&mut Value); 11] = [
        |c| c["keyboard"][0][0] = json!("KeyÄ"),
        |c| c["keyboard"][0][0] = json!("Escape"),
        |c| c["withMouse"][0][0] = json!("Tab"),
        |c| c["keyboard"][0][1] = json!("gl"),
        |c| c["mouse"][0][0] = json!("wheel"),
        |c| c["mouse"][0][1] = json!("leftStick"),
        |c| c["extra"] = json!(0),
        |c| c["gain"] = json!(0.05),
        |c| c["gain"] = json!(11),
        |c| c["gain"] = Value::Null, // JSON 里的 NaN
        |c| c["middleDrag"] = Value::Null,
    ];
    for (index, edit) in edits.iter().enumerate() {
        let mut changed = bindings();
        edit(&mut changed);
        assert!(config(changed.clone()).is_none(), "{index}：{changed}");
    }
}

// ---- 真实时间 ----

/// 与界面里选模拟设备走同一条路，只有键鼠是假的。
#[test]
fn it_works_with_real_time_and_its_own_thread() {
    let hands = Hands::default();
    let (seen, beats) = (
        Arc::<Mutex<Option<PadView>>>::default(),
        Arc::new(Mutex::new(0)),
    );
    let (last, count) = (seen.clone(), beats.clone());
    let (gamepad, pad) = Pad::wire(
        SystemBackend,
        hands.clone(),
        |_| {},
        move |view| {
            let before = last.lock().unwrap().replace(view.clone());
            let changed = before.is_none_or(|before| before.beat != view.beat);
            *count.lock().unwrap() += u32::from(changed);
        },
        || {},
    );
    let kind = DeviceKind::SimulatedTwinjoy;
    gamepad.connect(kind, String::new(), Mode::Gamepad).unwrap();
    let wait = |what: &str, holds: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !holds() {
            assert!(start.elapsed() < PATIENCE, "没有等到：{what}");
            pad.alive();
            thread::sleep(ms(5));
        }
    };
    let held = || gamepad.state().held.map(|held| held.buttons);
    wait("连接", &|| gamepad.state().connection == Phase::Connected);
    pad.open(config(bindings()).unwrap()).unwrap();
    pad.ready();
    wait("接管键盘", &|| hands.wants().keyboard);
    assert!(hands.key("KeyL", true));
    wait("按下", &|| held() == Some(vec!["a"]));
    // 比驱动的时限长，也至少问过一次悬浮窗。
    let start = Instant::now();
    while start.elapsed() < ms(1300) {
        assert_eq!(held(), Some(vec!["a"]));
        thread::sleep(ms(5));
    }
    assert!(*beats.lock().unwrap() >= 2);
    assert!(hands.key("KeyL", false));
    wait("松开", &|| held() == Some(vec![]));
    hands.key("KeyL", true);
    wait("再按下", &|| held() == Some(vec!["a"]));
    pad.close();
    assert!(!hands.listening());
    wait("关闭后松开", &|| held() == Some(vec![]));
    let closed = seen.lock().unwrap().clone().unwrap();
    assert_eq!((closed.open, closed.grab), (false, Grab::Paused));
    gamepad.request_end(EndCause::EmergencyStop);
    assert_eq!(gamepad.ended(), Some(Release::FirmwareProcessed));
}

/// 软件收到要求后关掉悬浮窗。不论在处理线程里直接关，还是交给别的线程，都不会互相等。
#[test]
fn a_short_escape_can_close_the_pad_from_any_thread() {
    for elsewhere in [false, true] {
        let hands = Hands::default();
        let slot = Arc::<Mutex<Option<Pad>>>::default();
        let closing = slot.clone();
        let (gamepad, pad) = Pad::wire(
            SystemBackend,
            hands.clone(),
            |_| {},
            |_| {},
            move || {
                let pad = closing.lock().unwrap().clone().unwrap();
                match elsewhere {
                    true => drop(thread::spawn(move || pad.close())),
                    false => pad.close(),
                }
            },
        );
        *slot.lock().unwrap() = Some(pad.clone());
        let kind = DeviceKind::SimulatedTwinjoy;
        gamepad.connect(kind, String::new(), Mode::Gamepad).unwrap();
        let wait = |what: &str, holds: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !holds() {
                assert!(start.elapsed() < PATIENCE, "没有等到：{what}");
                thread::sleep(ms(5));
            }
        };
        let held = || gamepad.state().held.map(|held| held.buttons);
        wait("连接", &|| gamepad.state().connection == Phase::Connected);
        // 关掉以后还能再打开。
        for _ in 0..2 {
            pad.open(config(bindings()).unwrap()).unwrap();
            pad.ready();
            wait("接管键盘", &|| hands.wants().keyboard);
            assert!(hands.key("KeyL", true));
            wait("按下", &|| held() == Some(vec!["a"]));
            hands.tap("Escape");
            wait("关闭", &|| !pad.state().open && !hands.listening());
            wait("松开", &|| held() == Some(vec![]));
            assert_eq!(gamepad.state().connection, Phase::Connected);
            hands.key("KeyL", false);
        }
        *slot.lock().unwrap() = None;
    }
}

/// 处理线程里出错时放开键鼠，马上告诉界面，之后还能接着用。
#[test]
fn an_error_while_processing_lets_go_and_does_not_end_the_pad() {
    let hands = Hands::default();
    let breaks = Arc::new(AtomicBool::new(false));
    let shown = Arc::new(Mutex::new(None));
    let (broken, told) = (breaks.clone(), shown.clone());
    let (gamepad, pad) = Pad::wire(
        SystemBackend,
        hands.clone(),
        |_| {},
        move |view: &PadView| {
            let here = thread::current().name() == Some("pad");
            assert!(
                !here || !broken.swap(false, Ordering::SeqCst),
                "测试：处理时出错"
            );
            *told.lock().unwrap() = Some((view.grab, view.notice));
        },
        || {},
    );
    let kind = DeviceKind::SimulatedTwinjoy;
    gamepad.connect(kind, String::new(), Mode::Gamepad).unwrap();
    let wait = |what: &str, holds: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !holds() {
            assert!(start.elapsed() < PATIENCE, "没有等到：{what}");
            thread::sleep(ms(5));
        }
    };
    wait("连接", &|| gamepad.state().connection == Phase::Connected);
    pad.open(config(bindings()).unwrap()).unwrap();
    pad.ready();
    wait("接管键盘", &|| hands.wants().keyboard);
    breaks.store(true, Ordering::SeqCst);
    // 界面只靠推送。下一次推送最晚在问悬浮窗的时候。
    let paused = Some((Grab::Paused, Some(Notice::Lost)));
    wait("界面知道已经暂停", &|| {
        *shown.lock().unwrap() == paused
    });
    wait("放开键盘", &|| !hands.wants().keyboard);
    pad.enter(Grab::Keys).unwrap();
    wait("重新接管", &|| hands.wants().keyboard);
    assert!(hands.key("KeyL", true));
    let held = || gamepad.state().held.map(|held| held.buttons);
    wait("按下", &|| held() == Some(vec!["a"]));
}

// ---- 随机 ----

struct Random(u64);
impl Random {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}
/// 一个键此刻归谁，独立于实现另记一份。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Owner {
    /// 没有按着，或按下之后两边都不再管它。
    Nobody,
    Computer,
    /// 是否还起作用。打断之后要松开重按。
    Host(bool),
}
struct Model {
    open: bool,
    playing: bool,
    down: [bool; 4],
    owner: [Owner; 4],
    /// 主机上最晚到什么时候必须松开。
    until: [Duration; 4],
    /// 从什么时候起一直按着。
    since: [Duration; 4],
}
impl Model {
    /// 全部失效。`residue` 之内主机上可能还按着；`forget` 表示不再等它们松开。
    fn interrupt(&mut self, now: Duration, residue: Duration, forget: bool) {
        for i in 0..4 {
            if let Owner::Host(active) = self.owner[i] {
                if active {
                    self.until[i] = now.saturating_add(residue);
                }
                self.owner[i] = if forget {
                    Owner::Nobody
                } else {
                    Owner::Host(false)
                };
            }
        }
    }
}

/// 随机交错按键、重复、打断、恢复、换键位、换模式、断线重连和关闭重开。
/// 按下归谁，重复和松开就归谁，电脑上不会留下按住不放的键；
/// 主机采样到的每个按键都必须是当时仍按着、仍有效的，反过来，平静时按着的也必须真的按着。
fn nothing_sticks_on_either_side<B: Board>() {
    let fixed = std::env::var("PAD_SEED").ok().map(|s| s.parse().unwrap());
    let seeds: Vec<u64> = fixed.map_or_else(|| (1..=60).collect(), |seed| vec![seed]);
    let part = seeds.len().div_ceil(4);
    thread::scope(|scope| {
        for part in seeds.chunks(part) {
            scope.spawn(|| part.iter().for_each(|seed| play::<B>(*seed)));
        }
    });
}
fn play<B: Board>(seed: u64) {
    let codes = B::KEYS.map(|name| match name {
        "a" => "KeyL",
        "zl" => "KeyF",
        "home" => "KeyH",
        "leftSl" => "KeyV",
        "up" => "Digit3",
        _ => unreachable!(),
    });
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    let mut model = Model {
        open: true,
        playing: true,
        down: [false; 4],
        owner: [Owner::Nobody; 4],
        until: Default::default(),
        since: Default::default(),
    };
    let mut checked = 0;
    let mut trace: Vec<String> = Vec::new();
    for _ in 0..60 {
        let now = rig.now();
        let connected = rig.gamepad.state().connection == Phase::Connected;
        let op = random.pick(30);
        trace.push(format!("{op}@{now:?}"));
        let context = format!("种子 {seed}\n{trace:?}");
        match op {
            0..=15 => {
                let i = random.pick(4) as usize;
                let repeat = model.down[i] && random.pick(3) == 0;
                let press = repeat || !model.down[i];
                let taken = rig.hands.key(codes[i], press);
                let expected = match model.owner[i] {
                    Owner::Nobody => press && model.playing,
                    Owner::Computer => false,
                    Owner::Host(_) => true,
                };
                assert_eq!(taken, expected, "{} {press}\n{context}", codes[i]);
                match (press, model.owner[i]) {
                    (true, Owner::Nobody) if taken => {
                        model.owner[i] = Owner::Host(true);
                        (model.since[i], model.until[i]) = (now, Duration::MAX);
                    }
                    (true, Owner::Nobody) => model.owner[i] = Owner::Computer,
                    (true, _) => {}
                    (false, owner) => {
                        if owner == Owner::Host(true) {
                            model.until[i] = now + LAG;
                        }
                        model.owner[i] = Owner::Nobody;
                    }
                }
                model.down[i] = press;
            }
            16..=19 => {
                let entered = rig.pad.enter(Grab::Keys);
                model.playing = connected && model.open;
                assert_eq!(entered.is_ok(), model.playing, "{context}");
            }
            // 页面重新载入，不改变任何事。
            20 => drop(rig.pad.ready()),
            // 换键位要重按。
            21 => {
                rig.pad.configure(config(bindings()).unwrap());
                model.interrupt(now, LAG, false);
            }
            22 if connected => {
                let mode = [Mode::Gamepad, B::OTHER_MODE][random.pick(2) as usize];
                rig.during(|| rig.pad.set_mode(mode)).unwrap();
                model.interrupt(rig.now(), LAG, false);
            }
            23 => {
                rig.pad.close();
                model.interrupt(now, LAG, true);
                // 没有连接时打不开，之后一直关着。
                if connected {
                    rig.play(Grab::Keys);
                }
                (model.open, model.playing) = (connected, connected);
            }
            _ if !connected => {
                rig.connect(Mode::Gamepad);
                checked = 0;
                model.until = Default::default();
            }
            _ => {
                let all = interruptions::<B>();
                let (name, interrupt, _) = all[random.pick(all.len() as u64) as usize];
                trace.push(name.into());
                let was = model.playing;
                interrupt(&rig);
                let lost = matches!(name, "管理员权限的窗口" | "锁屏" | "系统不再交来按键");
                let residue = match (name, B::HOLDS) {
                    ("断线", true) => Duration::MAX,
                    ("断线", false) => BOARD_EXPIRY + LAG,
                    _ => LAG,
                };
                // 已经暂停时悬浮窗卡住，不会再发生什么；其余的打断都一样。
                assert!(was || rig.pad.state().grab == Grab::Paused);
                model.interrupt(rig.now(), residue, lost);
                model.playing = false;
            }
        }
        let grab = if model.playing {
            Grab::Keys
        } else {
            Grab::Paused
        };
        assert_eq!(rig.pad.state().grab, grab, "种子 {seed}\n{trace:?}");
        rig.advance(ms([0, 5, 40, 200, 700][random.pick(5) as usize]));

        let (samples, end) = (rig.link().samples(), rig.now());
        let checking = &samples[checked.min(samples.len())..];
        for (i, name) in B::KEYS.iter().enumerate() {
            let late = checking
                .iter()
                .find(|seen| seen.keys.contains(name) && seen.at > model.until[i]);
            assert!(
                late.is_none(),
                "种子 {seed}：{name} 最晚应到 {:?}，{late:?}\n{trace:?}",
                model.until[i]
            );
            let held = model.owner[i] == Owner::Host(true) && end > model.since[i] + LAG;
            assert!(
                !held || samples.last().unwrap().keys.contains(name),
                "种子 {seed}：{name} 应当按着\n{trace:?}"
            );
            // 电脑收到过按下，就会收到松开。
            let stuck = !model.down[i] && rig.hands.on_pc().contains(codes[i]);
            assert!(!stuck, "种子 {seed}：{name} 在电脑上没有松开\n{trace:?}");
        }
        checked = samples.len();
    }
}

/// 前端的默认键位，在开发板上按出来的确实是那些键。样例由 `src/api/pad.test.tsx` 生成。
#[test]
fn the_default_bindings_press_what_they_say() {
    let shared = fs::read_to_string(repo("apps/desktop/src/api/fixtures/pad-config.json"));
    let shared: Value = serde_json::from_str(&shared.unwrap()).unwrap();
    let offered = shared["keys"].as_array().unwrap().iter();
    let offered: BTreeSet<_> = offered.map(|key| key.as_str().unwrap()).collect();
    let known: BTreeSet<_> = Key::bindable().map(Key::name).collect();
    assert_eq!(offered, known, "界面上能设的键，后端都要认识");

    let bindings = |list: &str| -> Vec<(String, String)> {
        serde_json::from_value(shared["config"][list].clone()).unwrap()
    };
    for (mode, grab, keyboard, mouse) in [
        (Mode::Gamepad, Grab::Keys, "keyboard", vec![]),
        (Mode::Pointer, Grab::All, "withMouse", bindings("mouse")),
    ] {
        let rig = playing::<SimLink>(mode, grab);
        let defaults = config(shared["config"].clone()).unwrap();
        rig.pad.configure(defaults);
        for (source, action) in bindings(keyboard).into_iter().chain(mouse) {
            let since = rig.link().samples().len();
            press(&rig.hands, &source, true);
            rig.advance(LAG);
            press(&rig.hands, &source, false);
            rig.advance(LAG * 2);
            let samples = rig
                .link()
                .with_device(|board| board.samples()[since..].to_vec());
            let mut seen: Vec<_> = samples.iter().map(|sample| sample.pad).collect();
            seen.dedup();
            // 第一次采样可能还赶在按下之前。
            let neutral = PadReport::default();
            let seen = seen.strip_prefix(&[neutral]).unwrap_or(&seen);
            assert_eq!(seen, [on_board(&action), neutral], "{source}");
        }
    }
}
fn press(hands: &Hands, source: &str, down: bool) {
    let button = match source {
        "left" => MouseInput::Left,
        "right" => MouseInput::Right,
        "middle" => MouseInput::Middle,
        "back" => MouseInput::Back,
        "forward" => MouseInput::Forward,
        "wheelUp" if down => return assert!(hands.send(Input::Wheel(120))),
        "wheelDown" if down => return assert!(hands.send(Input::Wheel(-120))),
        "wheelUp" | "wheelDown" => return,
        key => return assert!(hands.key(key, down), "{key} 要归主机"),
    };
    assert!(hands.click(button, down));
}
/// 协议里的样子：左右两侧各一组按键，摇杆推满是 1500。
fn on_board(action: &str) -> PadReport {
    let mut report = PadReport::default();
    match action {
        "down" => report.keys[0] = 0x0001,
        "right" => report.keys[0] = 0x0002,
        "left" => report.keys[0] = 0x0004,
        "up" => report.keys[0] = 0x0008,
        "l" => report.keys[0] = 0x0010,
        "zl" => report.keys[0] = 0x0020,
        "minus" => report.keys[0] = 0x0040,
        "ls" => report.keys[0] = 0x0080,
        "capture" => report.keys[0] = 0x0100,
        "leftSr" => report.keys[0] = 0x4000,
        "leftSl" => report.keys[0] = 0x8000,
        "b" => report.keys[1] = 0x0001,
        "a" => report.keys[1] = 0x0002,
        "y" => report.keys[1] = 0x0004,
        "x" => report.keys[1] = 0x0008,
        "r" => report.keys[1] = 0x0010,
        "zr" => report.keys[1] = 0x0020,
        "plus" => report.keys[1] = 0x0040,
        "rs" => report.keys[1] = 0x0080,
        "home" => report.keys[1] = 0x0100,
        "c" => report.keys[1] = 0x1000,
        "rightSr" => report.keys[1] = 0x4000,
        "rightSl" => report.keys[1] = 0x8000,
        "leftStickUp" => report.sticks[0] = (0, 1500),
        "leftStickDown" => report.sticks[0] = (0, -1500),
        "leftStickLeft" => report.sticks[0] = (-1500, 0),
        "leftStickRight" => report.sticks[0] = (1500, 0),
        "rightStickUp" => report.sticks[1] = (0, 1500),
        "rightStickDown" => report.sticks[1] = (0, -1500),
        "rightStickLeft" => report.sticks[1] = (-1500, 0),
        "rightStickRight" => report.sticks[1] = (1500, 0),
        _ => panic!("不认识：{action}"),
    }
    report
}

/// 按住 A 键时做 `clear`。之后这个键松开且不再出现，松开重按才生效。
fn stays_released_after<B: Board>(clear: fn(&Rig<B>)) {
    let rig = playing::<B>(Mode::Gamepad, Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);

    clear(&rig);
    rig.advance(LAG);
    let since = rig.link().samples().len();
    // 按着不放时，系统会不断重复按下。
    rig.hands.key("KeyL", true);
    rig.advance(ms(2000));
    let samples = rig.link().samples();
    assert!(samples.len() > since + 100);
    let again = samples[since..].iter().find(|seen| !seen.neutral);
    assert_eq!(again, None, "还按着的键不能自己重新按下");

    rig.hands.key("KeyL", false);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);
}

fn reloading_the_page_keeps_held_keys_released<B: Board>() {
    stays_released_after::<B>(|rig| rig.gamepad.detach());
}

/// 没有配置自动施工上限，端口拒绝交出自动租约，手动控制被取回。
/// 交接期间只推进开发板的时间：悬浮手柄这时没来得及提交，不会自己发现并暂停。
fn a_failed_automation_start_keeps_held_keys_released<B: Board>() {
    stays_released_after::<B>(|rig| {
        let refused = thread::scope(|scope| {
            let call = scope.spawn(|| rig.gamepad.acquire_automation().map(drop));
            while !call.is_finished() {
                rig.link().advance(ms(10));
                thread::sleep(ms(1));
            }
            call.join().unwrap()
        });
        assert_eq!(refused, Err(PortError::NotConfigured));
        assert!(!rig.gamepad.state().occupied);
    });
}

fn automation_pauses_the_pad_and_held_keys_stay_released<B: Board>() {
    let rig = Rig::<B>::with_automation();
    rig.connect(B::OTHER_MODE);
    rig.play(Grab::Keys);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);

    let auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    rig.advance(LAG);
    assert_eq!(state(&rig).0, Grab::Paused);
    assert_eq!(rig.pad.enter(Grab::Keys), Err("device_occupied"));
    assert!(rig.is_neutral());

    rig.during(|| drop(auto));
    rig.during(|| rig.gamepad.reclaim_manual()).unwrap();
    rig.advance(LAG);
    let since = rig.link().samples().len();
    rig.hands.key("KeyL", true);
    rig.advance(ms(1000));
    assert_eq!(state(&rig).0, Grab::Paused, "不能自己恢复");
    rig.pad.enter(Grab::Keys).unwrap();
    rig.hands.key("KeyL", true);
    rig.advance(ms(1000));
    let samples = rig.link().samples();
    assert!(samples.len() > since + 100);
    assert_eq!(samples[since..].iter().find(|seen| !seen.neutral), None);

    rig.hands.key("KeyL", false);
    assert!(rig.hands.key("KeyL", true));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);
}

/// 比对样例文件，`UPDATE_FIXTURES=1` 时重新生成。
#[test]
fn views_match_frontend_fixtures() {
    let rig = Rig::<SimLink>::new();
    let closed = rig.pad.state();
    rig.connect(Mode::Pointer);
    rig.play(Grab::Keys);
    let keys = rig.pad.state();
    rig.pad.enter(Grab::All).unwrap();
    rig.advance(ms(0));
    rig.hands.slide(120, -45);
    rig.advance(ms(100));
    let all = rig.pad.state();
    rig.hands.lose(Loss::Elevated);
    let elevated = rig.pad.state();
    let [away, lost] = [Loss::Away, Loss::Unheard].map(|reason| {
        rig.pad.enter(Grab::All).unwrap();
        rig.advance(ms(0));
        rig.hands.lose(reason);
        rig.pad.state()
    });
    rig.pad.pause(None);
    rig.pad.enter(Grab::Keys).unwrap();
    rig.advance(ms(0));
    rig.hands.key("Escape", true);
    let stopping = rig.pad.state();
    let mut actual = json!({
        "closed": closed, "keys": keys, "all": all,
        "elevated": elevated, "away": away, "lost": lost,
        "stopping": stopping,
    });
    for view in actual.as_object_mut().unwrap().values_mut() {
        view["version"] = json!(0); // 取决于推送次数
    }
    let path = repo("apps/desktop/src/api/fixtures/pad.json");
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        fs::write(&path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
    }
    let expected: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(actual, expected);
}
