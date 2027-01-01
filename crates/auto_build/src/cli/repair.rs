use super::*;
use crate::{
    plan::Dir,
    rig::offline::{actions, with_site},
    target::{
        Aim, Pose,
        tests::{bytes, power, scene},
    },
};
use std::path::Path;

const HOUSE: &str = "../../examples/blueprint_house_5x5x5.json";
fn house() -> Structure {
    structure(&Args(vec!["--blueprint".into(), HOUSE.into()])).unwrap()
}
fn plans(s: &Structure, at: Column) -> (Route, Route) {
    (
        Route::Walk(World::new(Cells::new(), s.start(), 0), s.build().unwrap()),
        Route::Walk(
            World::new(s.cells().clone(), at, 5),
            s.demolish(at).unwrap(),
        ),
    )
}
fn prefix(path: &Path, build: &Route, binding: serde_json::Value, n: usize) -> Record {
    let plan = build.describe("build").unwrap();
    let mut r = Record::start(
        Record::new_file(path).unwrap(),
        Header {
            binding,
            existing: Cells::new(),
            stock: vec![99],
            build: plan.clone(),
            fly: false,
        },
        (1, 1, 1, "Unverified".into()),
        vec![0; 96],
    )
    .unwrap();
    advance(&mut r, &plan[..n], false);
    r
}
fn advance(r: &mut Record, steps: &[record::Step], remove: bool) {
    let key = |i| (1, i, i, "Unverified".into());
    let mut count = r.stock()[0];
    for step in steps {
        let cells = step.cells.iter().copied().collect::<Vec<_>>();
        let i = 2 * step.index as u64 + 2;
        r.pending(&cells, remove, key(i), &[count]).unwrap();
        if !remove {
            count -= cells.len() as u32;
        }
        r.confirm(key(i + 1), vec![count]).unwrap();
    }
}
#[test]
fn repair_bound_origin() {
    let s = house();
    assert_eq!(s.end(), (3, 1));
    let (build, down) = plans(&s, s.end());
    let path = std::env::temp_dir().join(format!("poko-origin-{}.jsonl", std::process::id()));
    let out = path.with_extension("output");
    let bp: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(HOUSE).unwrap()).unwrap();
    let binding = json!({"blueprint":bp,"field":null,"origin":null,"cells":s.cells(),"start":s.start(),"fixed":[],"fly":false,"slot":3,"calibration":Memory::default()});
    let mut r = prefix(&path, &build, binding.clone(), build.len());
    let pic = (0..96u8).collect::<Vec<_>>();
    r.checkpoint(pic.clone(), &[12], false, true).unwrap();
    drop(r);
    let original = std::fs::read(&path).unwrap();
    let check = |cmd: &str, at: Option<Column>, idx: usize| {
        // 空区间只回放真实记录，不开设备；即使 --to-step 绕开 down 也必须检查起点。
        let mut a = Args(
            [
                "--confirm-real-device",
                "--allow-demolish",
                "--blueprint",
                HOUSE,
                "--record",
                path.to_str().unwrap(),
                "--confirm-site-reviewed",
                "--slot",
                "4",
                "--stock",
                "12",
                "--out",
                out.to_str().unwrap(),
                "--port",
                "invalid",
                "--memory",
                "missing",
            ]
            .map(String::from)
            .to_vec(),
        );
        if let Some((x, z)) = at {
            a.0.extend(["--at".into(), format!("{x},{z}")]);
        }
        a.0.extend([
            "--from-step".into(),
            idx.to_string(),
            "--to-step".into(),
            idx.to_string(),
        ]);
        let result = on_site(cmd, &a);
        assert!(!out.exists());
        result
    };
    check("demolish", None, 0).unwrap();
    for c in s.cells().iter().filter(|c| c.y == 4) {
        let pos = (c.x, c.z);
        if s.demolish(pos).is_err() {
            continue;
        }
        let result = check("demolish", Some(pos), 0);
        if pos == s.end() {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().contains("--at"));
        }
    }
    for cmd in ["cycle", "build"] {
        assert!(check(cmd, Some((2, 1)), 0).unwrap_err().contains("--at"));
    }
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let resume = || {
        Record::resume(
            &path,
            &binding,
            false,
            |_| build.describe("build"),
            |_| down.describe("demolish"),
        )
    };
    for pos in [s.end(), (2, 1)] {
        let mut r = resume().unwrap();
        r.relocate(&pic).unwrap();
        let plan = plans(&s, pos).1.describe("demolish").unwrap();
        r.add_remove(plan.clone(), s.cells().clone(), vec![12], true)
            .unwrap();
        for step in &plan[..4] {
            let i = 500 + step.index as u64 * 2;
            r.pending(
                &step.cells.iter().copied().collect::<Vec<_>>(),
                true,
                (1, i, i, "Unverified".into()),
                &[12],
            )
            .unwrap();
            r.confirm((1, i + 1, i + 1, "Unverified".into()), vec![12])
                .unwrap();
        }
        r.checkpoint(pic.clone(), &[12], false, true).unwrap();
        drop(r);
        assert_eq!(check("demolish", Some(s.end()), 4).is_ok(), pos == s.end());
        std::fs::write(&path, &original).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}
