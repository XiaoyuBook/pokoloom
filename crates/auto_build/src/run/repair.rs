use super::*;
use crate::{
    rig::offline::{actions, with_site},
    target::tests::{Canvas, base, bytes, flight_memory, power, scene},
};
use std::sync::Arc;
fn landscape(dx: i32, dy: i32) -> Canvas {
    let mut c = base(13, 1);
    for i in 0..60 {
        c.fill(
            (300 + i * 211 % 1300 + dx) as u32,
            (100 + i * 97 % 530 + dy) as u32,
            60,
            40,
            [(40 + i * 37 % 150) as u8; 3],
        );
    }
    c
}
#[test]
fn repair_walk() {
    for (x, y, ok) in [(-16, 0, false), (-16, 160, false), (-200, 0, true)] {
        let before = landscape(0, 0).shot().thumb();
        let shot = landscape(x, y).shot();
        assert_eq!(shot.thumb().shift(&before), Some((x / 8, y / 8)));
        let data = Arc::new(shot.image().bytes().to_vec());
        with_site(
            move |_| data.clone(),
            |site, board, _| {
                assert_eq!(site.walked(Dir::Right, &before).is_ok(), ok, "{x} {y}");
                assert!(actions(board).is_empty());
            },
        );
    }
}
#[test]
fn repair_blind_dash() {
    let mut c = base(13, 1);
    c.fill(900, 480, 400, 300, [245; 3]);
    power(&mut c, 61);
    let data = bytes(c);
    with_site(
        move |_| data.clone(),
        |site, board, _| {
            assert!(site.eye.now().unwrap().1.floater().is_none());
            let _ = site.dash(Dir::Right, 1);
            assert!(actions(board).is_empty());
            assert!(site.glide(Dir::Right).is_err());
            assert!(actions(board).is_empty());
        },
    );
}
#[test]
fn repair_low_break() {
    let a = Aim {
        pose: Pose::Front(Dir::Right),
        cells: vec![Cell { x: 1, y: 0, z: 0 }],
        remove: true,
    };
    let mut c = scene(&a, false, "", 14);
    power(&mut c, 4);
    let data = bytes(c);
    with_site(
        move |_| data.clone(),
        |site, board, path| {
            removal(site, path, &a.cells, false);
            let err = site.execute(a, press(PadButton::Zr), true).unwrap_err();
            assert!(actions(board).is_empty(), "{err}：低能量不应发键");
            drop(site.job.take());
            assert_eq!(
                fs::read_to_string(path).unwrap().matches("Pending").count(),
                1
            );
            assert!(err.contains("能量"), "{err}");
        },
    );
}
#[test]
fn repair_takeoff() {
    for fault in ["same", "switch", "airborne", ""] {
        let frames = [0, 1, 2, 3].map(|i| {
            let mut c = landscape(0, 0);
            power(&mut c, 61);
            c.fill(790, 870, 20, 15, [240, 135, 20]);
            if i == 0 || i == 2 {
                c.fill(755, 900, 92, 60, [245; 3]);
            }
            if fault != "same" && !(fault == "switch" && i >= 2) {
                c.fill(1630, 1018, 190, 38, [245; 3]);
                c.fill(1740, 1024, 70, 20, [40; 3]);
            }
            if i == 3 {
                c.fill(730, 1022, 120, 36, [40; 3]);
            }
            bytes(c)
        });
        with_site(
            move |board| {
                let keys = actions(board);
                frames[if fault == "airborne" || keys.contains(&"ZR") {
                    3
                } else if keys.contains(&"B") {
                    2
                } else {
                    usize::from(keys.contains(&"ZL"))
                }]
                .clone()
            },
            |site, board, _| {
                site.memory = flight_memory();
                if fault == "same" {
                    site.memory
                        .learn_text("float", base(13, 1).shot().ability_text());
                }
                let result = site.take_off();
                let keys = actions(board);
                assert_eq!(
                    keys.iter().filter(|&&k| k == "ZR").count(),
                    usize::from(fault.is_empty()),
                    "{fault} {result:?} {keys:?}"
                );
                if fault.is_empty() || fault == "airborne" {
                    result.unwrap();
                } else {
                    assert!(result.is_err());
                }
            },
        );
    }
}

