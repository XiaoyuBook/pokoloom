//! 接线层的测试，见 `rig`。属性测试失败时用 GAMEPAD_SEED=<种子> 重放。

mod rig;

use input_port::easycon::sim::{Injection as EasyFault, SimEasyCon};
use input_port::manual::{Capabilities, ControlMode, LinkLoss, PadButton};
use input_port::port::{CloseReason, Closed, ConnectError, Outcome};
use input_port::session::{Fault, StopResult};
use input_port::sim::{Controls, Injection, Observed, PadReport, SimLink};
use pokoloom_desktop::gamepad::{
    Backend, CapabilityView, DeviceKind, EndCause, Gamepad, Mode, Phase, Rejection, Release,
    Silence, Submitted, SystemBackend, UI_SILENCE, Unreleased, View, outcome_code,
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

/// 前端测试生成的快照：先逐个按下全部按键，再推满两个摇杆并移动指针。
#[test]
fn frontend_snapshots_reach_the_board() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/api/fixtures/gamepad-snapshots.json");
    let snapshots: Vec<Value> = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    // 协议里的位，左右两侧各一组。
    let bits = [
        ("up", 0x0008, 0),
        ("down", 0x0001, 0),
        ("left", 0x0004, 0),
        ("right", 0x0002, 0),
        ("a", 0, 0x0002),
        ("b", 0, 0x0001),
        ("x", 0, 0x0008),
        ("y", 0, 0x0004),
        ("l", 0x0010, 0),
        ("r", 0, 0x0010),
        ("zl", 0x0020, 0),
        ("zr", 0, 0x0020),
        ("minus", 0x0040, 0),
        ("plus", 0, 0x0040),
        ("home", 0, 0x0100),
        ("capture", 0x0100, 0),
        ("c", 0, 0x1000),
        ("ls", 0x0080, 0),
        ("rs", 0, 0x0080),
        ("leftSl", 0x8000, 0),
        ("leftSr", 0x4000, 0),
        ("rightSl", 0, 0x8000),
        ("rightSr", 0, 0x4000),
    ];
    let rig = Rig::<SimLink>::new();
    let page = rig.connect(Mode::Pointer);
    let mut pressed = BTreeSet::new();
    for mut snapshot in snapshots {
        snapshot["generation"] = json!(page.generation);
        snapshot["attachment"] = json!(page.attachment);
        assert_eq!(rig.gamepad.submit(snapshot.clone()), Submitted::Accepted);
        rig.advance(ms(100));
        let names = snapshot["buttons"].as_array().unwrap().iter();
        let locks = snapshot["locks"].as_array().unwrap().iter();
        let names: Vec<_> = names.chain(locks.map(|lock| &lock["button"])).collect();
        let mut keys = [0; 2];
        for (name, left, right) in bits {
            if names.iter().any(|n| **n == name) {
                keys[0] |= left;
                keys[1] |= right;
                pressed.insert(name);
            }
        }
        let units = |side: &str| {
            let axis = |axis: &str| {
                (snapshot["sticks"][side][axis].as_f64().unwrap() * 1500.0).round() as i16
            };
            (axis("x"), axis("y"))
        };
        let sticks = [units("left"), units("right")];
        assert_eq!(rig.pad(), PadReport { keys, sticks }, "{snapshot}");
        let total = &snapshot["pointer"];
        let total = (total["x"].as_i64().unwrap(), total["y"].as_i64().unwrap());
        assert_eq!(rig.travelled(), total);
    }
    assert_eq!(pressed.len(), bits.len(), "样例须覆盖全部按键");
}