fn flying() -> Route {
    let b = house().cells().clone();
    let steps = air::demolish_targets(&b, &b, &Cells::new(), (0, -1)).unwrap();
    Route::Fly(
        Sky::new(b, Cells::new(), Cell { x: 0, y: 0, z: -1 }).under(),
        steps,
    )
}
#[test]
fn repair_relaunch() {
    let route = flying();
    let Route::Fly(w, steps) = &route else {
        unreachable!()
    };
    assert!(matches!(steps[3], Fly::Eat(0)));
    assert_eq!(
        steps[8..16]
            .iter()
            .filter(|s| matches!(s, Fly::Eat(_)))
            .count(),
        6
    );
    assert!(route.verify(&[1], 0, 3, true).is_err());
    let mut cut = Route::prefix(w, steps, 3).unwrap();
    assert!(cut.hand.square);
    assert!(
        cut.check_resume(&[Fly::Lift(-1), Fly::Eat(0)])
            .unwrap_err()
            .contains("对齐")
    );
    cut.relaunch();
    assert!(!cut.hand.square && !cut.hand.still && cut.hand.off.is_none() && cut.hand.grips == 0);
    cut.apply(Fly::Lift(-2)).unwrap();
    cut.apply(Fly::Eat(0)).unwrap();
    assert!(route.verify(&[1], 3, steps.len(), true).is_err());
    for i in 1..steps.len() {
        let mut fresh = Route::prefix(w, steps, i).unwrap();
        if fresh.regain().is_err() {
            continue;
        }
        let mut continuous = fresh.clone();
        fresh.hand.square = false;
        fresh.hand.off = None;
        fresh.hand.still = false;
        fresh.hand.grips = 0;
        let valid = steps[i..].iter().all(|&step| {
            continuous.apply(step).unwrap();
            if fresh.apply(step).is_err() {
                return false;
            }
            assert_eq!(
                (fresh.at, &fresh.blocks),
                (continuous.at, &continuous.blocks)
            );
            true
        });
        assert_eq!(route.verify(&[1], 0, i, true).is_ok(), valid, "cut {i}");
        assert_eq!(
            route.verify(&[1], i, steps.len(), true).is_ok(),
            valid,
            "resume {i}"
        );
    }
}
#[test]
fn repair_short_flight() {
    let route = flying();
    route.verify(&[1], 1, 2, true).unwrap();
    for (idx, why) in [(1, "能量"), (3, "对齐")] {
        let mut c = crate::target::tests::base(13, 1);
        power(&mut c, 2);
        let data = bytes(c);
        with_site(
            move |_| data.clone(),
            |site, board, _| {
                let err = route.execute(site, "demolish", idx, idx + 1).err().unwrap();
                assert!(err.contains(why), "{err}");
                assert!(actions(board).is_empty());
                assert_eq!(site.controlled, idx == 1);
            },
        );
    }
}

/// 续搭可以从方块顶上起飞，但收工一定要落在空地上：停在方块顶上结束的计划不放行。
#[test]
fn repair_a_route_may_start_on_a_block_but_not_end_there() {
    let have = Cells::from([Cell { x: 0, y: 0, z: 0 }]);
    let sky = Sky::new(have.clone(), Cells::new(), air::perch(&have, (0, 0)));
    assert!(sky.perched());
    let down = vec![Fly::Dash(Dir::Toward, 1), Fly::Lift(-1)];
    Route::Fly(sky.clone(), down.clone())
        .verify(&[9], 0, 2, false)
        .unwrap();
    let back = vec![Fly::Dash(Dir::Toward, 1), Fly::Dash(Dir::Away, 1)];
    Route::Fly(sky, back).verify(&[9], 0, 2, false).unwrap_err();
    // 从空地出发的照旧。
    let ground = Sky::new(have, Cells::new(), Cell { x: 0, y: 0, z: -1 });
    Route::Fly(ground, vec![Fly::Lift(1), Fly::Lift(-1)])
        .verify(&[9], 0, 2, false)
        .unwrap();
}

