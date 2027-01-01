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
    for fault in ["same", "switch", "airborne", "perched", ""] {
        let good = ["perched", ""].contains(&fault);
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
                // 从方块顶上起飞：照样变身，但出了事不自动落地。
                site.perched = fault == "perched";
                let result = site.take_off();
                let keys = actions(board);
                assert_eq!(
                    keys.iter().filter(|&&k| k == "ZR").count(),
                    usize::from(good),
                    "{fault} {result:?} {keys:?}"
                );
                if good {
                    assert_eq!(site.open, fault != "perched");
                }
                if good || fault == "airborne" {
                    result.unwrap();
                } else {
                    assert!(result.is_err());
                }
            },
        );
    }
}

/// 实机：约二十秒没有操作，正常形态的角色会打瞌睡，提示行换成别的字，被当成“已在飘浮”，
/// 跳过变身就按 ZL 取方块、按着降落。修复前“瞌睡”一例一次 ZR 也不按就往下走。
/// 现在要读得出“摆放数量”才算飘浮；瞌睡的先轻推左摇杆，认回正常形态再变身，认不回就停。
/// 正常形态拿着方块时提示行也不是空手的那一行，同样不算飘浮，而且一个键都不按。
#[test]
fn repair_a_dozing_character_is_woken_not_taken_for_floating() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Dozing,
        NeverWakes,
        HoldingOnFoot,
    }
    // 依次是：正常形态空手、正常形态拿着方块、飘浮拿着方块、瞌睡、正常形态拿着方块（读不出块数）。
    let frames = [0, 1, 2, 3, 4].map(|i| {
        let mut c = landscape(0, 0);
        power(&mut c, 61);
        c.fill(790, 870, 20, 15, [240, 135, 20]);
        if i == 0 || i == 3 {
            c.fill(755, 900, 92, 60, [245; 3]);
        }
        c.fill(1630, 1018, 190, 38, [245; 3]);
        c.fill(1740, 1024, 70, 20, [40; 3]);
        if i >= 2 {
            c.fill(730, 1022, 120, 36, [40; 3]);
        }
        if i >= 3 {
            c.fill(980, 1022, 60, 36, [50; 3]);
        }
        bytes(c)
    });
    for case in [Case::Dozing, Case::NeverWakes, Case::HoldingOnFoot] {
        let frames = frames.clone();
        with_site(
            move |board| {
                let keys = actions(board);
                let which = match case {
                    Case::HoldingOnFoot => 4,
                    _ if case == Case::NeverWakes || !keys.contains(&"stick") => 3,
                    _ if keys.contains(&"ZR") => 2,
                    _ if keys.contains(&"B") => 0,
                    _ => usize::from(keys.contains(&"ZL")),
                };
                frames[which].clone()
            },
            |site, board, _| {
                site.memory = flight_memory();
                let shot = site.eye.now().unwrap().1;
                assert!(site.afloat(&shot), "{case:?}：排除法分不出来，才有这个缺陷");
                assert!(!site.aloft(&shot), "{case:?}：没有飘浮的正面证据");
                let done = site.take_off();
                let keys = actions(board);
                match case {
                    Case::Dozing => {
                        done.unwrap();
                        assert_eq!(keys[0], "stick", "{keys:?}");
                        assert_eq!(keys.iter().filter(|&&k| k == "ZR").count(), 1, "{keys:?}");
                        assert!(site.open, "从地面起飞后脚下是空的");
                    }
                    Case::NeverWakes => {
                        let why = done.unwrap_err();
                        assert!(why.contains("唤醒"), "{why}");
                        assert!(keys.iter().all(|&k| k == "stick"), "{keys:?}");
                        assert!(!site.open);
                    }
                    Case::HoldingOnFoot => {
                        done.unwrap_err();
                        assert!(keys.is_empty(), "{keys:?}");
                        assert!(!site.open);
                    }
                }
            },
        );
    }
}

