//! 伊机控模拟板上走真实的正常形态施工路径。
use super::*;
use crate::rig::offline::easycon::{pushes, pushing, view, with_site};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 转身：半推左摇杆 120 毫秒，再看画面变化。四个方向在伊机控上都要转得成，
/// 板子收到的正好是一次推杆。反例：未量化比较时推右、推远会停机。
#[test]
fn easycon_turns_every_way() {
    let turned = Arc::new(AtomicBool::new(false));
    let seen = turned.clone();
    with_site(
        move |link| {
            if pushing(link) {
                seen.store(true, Ordering::Release);
            }
            view(seen.load(Ordering::Acquire))
        },
        |site, link| {
            let mut failed = vec![];
            for (n, dir) in Dir::ALL.into_iter().enumerate() {
                turned.store(false, Ordering::Release);
                site.pad.hold(PadState::default(), 300).unwrap();
                let before = site.eye.now().unwrap().1.thumb();
                match site.turn(dir, before) {
                    Ok(_) => {
                        assert_eq!(site.facing, Some(dir));
                        assert_eq!(pushes(link), n + 1, "{dir:?}");
                    }
                    Err(e) => failed.push(format!("{dir:?}：{e}")),
                }
                if site.pad.check().is_err() {
                    break;
                }
            }
            assert!(failed.is_empty(), "{failed:#?}");
        },
    );
}

/// 伊机控上的手柄动作同样让前态变旧：累计超过 300 毫秒不重采帧就不许发键，重采后恢复。
/// 用半推摇杆来走，它在板子上是 503，要按板子表达得出的位置比较成立才算走完、才计时。
/// 反例：伊机控走完动作不计时的实现，301 毫秒后仍放行。
#[test]
fn easycon_actions_age_the_frame() {
    with_site(
        |_| view(false),
        |site, link| {
            let stale = |site: &Site| match site.pre_press_guard(false) {
                Ok(()) => false,
                Err(e) => {
                    assert!(e.contains("前态过期"), "{e}");
                    true
                }
            };
            site.eye.now().unwrap();
            assert!(!stale(site));
            site.pad.hold(left(500, 0), 150).unwrap();
            site.pad.hold(left(0, -500), 150).unwrap();
            assert!(!stale(site), "累计 300 毫秒仍在界内");
            site.pad.hold(PadState::default(), 1).unwrap();
            assert!(stale(site), "累计 301 毫秒未重采");
            site.eye.now().unwrap();
            assert!(!stale(site), "重采后恢复");
            // 一段脚本里的各段都算，按键与推杆一样。
            let zl = press(PadButton::Zl);
            let push = PadState {
                left: left(500, 0).left,
                ..zl
            };
            site.pad.play(&[(zl, 100), (push, 101), (zl, 100)]).unwrap();
            assert!(stale(site), "多段脚本共 301 毫秒未重采");
            site.eye.now().unwrap();
            assert!(!stale(site));
            assert_eq!(pushes(link), 3);
        },
    );
}