#[test]
fn repair_resume_front() {
    use input_port::sim::{Key, Observed};
    let s = house();
    let (build, down) = plans(&s, s.end());
    for (route, phase, from, front) in [
        (&build, "build", 72, 74),
        (&build, "build", 73, 74),
        (&down, "demolish", 129, 132),
        (&down, "demolish", 130, 132),
        (&build, "build", 7, 8),
    ] {
        let remove = phase == "demolish";
        let Route::Walk(start, steps) = route else {
            unreachable!()
        };
        let mut w = start.clone();
        w.run(&steps[..front]).unwrap();
        let dir = w.facing.unwrap();
        let under = steps[from].target();
        let cell = steps[front].target().unwrap();
        let movement = match steps[front - 1] {
            Step::Move(d) => Some(d.delta()),
            _ => None,
        };
        // 正面施工前的库存。脚下拆除时模拟立即拾取一块。
        let stock = if remove {
            13
        } else {
            99 - w.blocks.len() as u32
        };
        let n = usize::from(under.is_some());
        let key = if remove { "ZR" } else { "A" };
        for fault in ["", "wrong", "also:2"] {
            let frame = |pose, target, after, before_move: bool, count| {
                let ahead = !before_move && matches!(pose, Pose::Front(_));
                let aim = Aim {
                    pose,
                    cells: vec![target],
                    remove: remove || before_move,
                };
                let mut c = scene(&aim, after, if ahead { fault } else { "" }, count);
                if let Some((x, z)) = movement {
                    let (dx, dy) = if ahead { (-200 * x, 200 * z) } else { (0, 0) };
                    // 左上角那一块会弹出地名横幅，量位移时不看，背景纹理画在它右边。
                    for j in 0..40 {
                        let x = 540 + j * j * 53 % 1100 + dx;
                        let y = 50 + j * 97 % 110 + dy;
                        c.fill(x as u32, y as u32, 48, 40, [60; 3]);
                    }
                }
                power(&mut c, 61);
                bytes(c)
            };
            let pair =
                |pose, c, count| [false, true].map(|after| frame(pose, c, after, false, count));
            let below = under.map(|c| pair(Pose::Under, c, stock + u32::from(!remove)));
            // 平移前面前一格仍有方块，不能用它核对平移后的施工目标。
            let before_move =
                movement.map(|_| frame(Pose::Front(dir), cell, false, true, stock + 1));
            let facing = if fault == "wrong" { Dir::Toward } else { dir };
            let ahead = pair(Pose::Front(facing), cell, stock + u32::from(remove));
            with_site(
                move |b| {
                    let hits = actions(b).iter().filter(|&&k| k == key).count();
                    let raised = b.with_device(|d| {
                        d.trace()
                            .iter()
                            .any(|e| matches!(e, Observed::Pad(p) if p.sticks[1].1 > 0))
                    });
                    if !raised && let Some(frames) = &below {
                        return frames[hits].clone();
                    }
                    let moved = b.with_device(|d| d.trace().iter().any(|e| {
                        matches!(e, Observed::Dual(c) if c.key == Some(Key::Zl) && c.stick != (0, 0))
                    }));
                    if !moved && let Some(frame) = &before_move {
                        return frame.clone();
                    }
                    ahead[hits - n].clone()
                },
                |site, board, path| {
                    let built = if remove { build.len() } else { from };
                    let mut r = prefix(path, &build, json!({}), built);
                    if remove {
                        let plan = down.describe(phase).unwrap();
                        let start = stock - n as u32;
                        r.add_remove(plan.clone(), s.cells().clone(), vec![start], true)
                            .unwrap();
                        advance(&mut r, &plan[..from], true);
                    } else {
                        let mut m = json!(site.memory);
                        m["texts"].as_object_mut().unwrap().remove(TEXT_CRUSH);
                        site.memory = serde_json::from_value(m).unwrap();
                        site.memory.validate(false, false).unwrap();
                    }
                    site.stacks = r.stock().to_vec();
                    site.job = Some(r);
                    let result = route.execute(site, phase, from, front + 1);
                    let events = actions(board);
                    let ok = fault.is_empty();
                    assert_eq!(
                        result.is_ok(),
                        ok,
                        "{phase} {from} {fault}: {events:?} {result:?}"
                    );
                    assert_eq!(site.job().unwrap().next(), front + usize::from(ok));
                    assert!(!site.job().unwrap().has_pending());
                    let mut hits = events.clone();
                    hits.retain(|&k| k == "A" || k == "ZR");
                    assert_eq!(hits, vec![key; n + usize::from(ok)]);
                    if ok {
                        assert_eq!(
                            events.iter().filter(|&&k| k == "stick").count(),
                            usize::from(movement.is_some())
                        );
                    }
                },
            );
        }
    }
}