on_each_board! {
    takeover_is_atomic_with_concurrent_submissions
    snapshots_never_cross_connections
    malformed_input_releases_everything
    modal_dialogs_open_only_after_a_confirmed_release
    a_stuck_operation_blocks_neither_submissions_nor_the_stop
    a_refused_operation_releases_too
    stopping_while_connecting_cancels_it
    failures_are_reported_and_allow_another_try
    locks_follow_whether_the_page_is_still_there
    shutting_down_releases_first
    an_unconfirmed_release_is_remembered_until_the_next_connection
    nothing_stays_pressed_and_nothing_comes_back
    views_are_pushed_in_order_and_hide_the_port
    sticks_are_accepted_as_they_are_and_never_flood_the_page
    a_stop_during_the_handshake_is_reported
    a_dialog_may_open_while_disconnecting
    each_board_is_remembered_until_it_returns
    a_page_that_died_while_hidden_is_noticed_when_shown
    focus_alone_never_renews_locks
}

#[test]
fn a_reloaded_page_continues_and_the_old_one_is_out() {
    let rig = Rig::<SimLink>::new();
    let mut old = rig.connect(Mode::Pointer);
    old.pointer = (5000, -40);
    let id = old.lock();
    let sent = old.snapshot(&["a"], &[(id, "zl", 60_000)]);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (5000, -40));
    assert_eq!(rig.pad().keys, [0x20, 2]);

    // 页面开始重新载入时就松开，不等新界面。
    rig.gamepad.detach();
    let late = old.snapshot(&["b"], &[(id, "zl", 60_000)]);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::Detached);
    rig.advance(LAG);
    assert!(rig.is_neutral());

    let mut new = rig.page();
    let late = old.snapshot(&["b"], &[]);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::Detached);
    let neutral = new.snapshot(&[], &[]);
    assert_eq!(rig.gamepad.submit(neutral), Submitted::Accepted);
    let id = new.lock();
    new.pointer.0 += 7;
    let sent = new.snapshot(&[], &[(id, "a", 60_000)]);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.advance(ms(300));
    assert_eq!(rig.travelled(), (5007, -40), "指针不倒退");
    assert_eq!(rig.pad().keys, [0, 2], "新锁定有效");
    let view = rig.until("锁定生效", |view| !view.locks.is_empty());
    assert_eq!(view.locks, [id]);
}

fn takeover_is_atomic_with_concurrent_submissions<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    for _ in 0..100 {
        let taken = AtomicBool::new(false);
        let ready = Barrier::new(2);
        let next = thread::scope(|scope| {
            let old = scope.spawn(|| {
                ready.wait();
                loop {
                    let after = taken.load(Ordering::SeqCst);
                    let sent = page.snapshot(&["a"], &[]);
                    let result = rig.gamepad.submit(sent);
                    if after {
                        assert_eq!(refused(result), Rejection::Detached);
                        return;
                    }
                }
            });
            ready.wait();
            let next = rig.gamepad.attach();
            taken.store(true, Ordering::SeqCst);
            old.join().unwrap();
            next
        });
        // 显式 clear_input() 不消耗序号，且接管之后没有任何旧快照改变续接点。
        let from = next.attachment.unwrap();
        let again = rig.gamepad.attach().attachment.unwrap();
        assert_eq!(
            again.seq, from.seq,
            "显式清键不消耗序号，且旧快照未改变续接点"
        );
        rig.advance(LAG);
        assert!(rig.is_neutral());
        page = rig.page();
    }
}

/// P1/A2：显式 `clear_input()` 清空全部输入但不消耗序号，也不篡改 `resume_point()`。
#[test]
fn clear_input_releases_without_consuming_sequence() {
    let rig = Rig::<SimLink>::new();
    let mut page = rig.connect(Mode::Pointer);
    let id = page.lock();
    page.pointer = (120, -30);
    let sent = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.advance(LAG);
    assert_eq!(rig.pad().keys, [0x20, 2]);
    let before = rig.gamepad.attach().attachment.unwrap();
    assert_eq!(before.seq, page.seq);
    assert_eq!((before.pointer.x, before.pointer.y), (120, -30));
    rig.gamepad.detach();
    let after = rig.gamepad.attach().attachment.unwrap();
    assert_eq!(after.seq, before.seq);
    assert_eq!(after.lock_id, before.lock_id);
    assert_eq!(after.pointer, before.pointer);
    rig.advance(LAG);
    assert!(rig.is_neutral());
}