fn removal(site: &mut Site, path: &Path, targets: &[Cell], fly: bool) {
    use crate::record::{Cells, Header, Step as Entry};
    let plan = |phase: &str| {
        targets
            .iter()
            .enumerate()
            .map(|(index, &c)| Entry {
                phase: phase.into(),
                index,
                pose: Default::default(),
                motion: Default::default(),
                cells: Cells::from([c]),
            })
            .collect()
    };
    let mut count = 13 + targets.len() as u32;
    let mut r = Record::start(
        Record::new_file(path).unwrap(),
        Header {
            binding: Default::default(),
            existing: Cells::new(),
            stock: vec![count],
            build: plan("build"),
            fly,
        },
        site.eye.key().unwrap(),
        vec![0; 96],
    )
    .unwrap();
    for c in targets {
        r.pending(
            std::slice::from_ref(c),
            false,
            site.eye.key().unwrap(),
            &[count],
        )
        .unwrap();
        site.eye.now().unwrap();
        count -= 1;
        r.confirm(site.eye.key().unwrap(), vec![count]).unwrap();
    }
    r.add_remove(
        plan("demolish"),
        targets.iter().copied().collect(),
        vec![13],
        true,
    )
    .unwrap();
    site.job = Some(r);
}
#[test]
fn repair_consecutive_eats() {
    use crate::{
        air::{Fly, Hang, Sky},
        record::Cells,
    };
    let at = Cell { x: 0, y: 0, z: 0 };
    let targets = [Cell { z: 1, ..at }, Cell { z: 1, y: 1, ..at }];
    let sky = Sky::new(Cells::from(targets), Cells::new(), at).under();
    let aim = Aim {
        pose: Pose::Float(at, Hang::Under),
        remove: true,
        cells: vec![targets[0]],
    };
    // 第一块真实发键后切到低量后态；下一步连调层都不能发。
    let frames = [false, true].map(|after| {
        let mut c = scene(&aim, after, "", 14);
        power(&mut c, if after { 5 } else { 61 });
        bytes(c)
    });
    with_site(
        move |b| frames[usize::from(actions(b).contains(&"ZL+Y"))].clone(),
        |site, board, path| {
            removal(site, path, &targets, true);
            site.memory.target.as_mut().unwrap().latency_ms = 1500;
            let halt = site
                .fly("demolish", sky, &[Fly::Eat(0), Fly::Eat(1)], 0)
                .unwrap_err();
            assert_eq!(halt.index, 1, "{}", halt.why);
            assert!(halt.why.contains("能量") && site.controlled);
            assert_eq!(actions(board), ["ZL", "ZL+Y"]);
            let job = site.job().unwrap();
            assert!(!job.has_pending());
            assert_eq!(job.owned(), &Cells::from([targets[1]]));
        },
    );
}

#[test]
fn repair_missing_zl_before_pending() {
    use crate::record::{Header, Step as Entry};
    let at = Cell { x: 0, y: 0, z: 0 };
    let a = Aim {
        pose: Pose::Float(at, crate::air::Hang::Over),
        cells: vec![Cell { z: 1, ..at }],
        remove: false,
    };
    let mut c = scene(&a, false, "", 13);
    power(&mut c, 61);
    let data = bytes(c);
    with_site(
        move |_| data.clone(),
        |site, board, path| {
            site.job = Some(
                Record::start(
                    Record::new_file(path).unwrap(),
                    Header {
                        binding: Default::default(),
                        existing: Default::default(),
                        stock: vec![13],
                        build: vec![Entry {
                            phase: "build".into(),
                            index: 0,
                            pose: Default::default(),
                            motion: Default::default(),
                            cells: a.cells.iter().copied().collect(),
                        }],
                        fly: true,
                    },
                    site.eye.key().unwrap(),
                    vec![0; 96],
                )
                .unwrap(),
            );
            let err = site.execute(a, press(PadButton::A), true).unwrap_err();
            assert!(err.contains("保持"), "{err}");
            assert!(!site.job().unwrap().has_pending());
            assert!(fresh(100, 400));
            assert!(!fresh(100, 401));
            site.eye.elapse(Some(301));
            assert!(
                site.checked_mark(false, &[Cell { z: 1, ..at }], false)
                    .unwrap_err()
                    .contains("过期")
            );
            assert!(!site.job().unwrap().has_pending());
            // 模拟同步写入过程中超时：复检不得撤销已写记录。
            site.eye.now().unwrap();
            site.pre_press_guard(false).unwrap();
            site.mark(false, &[Cell { z: 1, ..at }]).unwrap();
            site.eye.elapse(Some(301));
            assert!(site.pre_press_guard(false).is_err());
            assert!(site.job().unwrap().has_pending());
            assert!(actions(board).is_empty());
        },
    );
}