#[test]
fn repair_cycle_same_site() {
    let s = house();
    let (build, down) = plans(&s, s.end());
    let last = build.describe("build").unwrap().pop().unwrap();
    let cell = *last.cells.first().unwrap();
    assert_eq!(cell, Cell { x: 4, y: 4, z: 1 });
    for fault in ["", "also:0", "wrong", "low"] {
        let images = [(false, false), (true, false), (true, true)].map(|(remove, after)| {
            let dir = if remove && fault == "wrong" {
                Dir::Away
            } else {
                Dir::Right
            };
            let mut c = scene(
                &Aim {
                    pose: Pose::Front(dir),
                    cells: vec![cell],
                    remove,
                },
                after,
                if remove { fault } else { "" },
                13,
            );
            // 错向只改变预览，刚放好的右侧方块仍然存在。
            if remove && fault == "wrong" {
                c.fill(746, 516, 9, 9, [170; 3]);
            }
            power(&mut c, if remove && fault == "low" { 2 } else { 61 });
            bytes(c)
        });
        with_site(
            move |b| {
                let events = actions(b);
                images[usize::from(events.contains(&"A")) + usize::from(events.contains(&"ZR"))]
                    .clone()
            },
            |site, board, path| {
                site.job = Some(prefix(path, &build, json!({}), last.index));
                let w = build
                    .execute(site, "build", last.index, build.len())
                    .unwrap()
                    .unwrap();
                assert_eq!(w.facing, Some(Dir::Right));
                assert_eq!(site.stacks(), [12]);
                site.job()
                    .unwrap()
                    .add_remove(
                        down.describe("demolish").unwrap(),
                        s.cells().clone(),
                        vec![12],
                        true,
                    )
                    .unwrap();
                let result = down.execute(site, "demolish", 0, 3);
                if fault.is_empty() {
                    result.unwrap();
                } else {
                    assert!(result.is_err());
                }
                let expected = match fault {
                    "" => 3,
                    "low" => 0,
                    _ => 1,
                };
                let r = site.job().unwrap();
                assert_eq!(r.next(), expected);
                let mut owned = s.cells().clone();
                if fault.is_empty() {
                    owned.remove(&cell);
                }
                assert_eq!(r.owned(), &owned);
                let events = actions(board);
                assert_eq!(
                    events,
                    if fault.is_empty() {
                        vec!["A", "ZR"]
                    } else {
                        vec!["A"]
                    }
                );
                drop(site.job.take());
                let replay = Record::resume(
                    path,
                    &json!({}),
                    false,
                    |_| build.describe("build"),
                    |_| down.describe("demolish"),
                )
                .unwrap();
                assert_eq!(replay.next(), expected);
                assert_eq!(replay.owned(), &owned);
            },
        );
    }
}