/// 评审建议 2：只拍照的飘浮采集不要求块数字样。角色已经飘着时接着用，原先仍要去认
/// “一次放几块”，没学过三档字样就报“块数未稳定”，采集做不了。采集不放方块，不认也无妨；
/// 施工命令启动前就要求三档字样齐全，照旧会认、会切回一块。
#[test]
fn repair_airborne_capture_needs_no_block_count_samples() {
    let mut c = landscape(0, 0);
    power(&mut c, 61);
    c.fill(790, 870, 20, 15, [240, 135, 20]);
    c.fill(1630, 1018, 190, 38, [245; 3]);
    c.fill(1740, 1024, 70, 20, [40; 3]);
    c.fill(730, 1022, 120, 36, [40; 3]);
    let data = bytes(c);
    with_site(
        move |_| data.clone(),
        |site, board, _| {
            let mut v = serde_json::to_value(flight_memory()).unwrap();
            for name in ["size1", "size4", "size9"] {
                v["texts"].as_object_mut().unwrap().remove(name);
            }
            site.memory = serde_json::from_value(v).unwrap();
            site.memory.validate_capture().unwrap();
            site.take_off().unwrap();
            assert!(!actions(board).contains(&"ZR"));
        },
    );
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

/// 实机上蓝色储备弧的颜色贴着旧门槛（红 < 170），个别点一抖整条弧就断开；飘浮时这次飞行
/// 已经用掉的一段是浅蓝，落地才变成空槽，飞得稍久就有几十个点，旧判据把它们全算成杂色。
/// 颜色取自实机量到的范围：剩余的一段从左端约 (157, 150, 253) 渐变到右端约 (125, 182, 253)，
/// 最右一个点 (150, 199, 255)，个别点红到 180；用掉的浅蓝约 (184, 225, 255)；
/// 空槽约 (230, 229, 234)；蓝与浅蓝交界处有一个过渡点。
#[test]
fn repair_energy_arc_real_blue() {
    const BLUE: [[u8; 3]; 9] = [
        [157, 150, 253],
        [148, 150, 247],
        [169, 164, 254],
        [180, 180, 250],
        [128, 150, 246],
        [157, 171, 236],
        [127, 191, 252],
        [125, 182, 253],
        [150, 199, 255],
    ];
    const FADED: [[u8; 3]; 5] = [
        [184, 225, 255],
        [181, 223, 255],
        [187, 226, 255],
        [195, 227, 255],
        [180, 220, 252],
    ];
    const EDGE: [u8; 3] = [166, 212, 255];
    const EMPTY: [u8; 3] = [230, 229, 234];
    let sample = |parts: &[(usize, &[[u8; 3]])]| {
        let mut c = base(13, 1);
        let mut colors = parts
            .iter()
            .flat_map(|&(n, colors)| colors.iter().cycle().take(n).copied());
        for i in 0..=60 {
            let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
            c.fill(
                (1722.0 + 157.0 * a.sin()) as u32,
                (1005.0 - 157.0 * a.cos()) as u32,
                1,
                1,
                colors.next().unwrap_or(EMPTY),
            );
        }
        c.shot().reliable_energy()
    };
    // 剩余的一段整条都认得出：刚回满时 61 个点全是，个别点红到 180 也不断开。
    for n in [7, 24, 48, 61] {
        let seen = sample(&[(n, &BLUE)]).expect("实机的蓝色弧");
        assert!(seen.stable(sample(&[(n, &BLUE)]).unwrap()) == Some(n as u32));
    }
    // 用掉的浅蓝不算剩余，也不让读数作废；长短不影响读数，后面有没有空槽都一样。
    for faded in [1, 4, 14, 40] {
        let seen = sample(&[(20, &BLUE), (1, &[EDGE]), (faded, &FADED)]).expect("用掉的一段");
        assert!(seen.stable(sample(&[(20, &BLUE)]).unwrap()) == Some(20));
    }
    assert!(sample(&[(23, &BLUE), (38, &FADED)]).is_some());
    // 浅蓝只能紧跟在蓝色后面：单独出现、隔着空槽、夹在蓝色中间一大段或跟在黄色后面都不采信。
    let yellow: &[[u8; 3]] = &[[255, 210, 40]];
    for bad in [
        vec![(9, &FADED[..])],
        vec![(61, &FADED[..])],
        vec![(20, &BLUE[..]), (3, &[EMPTY][..]), (4, &FADED[..])],
        vec![(10, &BLUE[..]), (4, &FADED[..]), (6, &BLUE[..])],
        vec![(20, yellow), (4, &FADED[..])],
    ] {
        assert!(sample(&bad).is_none());
    }
    // 蓝色中间单个点认不出（被什么盖了一下）不算断开，少算这一个点；多到三个就不采信，
    // 中间露出空槽照旧不采信。
    let speck: &[[u8; 3]] = &[[205, 210, 240]];
    let seen = sample(&[(9, &BLUE), (1, speck), (10, &BLUE), (6, &FADED)]).expect("单个点");
    assert!(seen.stable(sample(&[(19, &BLUE)]).unwrap()) == Some(19));
    assert!(sample(&[(9, &BLUE), (1, &FADED[..1]), (10, &BLUE)]).is_some());
    assert!(
        sample(&[
            (4, &BLUE),
            (1, speck),
            (4, &BLUE),
            (1, speck),
            (4, &BLUE),
            (1, speck),
            (4, &BLUE)
        ])
        .is_none()
    );
    assert!(sample(&[(9, &BLUE), (1, &[EMPTY]), (10, &BLUE)]).is_none());
    // 黄色和空槽照旧，与蓝色互不相认。
    assert!(sample(&[(20, yellow)]).is_some());
    assert!(
        sample(&[(20, yellow)])
            .unwrap()
            .stable(sample(&[(20, &BLUE)]).unwrap())
            .is_none()
    );
    assert!(sample(&[]).is_none());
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
                    // 说明可能是被高处的东西挡住了（实机上是望远镜）。
                    let why = result.err().unwrap();
                    assert!(why.contains("看不到角色") && why.contains("挡住"), "{why}");
                } else {
                    assert_eq!(result.unwrap().shift, Some((0, 0)));
                }
                assert!(actions(board).contains(&"stick"));
            },
        );
    }
}
