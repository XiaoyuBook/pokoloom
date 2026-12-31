//! 接线层的测试，见 `rig`。属性测试失败时用 GAMEPAD_SEED=<种子> 重放。

mod rig;

use input_port::easycon::sim::{Injection as EasyFault, SimEasyCon};
use input_port::manual::{Capabilities, ControlMode, LinkLoss, PadButton, PadState, StickPosition};
use input_port::port::{Abort, CloseReason, Closed, ConnectError, Outcome};
use input_port::session::{Fault, StopResult};
use input_port::sim::{Controls, Injection, Observed, SimLink};
use pokoloom_desktop::gamepad::{
    Backend, CapabilityView, DeviceKind, EndCause, Gamepad, Mode, Phase, Refused, Release,
    SystemBackend, Tilt, Unreleased, View, outcome_code,
};
use pokoloom_desktop::shell::close_warnings;
use rig::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

on_each_board! {
    an_interruption_is_atomic_with_concurrent_input
    input_never_crosses_connections
    input_lasts_only_while_it_is_repeated
    modal_dialogs_open_only_after_a_confirmed_release
    a_stuck_operation_blocks_neither_input_nor_the_stop
    a_refused_operation_releases_too
    stopping_while_connecting_cancels_it
    failures_are_reported_and_allow_another_try
    shutting_down_releases_first
    an_unconfirmed_release_is_remembered_until_the_next_connection
    nothing_stays_pressed_and_nothing_comes_back
    views_are_pushed_in_order_and_hide_the_port
    sticks_are_accepted_as_they_are_and_never_flood_the_page
    a_stop_during_the_handshake_is_reported
    a_dialog_may_open_while_disconnecting
    each_board_is_remembered_until_it_returns
}

/// 打断之后，指针从原来的位置继续，不会跳回去再来一次。
#[test]
fn interruptions_never_move_the_pointer() {
    let rig = Rig::<SimLink>::new();
    let mut epoch = rig.connect(Mode::Pointer);
    let slide = |epoch, by| rig.gamepad.drive(epoch, PadState::default(), by);
    assert_eq!(slide(epoch, (5000, -40)), Ok(()));
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (5000, -40));
    drop(rig.during(|| rig.gamepad.rest()).unwrap());
    assert_eq!(slide(epoch, (9, 9)), Err(Refused::Cleared(epoch + 1)));
    epoch = rig.epoch();
    assert_eq!(slide(epoch, (7, 0)), Ok(()));
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (5007, -40));
}

/// 打断一旦开始，之后的旧输入一律不接受，与它同时进行的提交也不例外。
fn an_interruption_is_atomic_with_concurrent_input<B: Board>() {
    let rig = Rig::<B>::new();
    let mut epoch = rig.connect(Mode::Gamepad);
    for _ in 0..40 {
        let resting = AtomicBool::new(false);
        let ready = Barrier::new(2);
        thread::scope(|scope| {
            let hand = scope.spawn(|| {
                ready.wait();
                loop {
                    let after = resting.load(Ordering::SeqCst);
                    let pressed = rig.press(epoch, &["a"]);
                    if after {
                        assert_eq!(pressed, Err(Refused::Unavailable));
                        return;
                    }
                }
            });
            ready.wait();
            let rest = rig.during(|| rig.gamepad.rest()).unwrap();
            resting.store(true, Ordering::SeqCst);
            hand.join().unwrap();
            assert!(rig.link().is_centered());
            rig.advance(LAG);
            assert!(rig.is_neutral());
            drop(rest);
        });
        let now = rig.epoch();
        assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Cleared(now)));
        rig.advance(LAG);
        assert!(rig.is_neutral());
        epoch = now;
    }
}

/// 一侧断开时设备会松开全部。向界面推送卡住了，也不能让还按着的键随下一次提交又按下去。
#[test]
fn a_side_leaving_is_noticed_even_when_pushing_is_stuck() {
    let rig = Rig::<SimLink>::new();
    let epoch = rig.connect(Mode::Gamepad);
    rig.pushing.stuck.store(true, Ordering::SeqCst);
    // 按键状态的变化让推送卡住，之后只有提交时才看得到两侧的变化。
    let press = || {
        rig.link().advance(ms(10));
        thread::sleep(ms(1));
        rig.press(epoch, &["a"])
    };
    let start = Instant::now();
    while !rig.pushing.waiting.load(Ordering::SeqCst) {
        assert_eq!(press(), Ok(()));
        assert!(start.elapsed() < PATIENCE, "没有推送");
    }
    rig.link().inject(Injection::LoseLeft);
    let refused = (0..1000).find_map(|_| press().err());
    rig.pushing.stuck.store(false, Ordering::SeqCst);
    assert_eq!(refused, Some(Refused::Cleared(epoch + 1)));
}

fn input_never_crosses_connections<B: Board>() {
    let rig = Rig::<B>::new();
    assert_eq!(rig.press(0, &["a"]), Err(Refused::Unavailable));
    let old = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(old, &["a"]), Ok(()));
    assert_eq!(rig.end(EndCause::Disconnect), Some(B::BEST));
    assert_eq!(rig.press(old, &["a"]), Err(Refused::Unavailable));
    let new = rig.connect(Mode::Gamepad);
    assert_eq!(rig.gamepad.state().generation, 2);
    assert_eq!(rig.press(old, &["a"]), Err(Refused::Cleared(new)));
    rig.advance(LAG);
    assert!(rig.is_neutral());
}

/// 一直重复就一直按着；提交的一方出了问题，不再重复，很快就松开。
fn input_lasts_only_while_it_is_repeated<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    let mut since = None;
    for _ in 0..30 {
        assert_eq!(rig.press(epoch, &["a", "zl"]), Ok(()));
        rig.advance(ms(100));
        since = since.or(Some(rig.link().samples().len()));
    }
    let samples = rig.link().samples();
    let held = &samples[since.unwrap()..];
    assert!(held.len() > 100);
    assert!(held.iter().all(|seen| seen.keys == ["a", "zl"]));
    rig.advance(TTL + LAG);
    assert!(rig.is_neutral());
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Connected);
    assert_eq!(view.held.unwrap().buttons, [""; 0]);
}

fn modal_dialogs_open_only_after_a_confirmed_release<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a", "zl"]), Ok(()));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a", "zl"]);

    let rest = rig.during(|| rig.gamepad.rest()).unwrap();
    assert!(rig.link().is_centered(), "返回之前开发板已处理归中");
    let during = rig.gamepad.state();
    assert!(during.operating && during.epoch > epoch);
    for epoch in [epoch, during.epoch] {
        assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Unavailable));
    }
    rig.advance(ms(1300));
    assert!(rig.is_neutral());
    assert!(rig.link().is_centered(), "期间只查询过状态");

    drop(rest);
    let after = rig.gamepad.state();
    assert!(!after.operating);
    // 对话框弹出前按着的键，关闭后也不生效。
    assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Cleared(after.epoch)));
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert_eq!(rig.press(after.epoch, &["home"]), Ok(()));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["home"]);

    // 没法确认松键时不许弹出。
    let refusal = rig.while_stuck(|| rig.gamepad.rest().err());
    assert_eq!(refusal, Some("input_not_released"));
    rig.until("断线", |view| view.connection == Phase::Disconnected);
    assert!(rig.gamepad.rest().is_ok(), "没有连接时不妨碍对话框");
}