fn snapshots_never_cross_connections<B: Board>() {
    let rig = Rig::<B>::new();
    let mut old = rig.connect(Mode::Gamepad);
    assert_eq!(rig.end(EndCause::Disconnect), Some(B::BEST));
    let late = old.snapshot(&["a"], &[]);
    let refusal = refused(rig.gamepad.submit(late.clone()));
    assert_eq!(refusal, Rejection::NotConnected);
    let new = rig.connect(Mode::Gamepad);
    assert_eq!(new.generation, old.generation + 1);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::NotConnected);
    // 只改代数也不行。
    old.generation = new.generation;
    let late = old.snapshot(&["a"], &[]);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::Detached);
    rig.advance(LAG);
    assert!(rig.is_neutral());
}

fn malformed_input_releases_everything<B: Board>() {
    let break_it: [fn(&mut Value); 11] = [
        |s| s["sticks"]["left"]["x"] = Value::Null, // JSON 里的 NaN
        |s| s["sticks"]["left"]["x"] = json!(1.01),
        |s| s["buttons"] = json!(["gl"]),
        |s| s["locks"][0]["button"] = json!("gr"),
        |s| s["pointer"]["x"] = json!(1),
        |s| s["seq"] = json!(-1),
        |s| s["extra"] = json!(0),
        |s| s["pointer"]["extra"] = json!(0),
        |s| s["hidden"] = Value::Null,
        // 都是合法的名称，只是太多。
        |s| s["buttons"] = json!(vec!["a"; 24]),
        |s| s["locks"] = json!(vec![s["locks"][0].clone(); 24]),
    ];
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    for edit in break_it {
        let id = page.lock();
        let held = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
        assert_eq!(rig.gamepad.submit(held), Submitted::Accepted);
        rig.advance(LAG);
        assert_eq!(rig.keys(), ["a", "zl"]);
        let mut bad = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
        edit(&mut bad);
        assert_eq!(refused(rig.gamepad.submit(bad)), Rejection::Invalid);
        rig.advance(LAG);
        assert!(rig.is_neutral());
        page = rig.page();
    }
}

