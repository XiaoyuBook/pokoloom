//! 连续施工账本：领先画面的块数有上限，对不上立即报错。

use auto_build::{
    ledger::{LEAD, Ledger, Verdict, may_lead, stepped},
    plan::{Cell, Dir, Step},
};

const STILL: (i32, i32) = (0, 0);

fn started(stock: u32) -> Ledger {
    let mut ledger = Ledger::new(stock);
    ledger.send().unwrap();
    ledger
}

#[test]
fn a_steady_run_confirms_every_block() {
    let mut l = started(50);
    for n in 1..=20 {
        assert_eq!(l.see(Some(50 - n + 1), |_| false), Ok(Verdict::Wait));
        assert_eq!(l.see(None, |_| false), Ok(Verdict::Wait));
        assert_eq!(l.see(Some(50 - n), |_| true), Ok(Verdict::Go));
        assert_eq!((l.confirmed(), l.stock()), (n as usize, 50 - n));
        l.send().unwrap();
    }
}

#[test]
fn never_more_than_the_agreed_lead_is_sent_unseen() {
    let mut l = started(50);
    for _ in 1..LEAD {
        l.send().unwrap();
    }
    assert!(l.send().is_err());
}

/// 反例：角色没走动却继续放，会叠到上一层；数量照样逐块减少，只看数量发现不了。
#[test]
fn counting_down_without_walking_stops_the_run() {
    let mut l = started(50);
    l.see(Some(49), |_| false).unwrap();
    l.send().unwrap();
    // 刚离开拐角时镜头可能还没跟上，容许一次。
    l.see(Some(48), |_| false).unwrap();
    assert_eq!(l.confirmed(), 1);
    l.send().unwrap();
    assert!(l.see(Some(47), |_| false).is_err());
}

#[test]
fn a_late_shift_settles_the_doubt() {
    let mut l = started(50);
    l.see(Some(49), |_| false).unwrap();
    l.send().unwrap();
    l.see(Some(48), |_| false).unwrap();
    l.send().unwrap();
    l.see(Some(47), |_| true).unwrap();
    assert_eq!(l.confirmed(), 3);
}

#[test]
fn unexpected_counts_stop_the_run() {
    assert!(started(50).see(Some(48), |_| false).is_err());
    assert!(started(50).see(Some(51), |_| false).is_err());
    let mut l = started(50);
    l.see(Some(49), |_| false).unwrap();
    // 没有再发送，数量却又减了。
    assert!(l.see(Some(48), |_| true).is_err());
}

#[test]
fn the_last_block_in_hand_is_kept() {
    assert!(Ledger::new(1).send().is_err());
    let mut l = started(2);
    assert!(l.send().is_err());
}

#[test]
fn walking_moves_the_background_the_other_way() {
    for (dir, shift) in [
        (Dir::Right, (-18, 0)),
        (Dir::Left, (16, -2)),
        (Dir::Away, (2, 12)),
        (Dir::Toward, (-3, -10)),
    ] {
        assert!(stepped(dir, shift), "{dir:?}");
        assert!(!stepped(dir, (-shift.0, -shift.1)), "{dir:?} 走反");
        assert!(!stepped(dir, STILL), "{dir:?} 没动");
    }
}

/// 反例：转向后的第一格镜头不跟，背景不动，先敲就没有依据核对是否走到。
#[test]
fn crushing_leads_only_where_the_ground_is_known_to_move() {
    let hit = Step::BreakFront(Cell { x: 0, y: 0, z: 0 });
    let away = Step::Move(Dir::Away);
    let steps = [
        Step::Turn(Dir::Away),
        away,
        hit,
        away,
        hit,
        Step::Move(Dir::Left),
        hit,
        Step::Move(Dir::Left),
        Step::Move(Dir::Left),
        hit,
        away,
    ];
    let led: Vec<_> = (0..=steps.len()).filter(|&i| may_lead(&steps, i)).collect();
    assert_eq!(led, [3]);
}