/// P0/A1：自动施工占用端口（Owner::Automation）时，`rest` 与前端模态封锁必须返回 `device_occupied`。
#[test]
fn automation_occupation_rejects_rest_with_device_occupied() {
    let rig = Rig::<SimLink>::with_automation();
    let _page = rig.connect(Mode::Pointer);
    let auto_lease = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    assert!(rig.gamepad.state().occupied);
    assert_eq!(rig.gamepad.rest().err(), Some("device_occupied"));
    assert_eq!(
        rig.gamepad.acquire_modal_hold().err(),
        Some("device_occupied")
    );
    assert!(!rig.gamepad.state().operating);

    // 归还自动化租约并取回手动控制后，弹窗前松键恢复正常。
    rig.during(|| drop(auto_lease));
    rig.during(|| rig.gamepad.reclaim_manual()).unwrap();
    assert!(!rig.gamepad.state().occupied);
    let rest = rig.during(|| rig.gamepad.rest()).unwrap();
    assert!(rig.gamepad.state().operating);
    drop(rest);
    assert!(!rig.gamepad.state().operating);
}

/// P1/A1：前端模态封锁在模态框打开期间保持 `operating: true`，关闭后才解除；页面重载时自动回收。
#[test]
fn modal_hold_persists_until_released_or_detached() {
    let rig = Rig::<SimLink>::new();
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a"]), Ok(()));
    rig.advance(LAG);

    let hold = rig.during(|| rig.gamepad.acquire_modal_hold()).unwrap();
    assert!(rig.gamepad.state().operating);
    assert_eq!(rig.press(rig.epoch(), &["b"]), Err(Refused::Unavailable));

    let epoch_before = rig.gamepad.state().epoch;
    rig.gamepad.release_modal_hold(hold);
    let view = rig.gamepad.state();
    assert!(!view.operating && view.epoch > epoch_before);
    // 重复释放幂等，不重复递增 epoch。
    rig.gamepad.release_modal_hold(hold);
    assert_eq!(rig.gamepad.state().epoch, view.epoch);

    // 页面重载时 `detach()` 回收泄漏的前端模态封锁，但不影响 Rust 系统对话框的 `Rest` 守卫。
    let leaked = rig.during(|| rig.gamepad.acquire_modal_hold()).unwrap();
    let rust_rest = rig.during(|| rig.gamepad.rest()).unwrap();
    assert!(rig.gamepad.state().operating);
    rig.gamepad.detach();
    assert!(rig.gamepad.state().operating, "Rust 侧系统对话框仍在打开");
    drop(rust_rest);
    assert!(
        !rig.gamepad.state().operating,
        "前端残留封锁已被 detach 回收"
    );
    rig.gamepad.release_modal_hold(leaked);
    assert!(!rig.gamepad.state().operating);
}

/// PR #43 P3 最小反例：`acquire_modal_hold` 等待串口松键期间页面重载（`detach()`），
/// 松键完成后必须放弃旧令牌，`operating` 恢复为 false，不把封锁留给新页面。
#[test]
fn modal_hold_abandoned_if_page_detaches_while_waiting_for_release() {
    let rig = Rig::<SimLink>::new();
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a"]), Ok(()));
    rig.advance(LAG);
    assert!(!rig.is_neutral());

    // 串口短暂卡住 100ms（小于 200ms 写超时）：在推进模拟时间前，`acquire_modal_hold` 会卡在等待固件松键，
    // 推进后松键会成功返回，从而精确复现「等松键期间 detach 后仍登记令牌」的反例。
    rig.link().inject(Injection::Block(ms(100)));
    let result = thread::scope(|scope| {
        let pending = scope.spawn(|| rig.gamepad.acquire_modal_hold());
        let start = Instant::now();
        while !rig.gamepad.state().operating {
            assert!(start.elapsed() < PATIENCE, "未进入 operating");
            thread::sleep(ms(1));
        }
        // 等待松键期间页面重载。
        rig.gamepad.detach();
        // 推进模拟时间让串口阻塞解除并完成固件松键。
        while !pending.is_finished() {
            rig.step();
        }
        pending.join().unwrap()
    });
    assert!(
        result.is_err(),
        "等待松键期间已重载，必须放弃令牌，实际返回 {result:?}"
    );
    assert!(
        !rig.gamepad.state().operating,
        "松键完成后新页面 operating 须为 false"
    );
    assert_eq!(rig.press(rig.epoch(), &["a"]), Ok(()), "新页面应可立即操作");
}

/// 属性测试：任意交错的 `acquire_modal_hold`（含阻塞等待中 `detach`）、重复/过旧释放与 Rust `rest`
/// 在全部当前页面封锁和系统框守卫释放后，`operating` 必定归零且页面可立即接管。
#[test]
fn modal_hold_and_detach_sequences_never_leak_operating() {
    let rig = Rig::<SimLink>::new();
    let _page = rig.connect(Mode::Gamepad);
    let mut seed = 0x517c_c1b7_2722_0a95_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut active_holds: Vec<u64> = Vec::new();
    let mut stale_holds: Vec<u64> = Vec::new();
    let mut rust_rests = Vec::new();

    for _ in 0..40 {
        match next(6) {
            0 => {
                // 正常前端模态封锁。
                let id = rig.during(|| rig.gamepad.acquire_modal_hold()).unwrap();
                active_holds.push(id);
            }
            1 => {
                // 阻塞等待松键期间发生 1~2 次页面重载：
                // - 若原本未处于 operating，可精确等到本次请求进入阻塞后再 detach，必返回 page_reloaded；
                // - 若原本已有封锁，则测试与 detach 并发：要么放弃旧令牌，要么在 detach 后以新代际成功登记。
                let reloads = (next(2) + 1) as usize;
                let was_operating = rig.gamepad.state().operating;
                rig.link().inject(Injection::Block(ms(80)));
                let result = thread::scope(|scope| {
                    let pending = scope.spawn(|| rig.gamepad.acquire_modal_hold());
                    if !was_operating {
                        let start = Instant::now();
                        while !rig.gamepad.state().operating {
                            assert!(start.elapsed() < PATIENCE);
                            thread::sleep(ms(1));
                        }
                    } else {
                        thread::sleep(ms(2));
                    }
                    for _ in 0..reloads {
                        rig.gamepad.detach();
                    }
                    while !pending.is_finished() {
                        rig.step();
                    }
                    pending.join().unwrap()
                });
                stale_holds.append(&mut active_holds);
                if !was_operating {
                    assert_eq!(result, Err("page_reloaded"));
                } else {
                    match result {
                        Err("page_reloaded") => {}
                        Ok(id) => active_holds.push(id),
                        other => panic!("意外结果：{other:?}"),
                    }
                }
            }
            2 => {
                // 单独页面重载：回收所有当前页面令牌，但不影响 Rust 侧系统对话框守卫。
                rig.gamepad.detach();
                stale_holds.append(&mut active_holds);
            }
            3 => {
                // 释放一个当前页面令牌或重复/未知令牌（幂等）。
                if let Some(id) = active_holds.pop() {
                    rig.gamepad.release_modal_hold(id);
                    stale_holds.push(id);
                } else if let Some(&stale) = stale_holds.first() {
                    rig.gamepad.release_modal_hold(stale);
                } else {
                    rig.gamepad.release_modal_hold(999_999);
                }
            }
            4 => {
                // Rust 系统对话框守卫。
                let rest = rig.during(|| rig.gamepad.rest()).unwrap();
                rust_rests.push(rest);
            }
            _ => {
                rust_rests.pop();
            }
        }
        let expected_operating = !active_holds.is_empty() || !rust_rests.is_empty();
        assert_eq!(rig.gamepad.state().operating, expected_operating);
    }

    for id in active_holds {
        rig.gamepad.release_modal_hold(id);
    }
    for id in stale_holds {
        rig.gamepad.release_modal_hold(id);
    }
    rust_rests.clear();
    assert!(!rig.gamepad.state().operating);
    assert_eq!(rig.press(rig.epoch(), &["a"]), Ok(()));
}