fn modal_dialogs_open_only_after_a_confirmed_release<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let held = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
    rig.gamepad.submit(held);
    rig.advance(LAG);
    assert!(!rig.is_neutral());

    let rest = rig.during(|| rig.gamepad.rest()).unwrap();
    assert!(rig.link().is_centered(), "返回之前开发板已处理归中");
    assert!(rig.gamepad.state().operating);
    let during = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
    assert_eq!(refused(rig.gamepad.submit(during)), Rejection::Operating);
    assert!(rig.gamepad.attach().attachment.is_none());
    rig.advance(ms(300));
    assert!(rig.is_neutral());

    let epoch = rig.gamepad.state().epoch;
    drop(rest);
    let view = rig.gamepad.state();
    assert!(!view.operating && view.epoch > epoch);
    // 对话框弹出前发出的快照，关闭后才到也不生效。
    let late = page.snapshot(&["a"], &[(id, "zl", 60_000)]);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::Detached);
    let mut page = rig.page();
    let sent = page.snapshot(&["home"], &[]);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["home"]);

    // 对话框开关之间界面没有接管过，旧标识同样作废。
    drop(rig.during(|| rig.gamepad.rest()).unwrap());
    let late = page.snapshot(&["home"], &[]);
    assert_eq!(refused(rig.gamepad.submit(late)), Rejection::Detached);
    rig.advance(ms(300));
    assert!(rig.is_neutral());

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
    let mut page = rig.connect(Mode::Gamepad);
    let sent = page.snapshot(&["a"], &[]);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.advance(LAG);

    let hold = rig.during(|| rig.gamepad.acquire_modal_hold()).unwrap();
    assert!(rig.gamepad.state().operating);
    assert!(rig.gamepad.attach().attachment.is_none());
    let blocked = page.snapshot(&["b"], &[]);
    assert_eq!(refused(rig.gamepad.submit(blocked)), Rejection::Operating);

    let epoch = rig.gamepad.state().epoch;
    rig.gamepad.release_modal_hold(hold);
    let view = rig.gamepad.state();
    assert!(!view.operating && view.epoch > epoch);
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
    let mut page = rig.connect(Mode::Gamepad);
    assert_eq!(
        rig.gamepad.submit(page.snapshot(&["a"], &[])),
        Submitted::Accepted
    );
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
    assert!(
        rig.gamepad.attach().attachment.is_some(),
        "新页面应可立即接管"
    );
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
    assert!(rig.gamepad.attach().attachment.is_some());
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
fn a_stuck_operation_blocks_neither_submissions_nor_the_stop<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    rig.link().block(ms(60_000));
    thread::scope(|scope| {
        // 时间不前进，这次写入一直不返回。
        let stuck = scope.spawn(|| rig.gamepad.set_mode(B::OTHER_MODE));
        while !rig.gamepad.state().operating {
            thread::sleep(ms(1));
        }
        let start = Instant::now();
        let sent = page.snapshot(&["a"], &[]);
        assert_eq!(refused(rig.gamepad.submit(sent)), Rejection::Operating);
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

/// 设备不支持的操作不经过驱动，但界面已经当作松开，锁定不能还按着。
fn a_refused_operation_releases_too<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let held = page.snapshot(&["a"], &[(id, "zl", 600_000)]);
    assert_eq!(rig.gamepad.submit(held), Submitted::Accepted);
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a", "zl"]);
    assert!(rig.during(|| rig.gamepad.host("wake")).is_err());
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert_eq!(rig.gamepad.state().connection, Phase::Connected);
}

/// 摇杆在设备上只有有限的级数，取整由驱动负责：界面怎么推都接受，回中就是回中，
/// 细微移动不会引起状态推送。
fn sticks_are_accepted_as_they_are_and_never_flood_the_page<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    rig.advance(ms(1500));
    let before = rig.gamepad.state();
    let pushed = rig.views.lock().unwrap().len();
    let mut tilted = false;
    for x in -100..=100 {
        let mut sent = page.snapshot(&[], &[]);
        sent["sticks"]["left"]["x"] = json!(f64::from(x) / 100.0);
        sent["sticks"]["right"]["y"] = json!(f64::from(x) / 1000.0);
        assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
        rig.advance(LAG);
        assert_eq!(rig.is_neutral(), x == 0, "{x}");
        tilted |= !rig.is_neutral();
    }
    assert!(tilted);
    assert_eq!(rig.gamepad.state(), before);
    assert_eq!(rig.views.lock().unwrap().len(), pushed);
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
        assert!(rig.gamepad.attach().attachment.is_none());
    }
}

fn failures_are_reported_and_allow_another_try<B: Board>() {
    let rig = Rig::<B>::new();
    for (kind, code) in [
        (io::ErrorKind::NotConnected, "port_unavailable"),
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
        let opened = SystemBackend::open_among(kind, port, listed);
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
            let unlisted = SystemBackend.open(kind, "../not-a-port");
            let refused = Err(ConnectError::Open(io::ErrorKind::NotFound));
            assert_eq!(unlisted.map(drop), refused);
        }
    }
}