/// 议题 #89：离线测试台里，前态过没过期不能看机器快慢。
#[test]
fn repair_offline_guard_clock() {
    let mut c = base(13, 1);
    power(&mut c, 61);
    let data = bytes(c);
    with_site(
        move |_| data.clone(),
        |site, board, _| {
            // 最小反例：取帧后真实地拖过 300 毫秒，相当于一台慢机器。
            site.eye.now().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(350));
            site.pre_press_guard(false).unwrap();
            // 界线仍是 300 毫秒，只是过了多久由测试说了算。
            site.eye.elapse(Some(300));
            site.pre_press_guard(false).unwrap();
            site.eye.elapse(Some(301));
            assert!(site.pre_press_guard(false).unwrap_err().contains("过期"));
            // 换回实机用的真实时钟：同样拖过 300 毫秒，必须判过期。
            site.eye.elapse(None);
            site.eye.now().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(301));
            assert!(site.pre_press_guard(false).unwrap_err().contains("过期"));
            assert!(actions(board).is_empty());
        },
    );
}
/// 每个离线前态时效用例共用的静止画面。
fn still(test: impl FnOnce(&mut Site, &input_port::sim::SimLink)) {
    let mut c = base(13, 1);
    power(&mut c, 61);
    let data = bytes(c);
    with_site(move |_| data.clone(), |site, board, _| test(site, board));
}
fn stale(site: &Site) -> bool {
    match site.pre_press_guard(false) {
        Ok(()) => false,
        Err(e) => {
            assert!(e.contains("过期"), "{e}");
            true
        }
    }
}
/// 手柄脚本规定的时长算进前态的年龄：做完动作不重新采帧，离线台也必须判过期。
#[test]
fn repair_guard_clock_counts_pad_time() {
    still(|site, board| {
        let idle = PadState::default();
        site.eye.now().unwrap();
        site.pad.hold(idle, 150).unwrap();
        site.pad.hold(idle, 150).unwrap();
        assert!(!stale(site), "累计 300 毫秒仍在界内");
        site.pad.hold(idle, 1).unwrap();
        assert!(stale(site), "累计 301 毫秒未重采");
        site.eye.now().unwrap();
        assert!(!stale(site), "重采后恢复");
        // 一段脚本里的各段都算。
        site.pad.play(&[(idle, 150), (idle, 151)]).unwrap();
        assert!(stale(site), "多段脚本共 301 毫秒未重采");
        site.eye.now().unwrap();
        // 与当前帧上已花的计算、写盘时间累加。
        site.eye.elapse(Some(200));
        site.pad.hold(idle, 100).unwrap();
        assert!(!stale(site));
        site.pad.hold(idle, 1).unwrap();
        assert!(stale(site));
        // 真正的按键同样计时。
        site.eye.now().unwrap();
        site.pad.hold(press(PadButton::Zl), 301).unwrap();
        assert!(stale(site), "按住 301 毫秒未重采");
        site.eye.now().unwrap();
        assert!(!stale(site));
        assert_eq!(actions(board), ["ZL"]);
    });
}
/// 采到新帧，年龄从零算起：过期后重新采帧即恢复。
#[test]
fn repair_guard_clock_restarts_on_new_frame() {
    still(|site, board| {
        for _ in 0..2 {
            site.eye.elapse(Some(301));
            assert!(stale(site));
            site.eye.now().unwrap();
            assert!(!stale(site), "新帧不应带着旧帧的年龄");
        }
        site.eye.elapse(Some(u64::MAX));
        let at = site.eye.key().unwrap().2;
        site.eye.after(at).unwrap();
        assert!(!stale(site), "`after` 采到的新帧同样从零算起");
        assert!(actions(board).is_empty());
    });
}
/// 界线两侧与极端值：只有不超过 300 毫秒才放行，再大也只是判过期。
#[test]
fn repair_guard_clock_bounds() {
    still(|site, board| {
        for ms in [0, 1, 299, 300, 301, 1_000, u64::MAX - 1, u64::MAX] {
            site.eye.elapse(Some(ms));
            assert_eq!(stale(site), ms > 300, "{ms}");
        }
        // 已到上限后再做手柄动作，只饱和，不回绕成“刚采到”。
        site.pad.hold(PadState::default(), 80).unwrap();
        assert!(stale(site));
        assert!(actions(board).is_empty());
    });
}
#[test]
fn repair_stride_bounds() {
    for dir in Dir::ALL {
        let (dx, dz) = dir.delta();
        for along in -40..=40 {
            for cross in -35..=35 {
                let shift = (-along * dx + cross * dz, along * dz + cross * dx);
                assert_eq!(
                    arrived(dir, shift),
                    (18..=32).contains(&along) && (-4..=4).contains(&cross)
                );
            }
        }
    }
    let a = landscape(-176, 0).shot().thumb();
    let b = landscape(-200, 0).shot().thumb();
    assert!(!settled_step(&a, &b));
    assert!(settled_step(&b, &b));
}
#[test]
fn repair_energy_arc() {
    let yellow = [255, 210, 40];
    let blue = [95, 150, 250];
    let sample = |n, color, extra: Option<(std::ops::Range<i32>, [u8; 3])>| {
        let mut c = base(13, 1);
        let mut paint = |i: i32, p| {
            let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
            c.fill(
                (1722.0 + 157.0 * a.sin()) as u32,
                (1005.0 - 157.0 * a.cos()) as u32,
                1,
                1,
                p,
            );
        };
        for i in 0..n {
            paint(i, color);
        }
        if let Some((range, p)) = extra {
            for i in range {
                paint(i, p);
            }
        }
        c.shot().reliable_energy()
    };
    for color in [yellow, blue] {
        let a = sample(5, color, None).unwrap();
        for n in 3..=7 {
            assert_eq!(
                a.stable(sample(n, color, None).unwrap()),
                match n {
                    4 => Some(4),
                    5 | 6 => Some(5),
                    _ => None,
                }
            );
        }
        assert!(sample(0, color, None).is_none());
        for (n, r, p) in [
            (15, 5..6, [245; 3]),
            (0, 5..18, color),
            (12, 22..25, [80; 3]),
        ] {
            assert!(sample(n, color, Some((r, p))).is_none());
        }
    }
    assert!(
        sample(5, yellow, None)
            .unwrap()
            .stable(sample(5, blue, None).unwrap())
            .is_none()
    );
    assert!(sample(15, yellow, Some((3..4, blue))).is_none());
}

#[test]
fn repair_lost_track_is_not_stuck() {
    for lost in [true, false] {
        let start = bytes(landscape(0, 0));
        let mut c = landscape(0, 0);
        if lost {
            c.fill(900, 480, 400, 300, [245; 3]);
        }
        let end = bytes(c);
        with_site(
            move |b| {
                if actions(b).contains(&"stick") {
                    end.clone()
                } else {
                    start.clone()
                }
            },
            |site, board, _| {
                assert!(site.eye.now().unwrap().1.floater().is_some());
                let result = site.dash(Dir::Right, 1);
                if lost {
                    assert!(result.err().unwrap().contains("丢失角色"));
                } else {
                    assert_eq!(result.unwrap().shift, (0, 0));
                }
                assert!(actions(board).contains(&"stick"));
            },
        );
    }
}