/// P1-1 / P1-A2：`run_connect` 在切入 `Connected` 前与 `line.ending` 竞态时绝不发布 `Connected`。
#[test]
fn run_connect_race_with_estop_never_publishes_connected() {
    let rig = Rig::<SimLink>::new();
    let gamepad = rig.gamepad.clone();
    *rig.bench.before_connected_hook.lock().unwrap() = Some(Box::new(move || {
        gamepad.request_end(EndCause::EmergencyStop);
    }));
    let started = rig
        .gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
        .unwrap();
    assert_eq!(started.connection, Phase::Connecting);
    assert_eq!(started.attempt, 1);
    rig.during(|| {
        while rig.gamepad.state().connection == Phase::Connecting {
            thread::sleep(ms(1));
        }
    });
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Stopped);
    assert_eq!(view.generation, 0);
    assert_eq!(view.attempt, 1);
    assert!(!rig.link().is_open());
    let saw_connected = rig
        .views
        .lock()
        .unwrap()
        .iter()
        .any(|v| v.connection == Phase::Connected);
    assert!(!saw_connected, "已请求急停的连接绝不可发布 Connected");
}

/// `attempt` 在每次连接尝试（包括失败、取消和成功）时单调递增。
#[test]
fn attempt_id_increments_monotonically() {
    let rig = Rig::<SimLink>::new();
    *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
    let first = rig
        .gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
        .unwrap();
    assert_eq!(first.attempt, 1);
    rig.until("失败", |v| v.connection == Phase::Disconnected);

    *rig.bench.refuse.lock().unwrap() = None;
    rig.connect(Mode::Gamepad);
    assert_eq!(rig.gamepad.state().attempt, 2);
    assert_eq!(rig.gamepad.state().generation, 1);
    rig.end(EndCause::Disconnect);

    rig.connect(Mode::Pointer);
    assert_eq!(rig.gamepad.state().attempt, 3);
    assert_eq!(rig.gamepad.state().generation, 2);
}

/// 设备操作卡在串口写入里时，提交立即返回，急停照样发出并如实报告。
fn a_stuck_operation_blocks_neither_input_nor_the_stop<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    rig.link().block(ms(60_000));
    thread::scope(|scope| {
        // 时间不前进，这次写入一直不返回。
        let stuck = scope.spawn(|| rig.gamepad.set_mode(B::OTHER_MODE));
        while !rig.gamepad.state().operating {
            thread::sleep(ms(1));
        }
        let start = Instant::now();
        assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Unavailable));
        assert_eq!(rig.gamepad.host("wake"), Err("device_busy"));
        rig.gamepad.request_end(EndCause::EmergencyStop);
        // 之后的断开不会把急停改成普通断开。
        rig.gamepad.request_end(EndCause::Disconnect);
        assert!(start.elapsed() < ms(200), "{:?}", start.elapsed());
        assert_eq!(rig.gamepad.ended(), Some(Release::Unconfirmed));
        assert!(start.elapsed() < ms(3000), "{:?}", start.elapsed());
        assert_eq!(stuck.join().unwrap(), Err("connection_closed"));
    });
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Stopped);
    let report = view.release.unwrap();
    assert_eq!(report.cause, EndCause::EmergencyStop);
    assert_eq!(report.result, Release::Unconfirmed);
}

/// 设备不支持的操作不经过驱动，也要先松开。
fn a_refused_operation_releases_too<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a", "zl"]), Ok(()));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a", "zl"]);
    assert!(rig.during(|| rig.gamepad.host("wake")).is_err());
    rig.advance(LAG);
    assert!(rig.is_neutral());
    let now = rig.gamepad.state();
    assert_eq!(now.connection, Phase::Connected);
    assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Cleared(now.epoch)));
}

/// 摇杆在设备上只有有限的级数，取整由驱动负责：怎么推都接受，回中就是回中，
/// 不停地推也不会把界面淹没。
fn sticks_are_accepted_as_they_are_and_never_flood_the_page<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    rig.advance(ms(1500));
    let start = Instant::now();
    let before = rig.views.lock().unwrap().len();
    let mut tilted = false;
    for x in -100..=100 {
        let held = PadState {
            left: StickPosition { x: x * 10, y: 0 },
            right: StickPosition { x: 0, y: x },
            ..PadState::default()
        };
        assert_eq!(rig.gamepad.drive(epoch, held, (0, 0)), Ok(()));
        rig.advance(LAG);
        assert_eq!(rig.is_neutral(), x == 0, "{x}");
        tilted |= !rig.is_neutral();
    }
    assert!(tilted);
    // 每两次之间至少隔 25 毫秒。
    let pushed = rig.views.lock().unwrap().len() - before;
    let most = start.elapsed().as_millis() / 25 + 2;
    assert!(pushed as u128 <= most, "{pushed} 次，最多 {most} 次");
    let held = rig.gamepad.state().held.unwrap();
    assert_eq!(held.left, Tilt { x: 1000, y: 0 });
}

fn stopping_while_connecting_cancels_it<B: Board>() {
    for (cause, phase) in [
        (EndCause::EmergencyStop, Phase::Stopped),
        (EndCause::Disconnect, Phase::Disconnected),
    ] {
        let rig = Rig::<B>::new();
        rig.bench.hold.store(true, Ordering::SeqCst);
        let connect = || rig.gamepad.connect(B::KIND, "COM3".into(), Mode::Gamepad);
        assert_eq!(connect().unwrap().connection, Phase::Connecting);
        assert_eq!(connect(), Err("device_busy"));
        rig.gamepad.request_end(cause);
        rig.bench.hold.store(false, Ordering::SeqCst);
        rig.during(|| rig.gamepad.ended());
        let view = rig.gamepad.state();
        assert_eq!((view.connection, view.generation), (phase, 0));
        assert_eq!(view.error, None, "主动取消不算故障");
        assert!(!rig.link().is_open());
        assert_eq!(rig.press(view.epoch, &["a"]), Err(Refused::Unavailable));
    }
}

fn failures_are_reported_and_allow_another_try<B: Board>() {
    let rig = Rig::<B>::new();
    for (kind, code) in [
        (io::ErrorKind::NotConnected, "port_unavailable"),
        // 本程序上一次连接的句柄系统还没收回去：端口不可用，稍后再试。
        (io::ErrorKind::ResourceBusy, "port_unavailable"),
        (io::ErrorKind::TimedOut, "port_open_failed"),
    ] {
        *rig.bench.refuse.lock().unwrap() = Some(kind);
        rig.gamepad
            .connect(B::KIND, "COM3".into(), Mode::Gamepad)
            .unwrap();
        let view = rig.until("连接失败", |v| v.connection == Phase::Disconnected);
        assert_eq!((view.error, view.release), (Some(code), None));
    }
    *rig.bench.refuse.lock().unwrap() = None;
    rig.connect(Mode::Gamepad);
    assert_eq!(rig.gamepad.state().error, None);
    rig.link().unplug();
    let view = rig.until("断线", |v| v.connection == Phase::Disconnected);
    assert_eq!(view.error, Some("link_lost"));
    let report = view.release.unwrap();
    assert_eq!(report.cause, EndCause::LinkLost);
    assert_eq!(report.result, Release::Unconfirmed);
}

