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