/// 界面崩溃后没有人续期：未锁定的按键很快松开，锁定也不会留到自己的时限。
/// 隐藏的界面发得慢，多等一会儿。还在发送的界面不受影响。
fn locks_follow_whether_the_page_is_still_there<B: Board>() {
    assert_eq!(UI_SILENCE.visible, Duration::from_secs(3));
    // 隐藏时浏览器每分钟才放行一次定时器。
    assert_eq!(UI_SILENCE.hidden, Duration::from_secs(90));
    let limits = Silence {
        visible: ms(800),
        hidden: ms(2500),
    };
    // 时限按真实时间计算。测试自己被打断过就不能作数，返回空。
    let round = |hidden: bool| {
        let rig = Rig::<B>::with_silence(limits);
        let mut page = rig.connect(Mode::Gamepad);
        let id = page.lock();
        let mut smooth = true;
        let mut before = Instant::now();
        let mut step = |rig: &Rig<B>| {
            rig.step();
            smooth &= before.elapsed() < ms(400);
            before = Instant::now();
            smooth
        };
        let send = |page: &mut Page, hidden: bool| {
            let mut sent = page.snapshot(&["a"], &[(id, "zl", 600_000)]);
            sent["hidden"] = json!(hidden);
            assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
        };
        // 一直有消息，超过任何一个时限都不松开。
        let start = Instant::now();
        while start.elapsed() < limits.hidden + ms(600) {
            send(&mut page, !hidden);
            if !step(&rig) {
                return None;
            }
        }
        rig.advance(LAG);
        let keys = rig.keys();
        send(&mut page, hidden);
        let last = Instant::now();
        while !(rig.gamepad.state().locks.is_empty() && rig.is_neutral()) {
            assert!(last.elapsed() < PATIENCE, "锁定一直没有松开");
            if !step(&rig) {
                return None;
            }
        }
        assert_eq!(keys, ["a", "zl"], "还在发送就松开了");
        assert_eq!(rig.gamepad.state().connection, Phase::Connected);
        Some(last.elapsed())
    };
    for (hidden, limit) in [(false, limits.visible), (true, limits.hidden)] {
        let waited = (0..8).find_map(|_| round(hidden));
        let waited = waited.expect("机器太忙，八次都没能按时推进，换个时候再跑");
        assert!(waited >= limit, "{hidden}：{waited:?}");
        assert!(waited < limit + ms(1500), "{hidden}：{waited:?}");
    }
}

#[test]
fn losing_the_console_ends_locks_visibly() {
    let rig = Rig::<SimLink>::new();
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let sent = page.snapshot(&[], &[(id, "zl", 600_000)]);
    rig.gamepad.submit(sent);
    rig.until("锁定生效", |view| view.locks == [id]);
    rig.link().inject(Injection::LoseLeft);
    let view = rig.until("锁定消失", |view| view.locks.is_empty());
    assert_eq!(view.connection, Phase::Connected);
    assert!(!view.host.unwrap().left_ready);
}

/// 最小反例：按着对侧按键时任一侧断开、或掉线后快速重连，界面还没得知就照常续发，键不能重新按下。
#[test]
fn a_side_leaving_or_returning_invalidates_what_the_page_holds() {
    let cases = [
        (Injection::LoseLeft, "a", "zr", (false, true)),
        (Injection::LoseRight, "up", "zl", (true, false)),
    ];
    for (fault, momentary, locked_btn, expected_sides) in cases {
        let rig = Rig::<SimLink>::new();
        let mut page = rig.connect(Mode::Gamepad);
        let id = page.lock();
        let sent = page.snapshot(&[momentary], &[(id, locked_btn, 600_000)]);
        assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
        rig.advance(LAG);
        assert!(!rig.is_neutral());

        let sides = |view: &View| {
            let host = view.host.as_ref().unwrap();
            (host.left_ready, host.right_ready)
        };
        let mut before = rig.gamepad.state();
        rig.link().inject(fault);
        let start = Instant::now();
        loop {
            // 只续发，不看状态：先发现通断的也可能是提交本身。
            rig.step();
            let again = page.snapshot(&[momentary], &[(id, locked_btn, 600_000)]);
            match rig.gamepad.submit(again) {
                Submitted::Accepted => assert!(start.elapsed() < PATIENCE, "一直接受旧输入"),
                other => break assert_eq!(refused(other), Rejection::Detached),
            }
        }
        let lost = rig.gamepad.state();
        assert_eq!(sides(&lost), expected_sides);
        assert!(lost.epoch > before.epoch && lost.locks.is_empty());
        // 少一侧时模拟主机不采样，改为核对开发板最后收到的报文。
        rig.advance(ms(300));
        let last = rig.link().with_device(|d| {
            let frames = d.trace().iter().rev();
            let mut frames =
                frames.filter(|seen| matches!(seen, Observed::Pad(_) | Observed::Dual(_)));
            frames.next().cloned()
        });
        assert_eq!(last, Some(Observed::Dual(Controls::default())));

        // 掉线后不轮询中间态直接重连主机，延迟到达的旧快照仍须被拒绝且不重按。
        let delayed_old = page.snapshot(&[momentary], &[(id, locked_btn, 600_000)]);
        rig.during(|| rig.gamepad.host("connect")).unwrap();
        assert_eq!(
            refused(rig.gamepad.submit(delayed_old)),
            Rejection::Detached
        );
        before = rig.gamepad.state();
        if sides(&before) != (true, true) {
            page = rig.page();
            let back = rig.until("两侧重新连上", |view| sides(view) == (true, true));
            assert!(back.epoch > before.epoch);
            let old = page.snapshot(&[momentary], &[]);
            assert_eq!(refused(rig.gamepad.submit(old)), Rejection::Detached);
        }
        rig.advance(ms(300));
        assert!(rig.is_neutral());
        page = rig.page();
        let sent = page.snapshot(&["a"], &[]);
        assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
        rig.advance(LAG);
        assert_eq!(rig.pad().keys, [0, 2]);
    }
}