/// 选了开发板就只会打开开发板，不会悄悄换成模拟设备，反过来也一样。
#[test]
fn each_kind_opens_its_own_device() {
    // 系统里没有这个串口，因此不会碰到真实设备。
    let port = "pokoloom-no-such-port";
    for kind in DeviceKind::ALL {
        let real = matches!(kind, DeviceKind::Twinjoy | DeviceKind::Easycon);
        let asked = AtomicBool::new(false);
        let listed = || {
            asked.store(true, Ordering::SeqCst);
            Ok(vec![port.to_owned()])
        };
        let opened = SystemBackend::open_among(kind, port, &Abort::new(), listed);
        assert_eq!(asked.into_inner(), real, "只有开发板才需要串口");
        match opened {
            Ok((simulated, _)) => {
                assert!(!real);
                let device = simulated.info().capabilities.device;
                let easycon = kind == DeviceKind::SimulatedEasycon;
                assert_eq!(device == "EasyCon", easycon, "{device}");
                simulated.close();
            }
            Err(error) => assert!(real && matches!(error, ConnectError::Open(_))),
        }
        if real {
            let unlisted = SystemBackend.open(kind, "../not-a-port", &Abort::new());
            let refused = Err(ConnectError::Open(io::ErrorKind::NotFound));
            assert_eq!(unlisted.map(drop), refused);
        }
    }
}

/// 最小反例：按着对侧的键时任一侧断开、或重新连上，还没得知就照常重复提交，键不能重新按下。
#[test]
fn a_side_leaving_or_returning_invalidates_what_is_held() {
    let cases = [
        (Injection::LoseLeft, ["a", "zr"], (false, true)),
        (Injection::LoseRight, ["up", "zl"], (true, false)),
    ];
    for (fault, keys, expected_sides) in cases {
        let rig = Rig::<SimLink>::new();
        let mut epoch = rig.connect(Mode::Gamepad);
        assert_eq!(rig.press(epoch, &keys), Ok(()));
        rig.advance(LAG);
        assert!(!rig.is_neutral());

        let sides = |view: &View| {
            let host = view.host.as_ref().unwrap();
            (host.left_ready, host.right_ready)
        };
        rig.link().inject(fault);
        let start = Instant::now();
        let now = loop {
            // 只重复提交，不看状态：先发现通断的也可能是提交本身。
            rig.step();
            match rig.press(epoch, &keys) {
                Ok(()) => assert!(start.elapsed() < PATIENCE, "一直接受旧输入"),
                Err(Refused::Cleared(now)) => break now,
                Err(other) => panic!("{other:?}"),
            }
        };
        let lost = rig.gamepad.state();
        assert_eq!(sides(&lost), expected_sides);
        assert!(lost.epoch > epoch && now > epoch);
        // 少一侧时模拟主机不采样，改为核对开发板最后收到的报文。
        rig.advance(ms(300));
        let last = rig.link().with_device(|d| {
            let frames = d.trace().iter().rev();
            let mut frames =
                frames.filter(|seen| matches!(seen, Observed::Pad(_) | Observed::Dual(_)));
            frames.next().cloned()
        });
        assert_eq!(last, Some(Observed::Dual(Controls::default())));

        // 重连主机让断掉的一侧回来，同样要松开重按。
        rig.during(|| rig.gamepad.host("connect")).unwrap();
        let before = rig.gamepad.state();
        epoch = before.epoch;
        if sides(&before) != (true, true) {
            let back = rig.until("两侧重新连上", |view| sides(view) == (true, true));
            assert!(back.epoch > epoch);
            let cleared = Err(Refused::Cleared(back.epoch));
            assert_eq!(rig.press(epoch, &["a"]), cleared);
            epoch = back.epoch;
        }
        rig.advance(ms(300));
        assert!(rig.is_neutral());
        assert_eq!(rig.press(epoch, &["a"]), Ok(()));
        rig.advance(LAG);
        assert_eq!(rig.report().keys, [0, 2]);
    }
}

fn shutting_down_releases_first<B: Board>() {
    let rig = Rig::<B>::new();
    assert_eq!(rig.gamepad.shut_down(), []);
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a", "zl"]), Ok(()));
    rig.advance(LAG);
    let left = rig.during(|| rig.gamepad.shut_down());
    assert_eq!(rig.gamepad.state().release.unwrap().result, B::BEST);
    // 固件不回报的，做到最好也要提醒。
    assert_eq!(left.is_empty(), B::BEST == Release::FirmwareProcessed);
    assert!(!rig.link().is_open());
    rig.advance(LAG);
    assert!(rig.is_neutral());
}

/// 一次没能确认的松键，在重新连上之前一直要提醒，不论之后又结束了几次、又失败了几次。
fn an_unconfirmed_release_is_remembered_until_the_next_connection<B: Board>() {
    let rig = Rig::<B>::new();
    let shut_down = || {
        let left = rig.during(|| rig.gamepad.shut_down());
        assert!(left.len() <= 1, "同一块开发板只留最近一次");
        let Some(Unreleased { port, report }) = left.first() else {
            return Release::FirmwareProcessed;
        };
        assert_eq!(port, "COM3");
        assert_eq!(
            (report.device, report.holds_on_link_loss),
            (B::KIND, B::HOLDS)
        );
        report.result
    };
    for stop_first in [false, true] {
        let epoch = rig.connect(Mode::Gamepad);
        assert_eq!(rig.gamepad.state().release, None);
        assert_eq!(rig.press(epoch, &["a"]), Ok(()));
        rig.advance(LAG);
        if stop_first {
            rig.stop_unanswered();
        } else {
            rig.link().unplug();
        }
        rig.until("断线", |view| view.connection != Phase::Connected);
        assert_eq!(shut_down(), Release::Unconfirmed);
        assert_eq!(shut_down(), Release::Unconfirmed);
        // 重新连接没有成功，也不算。
        *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
        rig.gamepad
            .connect(B::KIND, "COM3".into(), Mode::Gamepad)
            .unwrap();
        rig.until("连接失败", |view| {
            view.connection == Phase::Disconnected
        });
        assert_eq!(shut_down(), Release::Unconfirmed);
        *rig.bench.refuse.lock().unwrap() = None;
    }
    rig.connect(Mode::Gamepad);
    assert_eq!(shut_down(), B::BEST);
}

/// 断线后不会自己松键的设备要让用户看到更重的警告，也要说明缺了什么。
#[test]
fn device_limits_are_described() {
    use ControlMode::{Gamepad, Motion, Pointer};
    let all: Vec<_> = PadButton::ALL.to_vec();
    let some = vec![PadButton::A, PadButton::Zl];
    let timed = LinkLoss::ReleasesUnverified(ms(150));
    type Case = (
        Vec<PadButton>,
        &'static [ControlMode],
        LinkLoss,
        Option<&'static str>,
    );
    let cases: [Case; 4] = [
        (all.clone(), &[Gamepad, Pointer, Motion], timed, None),
        (
            some.clone(),
            &[Gamepad, Pointer, Motion],
            timed,
            Some("没有这些按键"),
        ),
        (all, &[Gamepad, Pointer], timed, Some("没有体感")),
        (
            some,
            &[Gamepad],
            LinkLoss::HoldsLastState,
            Some("没有这些按键，没有鼠标模式，没有体感"),
        ),
    ];
    for (buttons, modes, link_loss, reason) in cases {
        let view = CapabilityView::from(&Capabilities {
            device: "测试板",
            buttons: buttons.iter().copied().collect(),
            opposite_directions: true,
            modes,
            host_actions: &[],
            host_status: true,
            link_loss,
            best_release: StopResult::HostWritten,
        });
        assert_eq!(view.buttons.len(), buttons.len());
        assert_eq!(view.modes.len(), modes.len().min(2));
        let reason = reason.map(|text| format!("测试板 {text}"));
        assert_eq!(view.unsupported_reason, reason);
        assert_eq!(
            view.holds_on_link_loss,
            link_loss == LinkLoss::HoldsLastState
        );
        assert_eq!(view.best_release, Release::HostWritten);
    }
}