#[test]
fn repair_conflicting_calibration_never_starts() {
    use crate::target::tests::{base, flight_memory};
    let path = std::env::temp_dir().join(format!("poko-learn-{}.json", std::process::id()));
    let image = path.with_extension("png");
    let out = path.with_extension("output");
    let (file, png, dir) = (
        path.to_str().unwrap(),
        image.to_str().unwrap(),
        out.to_str().unwrap(),
    );
    let mut m = flight_memory();
    let s = base(13, 1).shot();
    let old = serde_json::to_vec(&m).unwrap();
    std::fs::write(&path, &old).unwrap();
    std::fs::write(&image, vision_ops::pixel::encode_png(s.image()).unwrap()).unwrap();
    let args = Args(
        ["--memory", file, "--image", png, "--as", "human"]
            .map(String::from)
            .to_vec(),
    );
    assert!(run("learn", &args).unwrap_err().contains("过近"));
    assert_eq!(std::fs::read(&path).unwrap(), old);
    let mut new = Memory::default();
    assert!(new.learn_ability(TEXT_FLOAT, s.ability_text()).is_err());
    let mut other = base(13, 1);
    other.fill(1630, 1018, 190, 38, [245; 3]);
    other.fill(1740, 1024, 70, 20, [40; 3]);
    assert!(
        m.learn_ability(TEXT_CRUSH, other.shot().ability_text())
            .is_err()
    );
    assert_eq!(serde_json::to_vec(&m).unwrap(), old);
    // 模拟直接载入损坏库。仅 shot 的 hover 也不得绕开飞行标定。
    m.learn_text(TEXT_FLOAT, s.ability_text());
    std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
    let hover = [
        "invalid",
        file,
        dir,
        "4",
        "99",
        "shot",
        "--confirm-real-device",
    ]
    .map(String::from)
    .to_vec();
    assert!(calibrate(true, hover).unwrap_err().contains("过近"));
    for cmd in ["fly-cycle", "fly-build"] {
        let a = Args(
            [
                "--confirm-real-device",
                "--allow-demolish",
                "--blueprint",
                HOUSE,
                "--slot",
                "4",
                "--stock",
                "99",
                "--out",
                dir,
                "--port",
                "invalid",
                "--memory",
                file,
            ]
            .map(String::from)
            .to_vec(),
        );
        let e = on_site(cmd, &a).unwrap_err();
        assert!(e.contains("过近"), "{e}");
    }
    assert!(!out.exists());
    std::fs::remove_file(image).unwrap();
    std::fs::remove_file(path).unwrap();
}

/// 复审必改 4：调试版的门禁原先排在创建 `--out` 和 `job.jsonl` 之后，拒绝连真机时已经留下
/// 一个 0 字节的作业文件，换发布版再用同一个目录就起不来。标定全对的施工命令和采集命令，
/// 调试版都在写下任何文件之前拒绝。（测试本身是调试版。）
#[test]
fn a_slow_build_refuses_before_it_writes_anything() {
    use crate::target::tests::flight_memory;
    if !crate::rig::SLOW_BUILD {
        return;
    }
    let path = std::env::temp_dir().join(format!("poko-slow-{}.json", std::process::id()));
    let out = path.with_extension("output");
    let (file, dir) = (path.to_str().unwrap(), out.to_str().unwrap());
    let memory = flight_memory();
    memory.validate(true, true).unwrap();
    std::fs::write(&path, serde_json::to_vec(&memory).unwrap()).unwrap();
    for cmd in ["fly-build", "fly-cycle"] {
        let mut a = vec![
            "--confirm-real-device",
            "--blueprint",
            HOUSE,
            "--slot",
            "4",
            "--stock",
            "99",
            "--out",
            dir,
            "--port",
            "invalid",
            "--memory",
            file,
        ];
        if cmd != "fly-build" {
            a.push("--allow-demolish");
        }
        let e = on_site(cmd, &Args(a.into_iter().map(String::from).collect())).unwrap_err();
        assert!(e.contains("调试版"), "{cmd}: {e}");
        assert!(!out.exists(), "{cmd}");
    }
    let hover = [
        "invalid",
        file,
        dir,
        "4",
        "99",
        "shot",
        "--confirm-real-device",
    ];
    let e = calibrate(true, hover.map(String::from).to_vec()).unwrap_err();
    assert!(e.contains("调试版"), "{e}");
    assert!(!out.exists());
    std::fs::remove_file(path).unwrap();
}

/// 标定入口的串口是第一个参数；控制板前缀写错同样在读标定和开设备之前拒绝。
#[test]
fn calibration_rejects_an_unknown_board_first() {
    for fly in [false, true] {
        for port in ["other:x", "EasyCon:x", "easycon:"] {
            let args = [port, "missing", "unused", "3", "9", "shot"]
                .iter()
                .chain(&["--confirm-real-device"])
                .map(|s| s.to_string())
                .collect();
            let e = calibrate(fly, args).unwrap_err();
            assert!(e.contains("控制板"), "{port}: {e}");
        }
    }
}