/// 指针拖动后通过重新接管作废旧在途包：旧凭据位移被拒绝，新凭据中立快照不会引起光标回跳。
#[test]
fn reattach_invalidates_in_flight_pointer_and_prevents_backjump() {
    let rig = Rig::<SimLink>::new();
    let mut old = rig.connect(Mode::Pointer);
    old.pointer = (100, 0);
    assert_eq!(
        rig.gamepad.submit(old.snapshot(&[], &[])),
        Submitted::Accepted
    );
    rig.advance(ms(100));
    assert_eq!(rig.travelled(), (100, 0));

    // 旧凭据发出的在途包先于 reattach 到达：一份已写出到 200，一份仍排队到 250；再备一份迟到的旧包 (300)。
    old.pointer = (200, 0);
    assert_eq!(
        rig.gamepad.submit(old.snapshot(&[], &[])),
        Submitted::Accepted
    );
    rig.advance(ms(100));
    assert_eq!(rig.travelled(), (200, 0));
    old.pointer = (250, 0);
    assert_eq!(
        rig.gamepad.submit(old.snapshot(&[], &[])),
        Submitted::Accepted
    );
    old.pointer = (300, 0);
    let late_old = old.snapshot(&[], &[]);

    // 恢复时重新接管：拿到精确续接点 (250, 0)，清掉未写出的积压位移并作废旧凭据。
    let mut fresh = rig.page();
    assert_eq!(fresh.pointer, (250, 0));
    assert_eq!(refused(rig.gamepad.submit(late_old)), Rejection::Detached);
    assert_eq!(
        rig.gamepad.submit(fresh.snapshot(&[], &[])),
        Submitted::Accepted
    );
    rig.advance(ms(200));
    assert_eq!(rig.travelled(), (200, 0));
}