/// 悬浮手柄从不提交这些，但驱动拒绝时要真的松开，之后还能接着用。
#[test]
fn what_the_board_cannot_do_releases_everything() {
    fn check<B: Board>(held: &[&str], motion: (i32, i32), accepted: bool) {
        let rig = Rig::<B>::new();
        let epoch = rig.connect(Mode::Gamepad);
        assert_eq!(rig.press(epoch, &["a"]), Ok(()));
        rig.advance(LAG);
        assert_eq!(rig.keys(), ["a"]);
        let buttons = held
            .iter()
            .map(|name| pokoloom_desktop::gamepad::button(name).unwrap());
        let held = PadState {
            buttons: buttons.collect(),
            ..PadState::default()
        };
        let expected = match accepted {
            true => Ok(()),
            false => Err(Refused::Cleared(epoch + 1)),
        };
        assert_eq!(rig.gamepad.drive(epoch, held, motion), expected);
        rig.advance(LAG);
        assert_eq!(rig.is_neutral(), !accepted);
        if !accepted {
            assert_eq!(rig.press(epoch, &["a"]), expected);
            assert_eq!(rig.press(epoch + 1, &["a"]), Ok(()));
            rig.advance(LAG);
            assert_eq!(rig.keys(), ["a"]);
        }
    }
    check::<SimLink>(&["up", "down"], (0, 0), true);
    check::<EasyLink>(&["a", "up", "down"], (0, 0), false);
    check::<EasyLink>(&["a", "leftSl"], (0, 0), false);
    // 不在鼠标模式。
    check::<SimLink>(&["a"], (1, 0), false);
    check::<EasyLink>(&["a"], (0, 1), false);
}

/// 伊机控连不上或中途出故障时，各说各的原因。
#[test]
fn easycon_faults_have_their_own_messages() {
    let connect = |link: EasyLink| {
        let rig = Rig::<EasyLink>::new();
        *rig.bench.link.lock().unwrap() = link;
        let port = "COM3".into();
        rig.gamepad
            .connect(DeviceKind::Easycon, port, Mode::Gamepad)
            .unwrap();
        let view = rig.until("结果", |v| v.connection != Phase::Connecting);
        (rig, view)
    };
    let board = |baud| SimLink::manual_with(SimEasyCon::new(baud, PERIOD));
    let silent = connect(board(57_600)).1;
    assert_eq!(
        (silent.error, silent.release),
        (Some("device_no_answer"), None)
    );
    let link = board(115_200);
    link.inject(EasyFault::Script(true));
    assert_eq!(connect(link).1.error, Some("device_script_running"));

    // 读不到时没法核对松键有没有被拒绝，写出了也只能算无法确认。
    for (fault, code, neutral) in [
        (EasyFault::ReadFails, "device_read_failed", true),
        (EasyFault::Script(true), "device_script_running", false),
    ] {
        let (rig, _) = connect(board(115_200));
        assert_eq!(rig.press(rig.epoch(), &["a"]), Ok(()));
        rig.advance(LAG);
        rig.link().inject(fault);
        let view = rig.until("故障", |v| v.connection == Phase::Disconnected);
        assert_eq!(view.error, Some(code));
        let report = view.release.unwrap();
        assert_eq!(report.result, Release::Unconfirmed);
        assert!(report.holds_on_link_loss);
        rig.advance(LAG);
        assert_eq!(rig.is_neutral(), neutral);
    }
}

/// 试速率的过程中也能取消和急停，结果要在界面等待的时限内给出。
#[test]
fn a_slow_connection_can_be_stopped_midway() {
    for cause in [EndCause::Disconnect, EndCause::EmergencyStop] {
        for steps in [0, 3, 6, 9] {
            let rig = Rig::<EasyLink>::new();
            let port = "COM3".into();
            rig.gamepad
                .connect(DeviceKind::Easycon, port, Mode::Gamepad)
                .unwrap();
            for _ in 0..steps {
                rig.step();
            }
            let start = Instant::now();
            rig.end(cause);
            assert!(start.elapsed() < ms(3000), "{:?}", start.elapsed());
            let view = rig.until("结束", |v| v.connection != Phase::Connecting);
            let stopped = cause == EndCause::EmergencyStop;
            let phase = if stopped {
                Phase::Stopped
            } else {
                Phase::Disconnected
            };
            assert_eq!((view.connection, view.error), (phase, None));
            assert!(!rig.link().is_open());
        }
    }
}

/// 端口没有打开过就急停：这次什么也没有发送，不多报；同一块开发板上次断线留下的照样提醒。
#[test]
fn a_stop_before_the_port_opens_reports_only_what_was_left() {
    for (kind, port, same) in [
        (DeviceKind::Easycon, "COM3", true),
        (DeviceKind::Easycon, "COM12", false),
        (DeviceKind::Twinjoy, "COM3", false),
    ] {
        let rig = Rig::<EasyLink>::new();
        rig.connect(Mode::Gamepad);
        rig.link().unplug();
        let lost = rig.until("断线", |v| v.connection == Phase::Disconnected);
        *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
        rig.bench.hold.store(true, Ordering::SeqCst);
        rig.gamepad
            .connect(kind, port.into(), Mode::Gamepad)
            .unwrap();
        rig.gamepad.end(true);
        rig.bench.hold.store(false, Ordering::SeqCst);
        let ended = rig.gamepad.ended();
        let view = rig.gamepad.state();
        assert_eq!(view.connection, Phase::Stopped);
        let left = lost.release.filter(|_| same);
        assert_eq!((ended, view.release), (left.map(|r| r.result), left));
        let [one] = &view.unreleased[..] else {
            panic!("{:?}", view.unreleased)
        };
        assert_eq!((one.result, one.latest), (Release::Unconfirmed, same));
    }
}

/// 端口已经打开、写过数据，急停就要给出结果，没得到固件回报的要提醒。
fn a_stop_during_the_handshake_is_reported<B: Board>() {
    for steps in [0, 1, 3] {
        let rig = Rig::<B>::new();
        rig.gamepad
            .connect(B::KIND, "COM3".into(), Mode::Gamepad)
            .unwrap();
        let start = Instant::now();
        while !rig.link().is_open() {
            assert!(start.elapsed() < PATIENCE);
            thread::sleep(ms(1));
        }
        for _ in 0..steps {
            rig.step();
        }
        let ended = rig.end(EndCause::EmergencyStop).expect("要有结果");
        let left = rig.gamepad.shut_down();
        assert_eq!(left.is_empty(), ended == Release::FirmwareProcessed);
    }
    // 握手没有完成，松键最多做到哪一步就怎么说。
    for result in [StopResult::HostWritten, StopResult::Unconfirmed] {
        let rig = Rig::<B>::new();
        *rig.bench.breaks.lock().unwrap() = Some(Closed {
            reason: CloseReason::Fault(Fault::Handshake),
            release: result,
        });
        rig.bench.hold.store(true, Ordering::SeqCst);
        rig.gamepad
            .connect(B::KIND, "COM3".into(), Mode::Gamepad)
            .unwrap();
        rig.gamepad.end(true);
        rig.bench.hold.store(false, Ordering::SeqCst);
        assert_eq!(rig.gamepad.ended(), Some(result.into()));
        let left = rig.gamepad.shut_down();
        assert_eq!(left.len(), 1);
        // 从没连上过，也要按这种设备断线后会不会松键来提醒。
        assert_eq!(left[0].report.holds_on_link_loss, B::HOLDS);
    }
}

/// 正在断开时弹出提示：松键做到这台设备能做到的程度就放行，不要求每种设备都有固件回报。
fn a_dialog_may_open_while_disconnecting<B: Board>() {
    for _ in 0..5 {
        let rig = Rig::<B>::new();
        let epoch = rig.connect(Mode::Gamepad);
        assert_eq!(rig.press(epoch, &["a"]), Ok(()));
        rig.advance(LAG);
        rig.gamepad.request_end(EndCause::Disconnect);
        let rested = rig.during(|| rig.gamepad.rest().map(drop));
        assert_eq!(rested, Ok(()));
        // 固件确认松键后，模拟主机要到下一次采样才读得到。
        rig.advance(LAG);
        assert!(rig.is_neutral());
    }
}

/// 能回报的设备这次没有回报，只确认指令已写出，就不能放行。
#[test]
fn a_dialog_stays_closed_when_a_board_that_reports_did_not() {
    let rig = Rig::<SimLink>::new();
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a"]), Ok(()));
    rig.advance(LAG);
    rig.link().lose_reply();
    rig.gamepad.request_end(EndCause::Disconnect);
    let rested = rig.during(|| rig.gamepad.rest().map(drop));
    let view = rig.until("断开", |v| v.connection == Phase::Disconnected);
    assert_eq!(view.release.unwrap().result, Release::HostWritten);
    assert_eq!(rested, Err("input_not_released"));
}

/// 没确认松键的开发板各记各的：换别的设备、别的端口都不会消去，只有自己重新连上才会。
/// 模拟设备没有电可断，不算在内。
fn each_board_is_remembered_until_it_returns<B: Board>() {
    let rig = Rig::<B>::new();
    let left = || {
        let ports = rig.gamepad.shut_down().into_iter().map(|one| one.port);
        ports.collect::<Vec<_>>()
    };
    let lose = |kind, port: &str| {
        rig.connect_to(kind, port, Mode::Gamepad);
        rig.link().unplug();
        rig.until("断线", |v| v.connection == Phase::Disconnected);
    };
    lose(B::KIND, "COM3");
    lose(B::KIND, "COM12");
    lose(B::SIMULATED, "");
    assert_eq!(left(), ["COM3", "COM12"]);
    rig.connect_to(B::KIND, "COM3", Mode::Gamepad);
    let view = rig.gamepad.state();
    assert_eq!((view.release, view.unreleased.len()), (None, 1));
    assert!(!view.unreleased[0].latest);
    rig.link().unplug();
    rig.until("断线", |v| v.connection == Phase::Disconnected);
    assert_eq!(left(), ["COM12", "COM3"]);
    let view = rig.gamepad.state();
    let latest: Vec<_> = view.unreleased.iter().map(|one| one.latest).collect();
    assert_eq!(latest, [false, true]);
}

/// 自动施工的结果和上限错误还没有界面，先保证每种都有各自的说法。
#[test]
fn outcomes_have_distinct_codes() {
    use Outcome::*;
    let codes = [Completed, MoveAccepted, Skipped, Interrupted].map(outcome_code);
    assert_eq!(codes.iter().collect::<BTreeSet<_>>().len(), codes.len());
    assert_eq!(outcome_code(Skipped), "action_skipped");
}

/// 真实时间下的模拟设备入口，与界面里选模拟设备走同一条路。
#[test]
fn the_simulated_devices_work_end_to_end() {
    for (kind, result) in [
        (DeviceKind::SimulatedTwinjoy, Release::FirmwareProcessed),
        (DeviceKind::SimulatedEasycon, Release::HostWritten),
    ] {
        let gamepad = Gamepad::new(SystemBackend, |_| {});
        gamepad.connect(kind, String::new(), Mode::Gamepad).unwrap();
        let start = Instant::now();
        while gamepad.state().connection == Phase::Connecting {
            assert!(start.elapsed() < PATIENCE);
            thread::sleep(ms(5));
        }
        let view = gamepad.state();
        assert_eq!(view.device, Some(kind));
        let held = PadState {
            buttons: [PadButton::A].into_iter().collect(),
            ..PadState::default()
        };
        assert_eq!(gamepad.drive(view.epoch, held, (0, 0)), Ok(()));
        while gamepad.state().held.unwrap().buttons != ["a"] {
            assert!(start.elapsed() < PATIENCE);
            thread::sleep(ms(5));
        }
        gamepad.request_end(EndCause::EmergencyStop);
        assert_eq!(gamepad.ended(), Some(result));
        assert_eq!(gamepad.state().connection, Phase::Stopped);
    }
}

/// 比对样例文件，`UPDATE_FIXTURES=1` 时重新生成。
fn check_fixture(name: &str, actual: &Value) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/api");
    let path = folder.join(name);
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        fs::write(&path, serde_json::to_string_pretty(actual).unwrap() + "\n").unwrap();
    }
    let expected: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(*actual, expected, "{name}");
}

/// 界面在连接之前就要显示能力和提醒，用的是这里从真实连接里取出的一份。
#[test]
fn known_capabilities_match_what_each_device_reports() {
    fn report<B: Board>() -> Value {
        let rig = Rig::<B>::new();
        rig.connect(Mode::Gamepad);
        json!(rig.gamepad.state().capabilities.unwrap())
    }
    let actual = json!({"twinjoy": report::<SimLink>(), "easycon": report::<EasyLink>()});
    check_fixture("capabilities.json", &actual);
}

/// 前端测试使用的状态样例。改动接口后用 `UPDATE_FIXTURES=1` 重新生成。
#[test]
fn views_match_frontend_fixtures() {
    let rig = Rig::<SimLink>::new();
    let idle = rig.gamepad.state();
    rig.connect(Mode::Gamepad);
    let ready = rig.until("就绪", |v| v.host.as_ref().is_some_and(|h| h.left_ready));
    rig.link().inject(Injection::Unplug);
    let lost = rig.until("断线", |v| v.connection == Phase::Disconnected);
    rig.connect(Mode::Pointer);
    rig.end(EndCause::EmergencyStop);
    let stopped = rig.gamepad.state();
    let easycon = Rig::<EasyLink>::new();
    easycon.connect(Mode::Gamepad);
    let easycon_ready = easycon.gamepad.state();
    easycon.link().unplug();
    let easycon_lost = easycon.until("断线", |v| v.connection == Phase::Disconnected);
    let mut actual = json!({
        "idle": idle, "ready": ready, "lost": lost, "stopped": stopped,
        "easyconReady": easycon_ready, "easyconLost": easycon_lost,
    });
    for view in actual.as_object_mut().unwrap().values_mut() {
        view["version"] = json!(0); // 取决于推送次数
    }
    check_fixture("fixtures/gamepad.json", &actual);
}