fn shutting_down_releases_first<B: Board>() {
    let rig = Rig::<B>::new();
    assert_eq!(rig.gamepad.shut_down(), []);
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let sent = page.snapshot(&["a"], &[(id, "zl", 600_000)]);
    rig.gamepad.submit(sent);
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
        let mut page = rig.connect(Mode::Gamepad);
        assert_eq!(rig.gamepad.state().release, None);
        rig.gamepad.submit(page.snapshot(&["a"], &[]));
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

/// 界面从不发送相反的方向，但驱动拒绝时要说得准，也要真的松开。
#[test]
fn opposite_directions_are_refused_where_the_board_cannot_hold_them() {
    fn submit<B: Board>() -> (Submitted, bool) {
        let rig = Rig::<B>::new();
        let mut page = rig.connect(Mode::Gamepad);
        rig.gamepad.submit(page.snapshot(&["a"], &[]));
        rig.advance(LAG);
        let result = rig.gamepad.submit(page.snapshot(&["up", "down"], &[]));
        rig.advance(LAG);
        (result, rig.is_neutral())
    }
    assert_eq!(submit::<SimLink>(), (Submitted::Accepted, false));
    let (result, released) = submit::<EasyLink>();
    assert_eq!(refused(result), Rejection::OppositeDirections);
    assert!(released);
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
        let mut page = rig.page();
        rig.gamepad.submit(page.snapshot(&["a"], &[]));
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
        let mut page = rig.connect(Mode::Gamepad);
        rig.gamepad.submit(page.snapshot(&["a"], &[]));
        rig.advance(LAG);
        rig.gamepad.request_end(EndCause::Disconnect);
        let rested = rig.during(|| rig.gamepad.rest().map(drop));
        assert_eq!(rested, Ok(()));
        assert!(rig.is_neutral());
    }
}