struct Random(u64);
impl Random {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn some(&mut self, keys: [&'static str; 4]) -> Vec<&'static str> {
        let mask = self.pick(1 << keys.len());
        let chosen = (0..keys.len()).filter(|i| mask & 1 << i != 0);
        chosen.map(|i| keys[i]).collect()
    }
}
/// 每个键最晚到什么时候必须松开，独立于实现另记一份。
struct Wanted {
    keys: [&'static str; 4],
    until: [Duration; 4],
    /// 断线时按着的键最多还会留多久，空表示一直留着。
    residue: Option<Duration>,
    /// 仍由最近一次提交要求按住的键。
    held: Vec<(&'static str, Duration)>,
}
impl Wanted {
    fn new<B: Board>() -> Self {
        Self {
            keys: B::KEYS,
            until: Default::default(),
            residue: (!B::HOLDS).then_some(BOARD_EXPIRY),
            held: Vec::new(),
        }
    }
    fn accept(&mut self, now: Duration, held: Vec<(&'static str, Duration)>) {
        self.clear(now, LAG);
        for (name, end) in &held {
            let i = self.keys.iter().position(|n| n == name).unwrap();
            self.until[i] = self.until[i].max(*end + LAG);
        }
        self.held = held;
    }
    /// 突然断线：正在松开的键也可能没来得及写出，只能等开发板自己过期，或一直按着。
    fn cut_off(&mut self, now: Duration) {
        self.clear(now, LAG);
        for until in self.until.iter_mut().filter(|until| **until >= now) {
            *until = self.residue.map_or(Duration::MAX, |residue| now + residue);
        }
    }
    fn clear(&mut self, now: Duration, grace: Duration) {
        for (i, until) in self.until.iter_mut().enumerate() {
            // 已经要求松开的不再延长。
            if self.held.iter().any(|(name, _)| *name == self.keys[i]) {
                *until = (*until).min(now + grace);
            }
        }
        self.held.clear();
    }
}

/// 随机交错提交、用旧的 `epoch` 提交、停止重复、断线、急停、弹框、切换模式、主机操作、
/// 断开和退出。开发板采样到的每个按键都必须是当时仍被要求的，反过来，
/// 平静时被要求的键也必须真的按着。
fn nothing_stays_pressed_and_nothing_comes_back<B: Board>() {
    let fixed = std::env::var("GAMEPAD_SEED")
        .ok()
        .map(|s| s.parse().unwrap());
    let seeds: Vec<u64> = fixed.map_or_else(|| (1..=60).collect(), |seed| vec![seed]);
    // 各个种子互不相干，分几份同时跑。
    let part = seeds.len().div_ceil(4);
    thread::scope(|scope| {
        for part in seeds.chunks(part) {
            scope.spawn(|| part.iter().for_each(|seed| play::<B>(*seed)));
        }
    });
}
fn play<B: Board>(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let rig = Rig::<B>::new();
    let mut epoch = rig.connect(Mode::Gamepad);
    let mut wanted = Wanted::new::<B>();
    let mut checked = 0;
    let mut trace: Vec<String> = Vec::new();
    for _ in 0..40 {
        let now = rig.now();
        let connected = rig.gamepad.state().connection == Phase::Connected;
        let op = if connected { random.pick(20) } else { 99 };
        trace.push(format!("{op}@{now:?}"));
        match op {
            0..=7 => {
                let held = if op == 0 {
                    Vec::new()
                } else {
                    random.some(B::KEYS)
                };
                assert_eq!(rig.press(epoch, &held), Ok(()));
                let until = now + TTL;
                wanted.accept(now, held.iter().map(|name| (*name, until)).collect());
            }
            8..=10 => {
                let old = random.pick(epoch);
                let refused = rig.press(old, &random.some(B::KEYS));
                assert_eq!(refused, Err(Refused::Cleared(epoch)));
            }
            // 什么也不提交。
            11 | 12 => {}
            13 => {
                wanted.cut_off(now);
                rig.link().unplug();
                rig.until("断线", |v| v.connection == Phase::Disconnected);
            }
            14 => {
                wanted.clear(now, LAG);
                assert_eq!(rig.end(EndCause::EmergencyStop), Some(B::BEST));
            }
            15 => {
                wanted.clear(now, LAG);
                assert_eq!(rig.end(EndCause::Disconnect), Some(B::BEST));
            }
            16 | 17 => {
                let rest = rig.during(|| rig.gamepad.rest()).unwrap();
                wanted.clear(rig.now(), Duration::ZERO);
                for epoch in [epoch, rig.epoch()] {
                    assert_eq!(rig.press(epoch, &["a"]), Err(Refused::Unavailable));
                }
                rig.advance(ms(random.pick(200)));
                drop(rest);
            }
            18 => {
                let mode = [Mode::Gamepad, B::OTHER_MODE][random.pick(2) as usize];
                rig.during(|| rig.gamepad.set_mode(mode)).unwrap();
                wanted.clear(rig.now(), Duration::ZERO);
            }
            19 => {
                let refusal = rig.during(|| rig.gamepad.host("wake"));
                if B::HOLDS {
                    // 设备没有这项功能，直接拒绝，但同样要松开。
                    wanted.clear(now, LAG);
                    assert_eq!(refusal, Err("action_unsupported"));
                    rig.advance(LAG);
                } else {
                    wanted.clear(rig.now(), Duration::ZERO);
                    assert_eq!(refusal, Err("host_online"));
                }
            }
            _ => {
                rig.connect(Mode::Gamepad);
                wanted = Wanted::new::<B>();
                checked = 0;
            }
        }
        let before = std::mem::replace(&mut epoch, rig.epoch());
        let cleared = (16..=19).contains(&op) || op == 99;
        assert_eq!(epoch > before, cleared, "种子 {seed}\n{trace:?}");
        rig.advance(ms([0, 5, 40, 200, 700][random.pick(5) as usize]));
        let (samples, end) = (rig.link().samples(), rig.now());
        for sample in &samples[checked..] {
            for (i, name) in B::KEYS.iter().enumerate() {
                assert!(
                    !sample.keys.contains(name) || sample.at <= wanted.until[i],
                    "种子 {seed}：{name} 在 {:?} 仍按着，最晚应到 {:?}\n{trace:?}",
                    sample.at,
                    wanted.until[i]
                );
            }
        }
        checked = samples.len();
        if end > now + LAG
            && let Some(last) = samples.last()
        {
            for (name, until) in &wanted.held {
                assert!(
                    last.keys.contains(name) || *until <= end + LAG,
                    "种子 {seed}：{name} 应当按着\n{trace:?}"
                );
            }
        }
    }
    let warnings = close_warnings(rig.during(|| rig.gamepad.shut_down()));
    rig.advance(BOARD_EXPIRY);
    // 断线后会一直按着的，就是要提醒用户拔电的。
    assert!(
        rig.is_neutral() || B::HOLDS && !warnings.is_empty(),
        "种子 {seed}"
    );
}

fn views_are_pushed_in_order_and_hide_the_port<B: Board>() {
    let rig = Rig::<B>::new();
    let epoch = rig.connect(Mode::Gamepad);
    for _ in 0..5 {
        assert_eq!(rig.press(epoch, &["a"]), Ok(()));
        rig.advance(ms(50));
    }
    rig.end(EndCause::Disconnect);
    let views = rig.views.lock().unwrap();
    let mut versions: Vec<_> = views.iter().map(|view| view.version).collect();
    versions.sort_unstable();
    versions.dedup();
    assert_eq!(versions.len(), views.len(), "每次推送的版本都不同");
    assert!(views.len() < 20, "没有变化就不推送：{}", views.len());
    for view in views.iter() {
        // 端口名只用来说明是哪一块开发板没松键。
        let mut view = view.clone();
        for one in std::mem::take(&mut view.unreleased) {
            assert_eq!(one.port, "COM3");
        }
        assert!(!serde_json::to_string(&view).unwrap().contains("COM3"));
    }
}

// ---- 串口句柄释放慢（议题 93）----

/// 系统归还串口句柄慢的开发板：`close` 卡在闸上，由测试放行，不真的等几秒。
/// 句柄没有还回来之前，同一个端口再打开会被拒绝，和系统的做法一样。
mod slow {
    use super::*;
    use input_port::Frame;
    use input_port::port::{InputPort, ManualGrant, SharedOptions};
    use input_port::serial::SerialTransport;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Condvar, Mutex};

    #[derive(Clone, Default)]
    pub struct Gate(Arc<(Mutex<(bool, usize)>, Condvar)>);
    impl Gate {
        pub fn set(&self, shut: bool) {
            self.0.0.lock().unwrap().0 = shut;
            self.0.1.notify_all();
        }
        fn pass(&self) {
            let mut state = self.0.0.lock().unwrap();
            state.1 += 1;
            self.0.1.notify_all();
            drop(self.0.1.wait_while(state, |state| state.0).unwrap());
        }
        pub fn arrived(&self) -> usize {
            self.0.0.lock().unwrap().1
        }
    }
    struct Slow<T> {
        inner: T,
        bench: Bench,
        mine: bool,
    }
    impl<T: SerialTransport> SerialTransport for Slow<T> {
        fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
            self.close();
            if self.bench.held.swap(true, Ordering::SeqCst) {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            self.mine = true;
            self.bench.opens.fetch_add(1, Ordering::SeqCst);
            self.inner.open(port, baud_rate, deadline)
        }
        fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
            let result = self.inner.write_all(frame, deadline);
            let bench = &self.bench;
            let mode = |device: &input_port::sim::SimDevice| {
                matches!(device.trace().last(), Some(Observed::Mode(_)))
            };
            if bench.connected.load(Ordering::SeqCst)
                && bench.link.with_device(mode)
                && bench.unplug_on_mode.swap(false, Ordering::SeqCst)
            {
                bench.link.inject(Injection::Unplug);
            }
            result
        }
        fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
            self.inner.read(buffer, deadline)
        }
        fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
            self.inner.clear_input(deadline)
        }
        fn is_connected(&self) -> bool {
            self.inner.is_connected()
        }
        fn close(&mut self) {
            if std::mem::take(&mut self.mine) {
                self.bench.connected.store(false, Ordering::SeqCst);
                self.bench.closing.pass();
                self.inner.close();
                self.bench.held.store(false, Ordering::SeqCst);
            }
        }
    }
    /// 一块实时的模拟 TwinJoy，句柄归还由 `closing` 控制。
    #[derive(Clone)]
    pub struct Bench {
        pub link: SimLink,
        pub closing: Gate,
        /// 系统还占着句柄。
        pub held: Arc<AtomicBool>,
        /// 真正打开过几次。
        pub opens: Arc<AtomicUsize>,
        /// 为真时卡在打开端口之前。
        pub hold: Arc<AtomicBool>,
        /// 连上之后切模式的命令一写出就拔线：回应读不到，这次操作半路失败。
        pub unplug_on_mode: Arc<AtomicBool>,
        connected: Arc<AtomicBool>,
    }
    impl Bench {
        pub fn new() -> Self {
            Self {
                link: SimLink::realtime(PERIOD),
                closing: Gate::default(),
                held: Arc::default(),
                opens: Arc::default(),
                hold: Arc::default(),
                unplug_on_mode: Arc::default(),
                connected: Arc::default(),
            }
        }
        pub fn opens(&self) -> usize {
            self.opens.load(Ordering::SeqCst)
        }
        /// 开发板收到过多少条报文。
        pub fn frames(&self) -> usize {
            self.link.with_device(|device| device.trace().len())
        }
    }
    impl Backend for Bench {
        fn ports(&self) -> io::Result<Vec<String>> {
            Ok(vec!["COM3".into()])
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
            let options = SharedOptions {
                device: kind.board(),
                port: port.into(),
                automation: None,
            };
            let transport = Slow {
                inner: self.link.transport(),
                bench: self.clone(),
                mine: false,
            };
            let link = self.link.clone();
            let opened = InputPort::connect_shared_abortable_with(options, transport, link, abort);
            self.connected.store(opened.is_ok(), Ordering::SeqCst);
            opened
        }
    }
    pub fn until(gamepad: &Gamepad, what: &str, done: impl Fn(&View) -> bool) -> View {
        let started = Instant::now();
        loop {
            let view = gamepad.state();
            if done(&view) {
                return view;
            }
            assert!(started.elapsed() < PATIENCE, "没有等到：{what}，{view:?}");
            thread::sleep(ms(1));
        }
    }
}

/// 评审反例 1：上一次连接的句柄系统还没还回来，就对同一个端口再点连接，随后急停。
/// 这次尝试没有打开过串口：急停要立刻有结果，不能凭空多出一条“未确认松键”，
/// 之后句柄还回来了，也不能再去打开串口、写出任何报文。
#[test]
fn a_stop_while_the_old_handle_is_held_never_opens_the_port_later() {
    let bench = slow::Bench::new();
    let gamepad = Gamepad::new(bench.clone(), |_| {});
    let connected = |view: &View| view.connection == Phase::Connected;
    gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
        .unwrap();
    slow::until(&gamepad, "连上", connected);
    bench.closing.set(true);
    gamepad.end(false);
    assert_eq!(gamepad.ended(), Some(Release::FirmwareProcessed));
    assert_eq!(bench.closing.arrived(), 1, "句柄还在归还");
    let (opens, frames) = (bench.opens(), bench.frames());

    gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
        .unwrap();
    thread::sleep(ms(50));
    let started = Instant::now();
    gamepad.end(true);
    let ended = gamepad.ended();
    let took = started.elapsed();
    let view = gamepad.state();
    assert_ne!(ended, Some(Release::Unconfirmed), "端口没有打开过");
    assert!(view.unreleased.is_empty(), "{:?}", view.unreleased);
    assert!(took < Duration::from_secs(1), "急停等了 {took:?}");
    // 这次尝试当场就被拒绝了：端口还占着，没有去碰它。
    assert_eq!(view.connection, Phase::Disconnected);
    assert_eq!(view.error, Some("port_unavailable"));

    // 句柄还回来之后，过多久都不再碰这个端口。
    bench.closing.set(false);
    thread::sleep(ms(600));
    assert_eq!((bench.opens(), bench.frames()), (opens, frames));
    let view = gamepad.state();
    assert!(view.unreleased.is_empty(), "{:?}", view.unreleased);
}

/// 还没打开串口就急停：之后不打开串口，不写任何报文，也不多报。
#[test]
fn a_stop_before_the_port_opens_keeps_it_shut() {
    let bench = slow::Bench::new();
    let gamepad = Gamepad::new(bench.clone(), |_| {});
    bench.hold.store(true, Ordering::SeqCst);
    gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
        .unwrap();
    gamepad.end(true);
    bench.hold.store(false, Ordering::SeqCst);
    let ended = gamepad.ended();
    let view = gamepad.state();
    assert_eq!(view.connection, Phase::Stopped);
    assert_eq!((ended, view.release), (None, None));
    assert!(view.unreleased.is_empty(), "{:?}", view.unreleased);
    thread::sleep(ms(300));
    assert_eq!((bench.opens(), bench.frames()), (0, 0));
}

/// 确认退出、断开时也一样：还没打开的串口不再打开。
#[test]
fn leaving_before_the_port_opens_keeps_it_shut() {
    for quit in [true, false] {
        let bench = slow::Bench::new();
        let gamepad = Gamepad::new(bench.clone(), |_| {});
        bench.hold.store(true, Ordering::SeqCst);
        gamepad
            .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
            .unwrap();
        if quit {
            assert!(gamepad.shut_down().is_empty());
        } else {
            gamepad.end(false);
        }
        bench.hold.store(false, Ordering::SeqCst);
        let view = slow::until(&gamepad, "连接结束", |view| {
            view.connection == Phase::Disconnected
        });
        assert_eq!((view.error, view.release), (None, None));
        thread::sleep(ms(300));
        assert_eq!((bench.opens(), bench.frames()), (0, 0), "quit={quit}");
    }
}

/// 评审反例 3：连上后切模式时断线，句柄又归还得慢。报的仍是断线，不是笼统的“连接已关闭”。
#[test]
fn a_link_lost_while_connecting_keeps_its_reason_when_the_handle_is_slow() {
    let bench = slow::Bench::new();
    let gamepad = Gamepad::new(bench.clone(), |_| {});
    bench.closing.set(true);
    bench.unplug_on_mode.store(true, Ordering::SeqCst);
    gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Pointer)
        .unwrap();
    let view = slow::until(&gamepad, "连接失败", |view| {
        view.connection == Phase::Disconnected
    });
    assert_eq!(view.error, Some("link_lost"));
    bench.closing.set(false);
}