/// 能回报的设备这次没有回报，只确认指令已写出，就不能放行。
#[test]
fn a_dialog_stays_closed_when_a_board_that_reports_did_not() {
    let rig = Rig::<SimLink>::new();
    let mut page = rig.connect(Mode::Gamepad);
    rig.gamepad.submit(page.snapshot(&["a"], &[]));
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

/// 隐藏期间界面崩溃：窗口回到前台后按短时限松开锁定，但先给还活着的界面留出时间。
fn a_page_that_died_while_hidden_is_noticed_when_shown<B: Board>() {
    let visible = ms(1500);
    let rig = Rig::<B>::with_silence(Silence {
        visible,
        hidden: Duration::from_secs(3600),
    });
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let mut sent = page.snapshot(&[], &[(id, "zl", 600_000)]);
    sent["hidden"] = json!(true);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.until("锁定", |v| !v.locks.is_empty());
    // 隐藏得比短时限久。
    let start = Instant::now();
    while start.elapsed() < visible + ms(700) {
        rig.step();
    }
    assert!(!rig.gamepad.state().locks.is_empty());
    let shown = Instant::now();
    rig.gamepad.shown();
    rig.until("松开", |v| v.locks.is_empty());
    assert!(shown.elapsed() >= visible, "{:?}", shown.elapsed());
}

/// 反复获得焦点不能给锁定续期，界面崩溃后照样松开。
fn focus_alone_never_renews_locks<B: Board>() {
    let rig = Rig::<B>::with_silence(Silence {
        visible: ms(1500),
        hidden: Duration::from_secs(3600),
    });
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let mut sent = page.snapshot(&[], &[(id, "zl", 600_000)]);
    sent["hidden"] = json!(true);
    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
    rig.until("锁定", |v| !v.locks.is_empty());
    rig.until("松开", |v| {
        rig.gamepad.shown();
        v.locks.is_empty()
    });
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
        let attached = gamepad.attach();
        assert_eq!(attached.state.device, Some(kind));
        let mut page = Page::new(attached.state.generation, attached.attachment.unwrap());
        let sent = page.snapshot(&["a"], &[]);
        assert_eq!(gamepad.submit(sent), Submitted::Accepted);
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
    /// 仍由最近一份快照要求按住的键。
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

/// 随机交错提交、重放旧快照、切页（只松开未锁定的）、重载、断线、急停、弹框、切换模式、
/// 主机操作、断开和退出。开发板采样到的每个按键都必须是当时仍被要求的，反过来，
/// 平静时被要求的键也必须真的按着。
fn nothing_stays_pressed_and_nothing_comes_back<B: Board>() {
    let fixed = std::env::var("GAMEPAD_SEED")
        .ok()
        .map(|s| s.parse().unwrap());
    let seeds: Vec<u64> = fixed.map_or_else(|| (1..=60).collect(), |seed| vec![seed]);
    for seed in seeds {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let rig = Rig::<B>::new();
        let mut page = rig.connect(Mode::Gamepad);
        let mut wanted = Wanted::new::<B>();
        let mut locks: Vec<(u64, &'static str, Duration)> = Vec::new();
        let mut late: Vec<Value> = Vec::new();
        let mut checked = 0;
        let mut trace: Vec<String> = Vec::new();
        for _ in 0..40 {
            let now = rig.now();
            let connected = rig.gamepad.state().connection == Phase::Connected;
            let op = if connected { random.pick(20) } else { 99 };
            trace.push(format!("{op}@{now:?}"));
            let mut lost_control = true;
            match op {
                0..=7 => {
                    lost_control = false;
                    let buttons = if op == 0 {
                        Vec::new()
                    } else {
                        random.some(B::KEYS)
                    };
                    locks.retain(|(_, _, end)| *end > now + ms(1));
                    if random.pick(4) == 0 {
                        locks.clear();
                    }
                    if random.pick(3) == 0 {
                        let name = B::KEYS[random.pick(4) as usize];
                        locks.retain(|(_, other, _)| *other != name);
                        locks.push((page.lock(), name, now + ms(random.pick(3000) + 50)));
                    }
                    let listed: Vec<_> = locks
                        .iter()
                        .map(|(id, name, end)| (*id, *name, (*end - now).as_millis() as u64))
                        .collect();
                    let sent = page.snapshot(&buttons, &listed);
                    late.push(sent.clone());
                    assert_eq!(rig.gamepad.submit(sent), Submitted::Accepted);
                    let mut held: Vec<_> = buttons.iter().map(|b| (*b, now + TTL)).collect();
                    held.extend(locks.iter().map(|(_, name, end)| (*name, *end)));
                    wanted.accept(now, held);
                }
                8..=10 => {
                    lost_control = false;
                    if !late.is_empty() {
                        let old = late[random.pick(late.len() as u64) as usize].clone();
                        refused(rig.gamepad.submit(old));
                    }
                }
                11 | 12 => {
                    if op == 11 {
                        rig.gamepad.detach();
                    }
                    wanted.clear(now, LAG);
                    page = rig.page();
                }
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
                    let sent = page.snapshot(&["a"], &[]);
                    late.push(sent.clone());
                    assert_eq!(refused(rig.gamepad.submit(sent)), Rejection::Operating);
                    rig.advance(ms(random.pick(200)));
                    drop(rest);
                    page = rig.page();
                }
                18 => {
                    let mode = [Mode::Gamepad, B::OTHER_MODE][random.pick(2) as usize];
                    rig.during(|| rig.gamepad.set_mode(mode)).unwrap();
                    wanted.clear(rig.now(), Duration::ZERO);
                    page = rig.page();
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
                    page = rig.page();
                }
                _ => {
                    page = rig.connect(Mode::Gamepad);
                    wanted = Wanted::new::<B>();
                    checked = 0;
                }
            }
            if lost_control {
                locks.clear();
            }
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
}

fn views_are_pushed_in_order_and_hide_the_port<B: Board>() {
    let rig = Rig::<B>::new();
    let mut page = rig.connect(Mode::Gamepad);
    for _ in 0..5 {
        let sent = page.snapshot(&["a"], &[]);
        rig.gamepad.submit(sent);
        rig.advance(ms(50));
    }
    rig.end(EndCause::Disconnect);
    let views = rig.views.lock().unwrap();
    let mut versions: Vec<_> = views.iter().map(|view| view.version).collect();
    versions.sort_unstable();
    versions.dedup();
    assert_eq!(versions.len(), views.len(), "每次推送的版本都不同");
    assert!(views.len() < 20, "按键变化不必逐次推送：{}", views.len());
    for view in views.iter() {
        // 端口名只用来说明是哪一块开发板没松键。
        let mut view = view.clone();
        for one in std::mem::take(&mut view.unreleased) {
            assert_eq!(one.port, "COM3");
        }
        assert!(!serde_json::to_string(&view).unwrap().contains("COM3"));
    }
}
