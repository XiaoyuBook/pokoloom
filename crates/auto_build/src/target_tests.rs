use super::*;
use crate::{
    plan::Dir,
    record::{Cells, Header, Record, Step},
    run::Site,
    sight::{HEIGHT, Memory, TEXT_PLACE, TEXT_REPLACE, WIDTH},
};
use serde_json::json;
#[path = "../tests/support/mod.rs"]
mod sample;
pub(crate) use sample::{Canvas, SLOT, taught};
const CELL: Cell = Cell { x: 0, y: 0, z: 1 };
const AT: Cell = Cell { x: 0, y: 0, z: 0 };
fn calibration() -> TargetCalib {
    let v = View {
        origin: [600, 520],
        after_place: [0, 0],
        after_break: [0, 0],
        neighbors: vec![[-80, 0], [80, 0], [0, -90]],
        tolerance: 3,
        marker_offset: [0, -24],
        marker: (0..81)
            .map(|i| if i % 10 == 0 || i % 8 == 0 { 200 } else { 40 })
            .collect(),
        legal: [200; 3],
        red: [255, 0, 0],
        replace: [255, 0, 255],
        empty: [80; 3],
        occupied: [170; 3],
    };
    TargetCalib {
        normal_front: Some(v.clone()),
        front_offsets: Some([[0, 0], [150, 0], [0, 150], [-150, 0]]),
        normal_under: Some(View {
            after_place: [0, 80],
            after_break: [0, -80],
            ..v.clone()
        }),
        float: Some(View {
            origin: [0, 0],
            ..v
        }),
        latency_ms: 400,
    }
}
/// 提示行末尾的“更改模式：××”，位置与笔画粗细按实机画面：白字，外面一圈深色描边。
///
/// 按住 ZL 时这几个字在 x 1052–1236；`word` 决定最后两个字的笔画，0 是普通放置时显示的词，
/// 1 是替换模式下显示的另一个词。没按住 ZL 时整行排版不同，同样的字往右挪了五十来个像素。
/// `edge` 是笔画边缘一圈的亮度：采集与压缩让它在纯白的门槛上下浮动，实机上同一行字
/// 换个背景，按纯白取出来的笔画只有一半重合。
pub(crate) fn mode_row(c: &mut Canvas, word: u32, zl: bool, edge: u8) {
    let x0 = if zl { 1052 } else { 1104 };
    let mut bar = |x: u32, y: u32, w: u32, h: u32| {
        c.fill(x - 2, y - 2, w + 4, h + 4, [90, 80, 60]);
        c.fill(x - 1, y - 1, w + 2, h + 2, [edge; 3]);
        c.fill(x, y, w, h, [252; 3]);
    };
    // “更改模式：”五个字，两种模式下完全一样。
    for k in 0..5 {
        let x = x0 + 24 * k;
        bar(x + 1, 1031 + 5 * (k % 3), 18, 2);
        bar(x + 4 + 5 * (k % 2), 1031, 2, 18);
        bar(x + 1, 1047 - 4 * (k % 2), 18, 2);
    }
    // 模式的两个字：两种写法只有零星几处笔画交叉。
    for k in 0..2 {
        let x = x0 + 134 + 26 * k;
        if word == 0 {
            for y in [1030, 1039, 1048] {
                bar(x + 1, y, 18, 2);
            }
            bar(x + 2, 1030, 2, 20);
        } else {
            for y in [1034, 1044] {
                bar(x + 6, y, 14, 2);
            }
            bar(x + 17, 1030, 2, 20);
            bar(x + 9, 1030, 2, 8);
        }
    }
}
/// 飘浮持方块并按住 ZL 时的提示行：不再显示一次放几块，末尾是放置模式。
pub(crate) fn held(mut c: Canvas, replace: bool) -> Canvas {
    c.fill(986, 1024, 32, 32, [50; 3]);
    c.fill(1040, 1022, 220, 36, [50; 3]);
    mode_row(&mut c, u32::from(replace), true, 244);
    c
}
pub(crate) fn base(count: u32, size: u32) -> Canvas {
    let mut c = Canvas::new();
    c.fill(480 + 107 * SLOT - 40, 903, 81, 55, [245, 225, 30]);
    c.fill(730, 1022, 450, 36, [50; 3]);
    c.fill(762, 1030, 30, 18, [255; 3]);
    c.fill(1635, 1024, 70, 20, [50; 3]);
    c.fill(990 + size * 2, 1030, 6, 16, [255; 3]);
    c.fill(1000, 560, 160, 110, [218, 190, 213]);
    for x in [1000, 1130] {
        c.fill(x, 670, 30, 30, [110, 180, 220]);
    }
    c.count(count, 0, 3)
}
fn frame(a: &Aim, after: bool, wrong: &str) -> Shot {
    scene(a, after, wrong, 20).shot()
}
pub(crate) fn scene(a: &Aim, after: bool, wrong: &str, stock: u32) -> Canvas {
    let cal = calibration();
    let mut c = base(
        if a.remove == after { stock } else { stock - 1 },
        a.cells.len() as u32,
    );
    let v = match a.pose {
        Pose::Float(..) => cal.float.as_ref(),
        Pose::Under => cal.normal_under.as_ref(),
        _ => cal.normal_front.as_ref(),
    }
    .unwrap();
    let offsets = cal.front_offsets.unwrap();
    let body = base(20, 1).shot().floater().unwrap();
    for (i, &cell) in a.cells.iter().enumerate() {
        let mut p = v.origin;
        if let Pose::Front(d) = a.pose {
            p = plus(p, offsets[d as usize]);
        }
        if let Pose::Float(at, h) = a.pose {
            p = plus(p, air::project(body, at, h, cell).unwrap());
        }
        if after {
            p = plus(
                p,
                if a.remove {
                    v.after_break
                } else {
                    v.after_place
                },
            );
        }
        let [x, y] = p.map(|i| i as u32);
        let full = (a.remove != after) && !(wrong == "missing" && i == 0);
        c.fill(x - 4, y - 4, 9, 9, if full { v.occupied } else { v.empty });
        if wrong == "blocked" {
            c.fill(x - 3, y - 3, 6, 6, [0; 3]);
        }
        if !after {
            for (j, &gray) in v.marker.iter().enumerate() {
                c.fill(
                    x - 4 + j as u32 % 9 + if wrong == "neighbor" { 80 } else { 0 },
                    y - 28 + j as u32 / 9 + if wrong == "layer" { 40 } else { 0 },
                    1,
                    1,
                    [gray; 3],
                );
            }
            for (tag, color) in [("red", v.red), ("replace", v.replace)] {
                if tag == wrong {
                    c.fill(x, y - 24, 1, 1, color);
                }
            }
        }
    }
    if let Some(other) = wrong.strip_prefix("also:") {
        let [x, y] = plus(v.origin, offsets[other.parse::<usize>().unwrap()]).map(|v| v as u32);
        c.fill(
            x - 4,
            y - 4,
            9,
            9,
            if a.remove { v.occupied } else { v.empty },
        );
        for (j, &gray) in v.marker.iter().enumerate() {
            c.fill(x - 4 + j as u32 % 9, y - 28 + j as u32 / 9, 1, 1, [gray; 3]);
        }
    }
    c
}
pub(crate) fn power(c: &mut Canvas, n: u32) {
    for i in 0..n {
        let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
        c.fill(
            (1722.0 + 157.0 * a.sin()) as u32,
            (1005.0 - 157.0 * a.cos()) as u32,
            1,
            1,
            [255, 210, 40],
        );
    }
}
pub(crate) fn bytes(c: Canvas) -> std::sync::Arc<Vec<u8>> {
    std::sync::Arc::new(c.shot().image().bytes().to_vec())
}
pub(crate) fn memory() -> Memory {
    let mut m = taught();
    m.version = 2;
    m.target = Some(calibration());
    let s = base(20, 1).shot();
    m.learn_text("idle", s.hint_text());
    m.learn_text("crush", s.ability_text());
    m.learn_text("break_hand", s.hint_text());
    for n in [1, 4, 9] {
        m.learn_text(&format!("size{n}"), base(20, n).shot().size_glyph());
    }
    for (name, replace) in [(TEXT_PLACE, false), (TEXT_REPLACE, true)] {
        m.learn_mode(name, &held(base(20, 1), replace).shot())
            .unwrap();
    }
    m
}
#[test]
fn pixel_to_record() {
    let m = memory();
    m.validate(false, true).unwrap();
    for (i, pose) in [
        Pose::Front(Dir::Away),
        Pose::Under,
        Pose::Float(AT, Hang::Under),
    ]
    .into_iter()
    .enumerate()
    {
        let fly = i == 2;
        let path = std::env::temp_dir().join(format!("poko-{}-{i}.jsonl", std::process::id()));
        let key = |n| (1, n, n * 100, "StrictDecoded".to_string());
        let plan = |phase: &str| {
            vec![Step {
                phase: phase.into(),
                index: 0,
                motion: json!(phase),
                pose: json!(i),
                cells: Cells::from([CELL]),
            }]
        };
        let binding = json!([1, 2]);
        let start = Header {
            binding: binding.clone(),
            existing: Cells::new(),
            stock: vec![20],
            build: plan("build"),
            fly,
        };
        let mut job =
            Record::start(Record::new_file(&path).unwrap(), start, key(1), vec![4]).unwrap();
        let resume = |b: &serde_json::Value| {
            Record::resume(
                &path,
                b,
                fly,
                |_| Ok(plan("build")),
                |_| Ok(plan("demolish")),
            )
        };
        for remove in [false, true] {
            let a = Aim {
                pose,
                remove,
                cells: vec![CELL],
            };
            if remove {
                let reference = (0..96u8).collect::<Vec<_>>();
                job.checkpoint(reference.clone(), &[19], false, true)
                    .unwrap();
                drop(job);
                assert!(resume(&json!("other")).is_err());
                job = resume(&binding).unwrap();
                assert!(job.relocate(&reference).is_ok());
                assert!(job.relocate(&[0; 96]).is_err());
                assert!(
                    job.add_remove(plan("demolish"), Cells::from([AT]), vec![19], true)
                        .is_err()
                );
                job.add_remove(plan("demolish"), Cells::from([CELL]), vec![19], true)
                    .unwrap();
            }
            let mut refs = None;
            for after in [false, true] {
                let mut counts = vec![];
                for _ in 0..2 {
                    let s = frame(&a, after, "");
                    let r = Site::review_pixels(&m, SLOT, &s, &a, after).unwrap();
                    assert!(stable(refs.get_or_insert(r.clone()), &r));
                    counts = Site::read_counts(&m, SLOT, 1, &s).unwrap();
                }
                if !after {
                    job.pending(&a.cells, remove, key(2), &counts).unwrap();
                    drop(job);
                    assert!(resume(&binding).is_err());
                    let bytes = std::fs::read(&path).unwrap();
                    let end = bytes[..bytes.len() - 1]
                        .iter()
                        .rposition(|b| *b == b'\n')
                        .unwrap()
                        + 1;
                    std::fs::write(&path, &bytes[..end]).unwrap();
                    job = resume(&binding).unwrap();
                    job.pending(&a.cells, remove, key(2), &counts).unwrap();
                } else {
                    assert!(job.confirm(key(2), counts.clone()).is_err());
                    job.confirm(key(6), counts).unwrap();
                }
            }
            assert_eq!(job.owned().contains(&CELL), !remove);
        }
        job.finish(&[20]).unwrap();
        drop(job);
        assert!(resume(&binding).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
#[test]
fn wrong_pixels_stop() {
    let m = memory();
    let mut a = Aim {
        pose: Pose::Front(Dir::Away),
        remove: false,
        cells: vec![CELL],
    };
    for bad in ["red", "replace", "blocked", "neighbor", "layer"] {
        assert!(
            Site::review_pixels(&m, SLOT, &frame(&a, false, bad), &a, false).is_err(),
            "{bad}"
        );
    }
    a.pose = Pose::Float(AT, Hang::Over);
    a.cells = air::cover(AT, air::Size::Four, air::Tilt::Flat);
    for after in [false, true] {
        Site::review_pixels(&m, SLOT, &frame(&a, after, ""), &a, after).unwrap();
    }
    a.cells = air::cover(AT, air::Size::Nine, air::Tilt::Flat);
    for after in [false, true] {
        Site::review_pixels(&m, SLOT, &frame(&a, after, ""), &a, after).unwrap();
    }
    assert!(Site::review_pixels(&m, SLOT, &frame(&a, true, "missing"), &a, true).is_err());
}

#[test]
fn repair_exclusive_front() {
    let m = memory();
    for remove in [true, false] {
        for d in Dir::ALL {
            let a = Aim {
                pose: Pose::Front(d),
                cells: vec![CELL],
                remove,
            };
            Site::review_pixels(&m, SLOT, &frame(&a, false, ""), &a, false).unwrap();
            for other in Dir::ALL.into_iter().filter(|v| *v != d) {
                let s = frame(&a, false, &format!("also:{}", other as usize));
                assert!(
                    Site::review_pixels(&m, SLOT, &s, &a, false).is_err(),
                    "{d:?} {other:?}"
                );
            }
        }
    }
}

pub(crate) fn flight_memory() -> Memory {
    let mut m = memory();
    let mut c = base(20, 1);
    c.fill(1630, 1018, 190, 38, [245; 3]);
    c.fill(1740, 1024, 70, 20, [40; 3]);
    let shot = c.shot();
    m.learn_text("float", shot.ability_text());
    m.learn_text("human", shot.hint_text());
    let mut c = Canvas::new();
    dialog(&mut c, 1, true);
    m.learn_land(&c.shot()).unwrap();
    m
}
#[test]
fn repair_ability_requires_negative_sample() {
    let good = flight_memory();
    good.validate(true, true).unwrap();
    for dx in [0, 1, 2, 10] {
        let mut m = good.clone();
        let mut c = base(20, 1);
        c.fill(1630, 1018, 190, 38, [245; 3]);
        c.fill(1635 + dx, 1024, 70, 20, [40; 3]);
        m.learn_text("float", c.shot().ability_text());
        for (fly, remove) in [(true, false), (true, true), (false, true)] {
            assert!(m.validate(fly, remove).is_err());
        }
    }
    let mut v = serde_json::to_value(&good).unwrap();
    v["texts"].as_object_mut().unwrap().remove("crush");
    assert!(
        serde_json::from_value::<Memory>(v)
            .unwrap()
            .validate(true, false)
            .is_err()
    );
}

#[test]
fn repair_competitor_must_be_clearly_absent() {
    let mut m = memory();
    let a = Aim {
        pose: Pose::Front(Dir::Away),
        remove: true,
        cells: vec![CELL],
    };
    for x in [680, 750] {
        for color in [[255, 0, 0], [255, 0, 255]] {
            let mut c = scene(&a, false, "", 20);
            c.fill(x, 496, 1, 1, color);
            assert!(Site::review_pixels(&m, SLOT, &c.shot(), &a, false).is_err());
        }
    }
    let mut c = scene(&a, false, "also:1", 20);
    c.fill(750, 496, 1, 1, [145; 3]); // 峰值仍强，但不再是合法中心色。
    assert!(Site::review_pixels(&m, SLOT, &c.shot(), &a, false).is_err());
    m.target.as_mut().unwrap().front_offsets.as_mut().unwrap()[1] = [-600, 0];
    assert!(Site::review_pixels(&m, SLOT, &frame(&a, false, ""), &a, false).is_err());
}
#[test]
fn repair_ability_thresholds() {
    let sample = |x, n| {
        let mut c = Canvas::new();
        for i in 0..n {
            c.fill(x + i % 10, 1024 + i / 10, 1, 1, [40; 3]);
        }
        c.shot().ability_text()
    };
    let mut m = flight_memory();
    m.learn_text("crush", sample(1650, 100));
    m.learn_text("float", sample(1750, 100));
    for n in [54, 55, 69, 70, 100] {
        assert_eq!(m.can_float(&sample(1750, n)), n >= 70);
        let mut candidate = m.clone();
        assert_eq!(
            candidate.learn_ability("float", sample(1650, n)).is_ok(),
            n < 55
        );
    }
    let mut c = Canvas::new();
    c.fill(1630, 1018, 190, 3, [50; 3]);
    m.learn_text("float", c.shot().ability_text());
    assert!(m.validate(true, false).is_err());
}

/// 议题 #97：标定按施工模式分开。飘浮搭建只要采集延迟一项；正常形态、飘浮拆除缺了各自的
/// 视角就不能启动；旧格式的文件原样可读。
#[test]
fn repair_calibration_is_checked_per_mode() {
    let only: TargetCalib = serde_json::from_str(r#"{"latency_ms": 400}"#).unwrap();
    only.validate(Need::Written).unwrap();
    only.validate(Need::FlyBuild).unwrap();
    assert!(
        only.validate(Need::Normal)
            .unwrap_err()
            .contains("正常形态")
    );
    assert!(
        only.validate(Need::FlyRemove)
            .unwrap_err()
            .contains("float")
    );
    // 只写了一部分：写了的要有效，缺的只挡住用得到它的命令。
    let mut part = calibration();
    part.float = None;
    part.validate(Need::Normal).unwrap();
    assert!(part.validate(Need::FlyRemove).is_err());
    part.front_offsets = None;
    assert!(part.validate(Need::Written).is_err());
    // 旧格式四个视角都写，各种命令都够用。
    let old: TargetCalib =
        serde_json::from_str(&serde_json::to_string(&calibration()).unwrap()).unwrap();
    for need in [Need::Written, Need::Normal, Need::FlyBuild, Need::FlyRemove] {
        old.validate(need).unwrap();
    }
    // 延迟必填，未知字段照旧拒绝。
    assert!(serde_json::from_str::<TargetCalib>("{}").is_err());
    assert!(serde_json::from_str::<TargetCalib>(r#"{"latency_ms": 400, "extra": 1}"#).is_err());
    assert!(
        serde_json::from_str::<TargetCalib>(r#"{"latency_ms": 100}"#)
            .unwrap()
            .validate(Need::Written)
            .is_err()
    );

    let mut m = flight_memory();
    m.target = Some(only);
    m.validate(true, false).unwrap();
    assert!(m.validate(true, true).unwrap_err().contains("float"));
    assert!(m.validate(false, false).unwrap_err().contains("正常形态"));
    assert!(m.validate(false, true).is_err());
}

/// 议题 #97：第一份标定素材要能用仓库里的程序采到。只拍照的飘浮采集不要求准星标定、
/// 块数字样和放置模式样本，起飞与落地的确认一项不少；施工命令不因此放宽。
#[test]
fn repair_capture_bootstraps_without_target_calibration() {
    let full = flight_memory();
    let mut v = serde_json::to_value(&full).unwrap();
    v.as_object_mut().unwrap().remove("target");
    for name in ["size1", "size4", "size9", "place_mode", "replace_mode"] {
        v["texts"].as_object_mut().unwrap().remove(name);
    }
    let bare: Memory = serde_json::from_value(v.clone()).unwrap();
    bare.validate_capture().unwrap();
    for (fly, remove) in [(true, false), (true, true), (false, false), (false, true)] {
        assert!(bare.validate(fly, remove).is_err(), "{fly} {remove}");
    }
    // 认不出电磁飘浮、正常形态或解除变身的确认框，采集也不能起飞。
    for name in ["float", "crush", "human", "land_dialog"] {
        let mut v = v.clone();
        v["texts"].as_object_mut().unwrap().remove(name);
        let m: Memory = serde_json::from_value(v).unwrap();
        assert!(m.validate_capture().is_err(), "{name}");
    }
    let mut v = v.clone();
    v["digits"].as_object_mut().unwrap().remove("7");
    assert!(
        serde_json::from_value::<Memory>(v)
            .unwrap()
            .validate_capture()
            .is_err()
    );
    // 施工要有放置模式的正反两个样本，只学了一个不行。
    for name in ["place_mode", "replace_mode"] {
        let mut v = serde_json::to_value(&full).unwrap();
        v["texts"].as_object_mut().unwrap().remove(name);
        let m: Memory = serde_json::from_value(v).unwrap();
        assert!(m.validate(true, false).is_err(), "{name}");
    }
    full.validate(true, false).unwrap();
}

/// 复审必改 4：标定里写坏的样本要在开设备之前拒绝，不能等起飞以后才认不出来。
/// 三档块数的样本互相分不开时 `size` 恒为 `None`，起飞后切块数必停；确认框、正常形态的样本
/// 尺寸不对时运行中一概认不出，落地按 B 之后不会按 A，也确认不了恢复人形。
#[test]
fn repair_broken_samples_are_refused_before_takeoff() {
    let good = flight_memory();
    good.validate(true, false).unwrap();
    good.validate_capture().unwrap();
    let with = |change: &dyn Fn(&mut serde_json::Value)| -> Memory {
        let mut v = serde_json::to_value(&good).unwrap();
        change(&mut v["texts"]);
        serde_json::from_value(v).unwrap()
    };
    // 同一份样本填进三档块数，或者其中两档相同。
    for same in [["size4", "size9"].as_slice(), &["size4"], &["size9"]] {
        let m = with(&|t| {
            for name in same {
                t[*name] = t["size1"].clone();
            }
        });
        let err = m.validate(true, false).unwrap_err();
        assert!(err.contains("size"), "{same:?}: {err}");
        // 只拍照的采集不认块数，不受影响。
        m.validate_capture().unwrap();
    }
    // 宽度对、总点数不对（高度坏了），或宽高都不对：笔画数量仍在合法范围内。
    let broken = |width: usize, len: usize, ink: usize| {
        let bits: Vec<bool> = (0..len).map(|i| i < ink).collect();
        serde_json::json!({ "width": width, "bits": bits })
    };
    for (name, mask) in [
        ("land_dialog", broken(520, 5200, 500)),
        ("human", broken(100, 3600, 200)),
        ("human", broken(450, 450 * 35, 200)),
        ("float", broken(190, 190 * 30, 200)),
        ("size1", broken(32, 32 * 31, 100)),
    ] {
        let m = with(&|t| t[name] = mask.clone());
        assert!(m.validate(true, false).is_err(), "{name}");
        if name != "size1" {
            assert!(m.validate_capture().is_err(), "{name}");
        }
    }
}

/// 解除变身的确认框，颜色与位置按实机画面：底部蓝色面板上一行白字提问，右侧选框里“是”“否”
/// 两行。`ask` 决定提问那行字的样子，`yes` 为选中“是”。四周是什么由调用方先画好。
pub(crate) fn dialog(c: &mut Canvas, ask: u32, yes: bool) {
    c.fill(350, 880, 1210, 200, [62, 68, 182]);
    for k in 0..12u32 {
        for j in 0..5u32 {
            let h = ask
                .wrapping_mul(2_654_435_761)
                .wrapping_add(k * 97 + j * 31)
                .wrapping_mul(2_246_822_519)
                >> 13;
            match h % 3 {
                0 => {}
                1 => c.fill(436 + 38 * k, 912 + 8 * j, 30, 4, [255; 3]),
                _ => c.fill(436 + 38 * k + 6 * j, 912, 4, 36, [255; 3]),
            }
        }
    }
    let (lit, plain) = ([254, 243, 27], [236, 240, 243]);
    c.fill(1270, 602, 275, 228, [247, 248, 243]);
    c.fill(1305, 635, 210, 75, if yes { lit } else { plain });
    c.fill(1305, 725, 210, 75, if yes { plain } else { lit });
    c.fill(1340, 655, 35, 35, [107, 72, 0]);
    c.fill(1340, 745, 35, 35, [52, 54, 59]);
}
/// 确认框后面的场景：室内是深色墙板，场地上是亮的草地或木栅栏。
fn backdrop(kind: u32) -> Canvas {
    let mut c = Canvas::new();
    match kind {
        0 => {
            c.fill(0, 0, WIDTH, HEIGHT, [95, 90, 120]);
            for x in (1150..1700).step_by(220) {
                c.fill(x, 400, 12, 500, [60, 55, 80]);
            }
        }
        1 => {
            c.fill(0, 0, WIDTH, HEIGHT, [150, 205, 70]);
            for y in (420..880).step_by(90) {
                c.fill(1100, y, 700, 30, [120, 175, 60]);
            }
        }
        _ => {
            c.fill(0, 0, WIDTH, HEIGHT, [185, 140, 95]);
            for x in (1200..1700).step_by(60) {
                c.fill(x, 380, 8, 520, [110, 80, 60]);
            }
        }
    }
    c
}
/// 实机发现：室内学的解除变身确认框，到场地上不认，落不了地，角色留在空中耗能量。
/// 旧样本取的是选框周围一片区域里的深色，学进去的大半是背景。
#[test]
fn repair_land_dialog_ignores_background() {
    let shot = |kind, ask, yes| {
        let mut c = backdrop(kind);
        dialog(&mut c, ask, yes);
        c.shot()
    };
    let mut m = Memory::default();
    m.learn_land(&shot(0, 1, true)).unwrap();
    // 同一份样本在室内、草地、木栅栏前都认得出。
    for kind in 0..3 {
        assert!(m.asks_to_land(&shot(kind, 1, true)), "背景 {kind}");
    }
    for kind in 0..3 {
        // 别的提问配同样的“是/否”，不是解除变身。
        assert!(!m.asks_to_land(&shot(kind, 2, true)), "别的提问 {kind}");
        // 选中的是“否”。
        assert!(!m.asks_to_land(&shot(kind, 1, false)), "选中否 {kind}");
        // 没有确认框。
        assert!(!m.asks_to_land(&backdrop(kind).shot()), "没有确认框 {kind}");
        // 只有选框、底部没有提问的面板。
        let mut c = backdrop(kind);
        dialog(&mut c, 1, true);
        c.fill(350, 880, 1210, 200, [245; 3]);
        assert!(!m.asks_to_land(&c.shot()), "没有面板 {kind}");
    }
    // 旧版样本取的是选框周围 360×180 的一片，尺寸对不上，启动前就要求重学。
    let mut old = flight_memory();
    old.validate_capture().unwrap();
    old.validate(true, false).unwrap();
    let bits: Vec<bool> = (0..360 * 180).map(|i| i % 4 == 0).collect();
    let stale = serde_json::json!({ "width": 360, "bits": bits });
    old.learn_text("land_dialog", serde_json::from_value(stale).unwrap());
    for err in [old.validate_capture(), old.validate(true, false)] {
        assert!(err.unwrap_err().contains("land_dialog"));
    }
    assert!(!old.asks_to_land(&shot(0, 1, true)));
    // 没有选中“是”、或画面上没有提问，都不能学。
    assert!(Memory::default().learn_land(&shot(1, 1, false)).is_err());
    let mut c = backdrop(1);
    dialog(&mut c, 1, true);
    c.fill(350, 880, 1210, 200, [150, 205, 70]);
    assert!(Memory::default().learn_land(&c.shot()).is_err());
}

/// 实机发现：真实的替换模式样本学进去之后，真实的普通放置画面反而认不出。旧判据拿整行字
/// 按纯白取笔画再比重合率，同一行字换个背景只有一半重合；两种模式又共用“更改模式：”五个字。
#[test]
fn repair_mode_row_is_read_by_its_strokes() {
    const GROUNDS: [[u8; 3]; 3] = [[120, 70, 40], [255, 248, 190], [150, 205, 70]];
    let shot = |ground: [u8; 3], word: u32, zl: bool, edge: u8, drop: Option<u32>| {
        let mut c = base(20, 1);
        c.fill(700, 1012, 620, 56, ground);
        // 雨滴是白色的一竖条，落在字后面。
        if let Some(x) = drop {
            c.fill(x, 1012, 10, 56, [250; 3]);
        }
        mode_row(&mut c, word, zl, edge);
        c.shot()
    };
    let mut m = Memory::default();
    m.learn_mode(TEXT_PLACE, &shot(GROUNDS[0], 0, true, 244, None))
        .unwrap();
    m.learn_mode(TEXT_REPLACE, &shot(GROUNDS[0], 1, true, 244, None))
        .unwrap();
    for ground in GROUNDS {
        for edge in [226, 236, 244] {
            // 普通放置：换背景、笔画边缘忽明忽暗都认得出。
            assert!(
                m.places(&shot(ground, 0, true, edge, None)),
                "{ground:?} {edge}"
            );
            // 替换模式、没按住 ZL：一律不认。
            assert!(
                !m.places(&shot(ground, 1, true, edge, None)),
                "{ground:?} {edge}"
            );
            for word in 0..2 {
                assert!(!m.places(&shot(ground, word, false, edge, None)));
            }
        }
        // 一滴雨盖住哪一段都不改变结论。
        for x in (1044..1240).step_by(7) {
            assert!(m.places(&shot(ground, 0, true, 236, Some(x))), "雨 {x}");
            assert!(!m.places(&shot(ground, 1, true, 236, Some(x))), "雨 {x}");
        }
    }
    // 背景一片白、字被盖住，看不清就不认。
    assert!(!m.places(&shot([250; 3], 0, true, 244, None)));
    let mut c = base(20, 1);
    c.fill(700, 1012, 620, 56, GROUNDS[0]);
    mode_row(&mut c, 0, true, 244);
    c.fill(1180, 1012, 70, 56, [250; 3]);
    assert!(!m.places(&c.shot()));
    // 两个样本是同一个词、或样本上看不到字，学不进去。
    let mut same = m.clone();
    assert!(
        same.learn_mode(TEXT_REPLACE, &shot(GROUNDS[2], 0, true, 244, None))
            .is_err()
    );
    assert!(
        Memory::default()
            .learn_mode(TEXT_PLACE, &base(20, 1).shot())
            .is_err()
    );
    // 误拿没按住 ZL 的画面当样本：字不在那里，和另一个样本的前一段对不上，学不进去。
    for (name, word) in [(TEXT_PLACE, 0), (TEXT_REPLACE, 1)] {
        let mut wrong = m.clone();
        assert!(
            wrong
                .learn_mode(name, &shot(GROUNDS[0], word, false, 244, None))
                .is_err()
        );
    }
}

/// 实机：提示行后面是晒亮的沙面，三个通道都过了“白”的门槛，字就和背景糊成一片，普通放置
/// 认不出来。沙面偏黄、字不带颜色，分得开。放宽的只是取字的办法：同一片沙面上替换模式、
/// 没按住 ZL 的照样不认，背景真是白的也照样不认。
#[test]
fn repair_mode_row_is_read_over_sunlit_sand() {
    let m = memory();
    let shot = |ground: [u8; 3], word: u32, zl: bool, drop: Option<u32>| {
        let mut c = base(20, 1);
        c.fill(700, 1012, 620, 56, ground);
        if let Some(x) = drop {
            c.fill(x, 1012, 10, 56, [250; 3]);
        }
        mode_row(&mut c, word, zl, 244);
        c.shot()
    };
    for sand in [[250, 240, 210], [255, 245, 215], [240, 230, 207]] {
        assert!(m.places(&shot(sand, 0, true, None)), "{sand:?}");
        assert!(!m.places(&shot(sand, 1, true, None)), "{sand:?}");
        for word in 0..2 {
            assert!(!m.places(&shot(sand, word, false, None)), "{sand:?}");
        }
        for x in (1044..1240).step_by(7) {
            assert!(!m.places(&shot(sand, 1, true, Some(x))), "{sand:?} 雨 {x}");
        }
    }
    // 两种写法的笔画都亮着：看着像普通放置，也像替换，不认。
    let mut c = base(20, 1);
    c.fill(700, 1012, 620, 56, [250, 240, 210]);
    mode_row(&mut c, 0, true, 244);
    for x in [1186, 1212] {
        for (dx, y, w, h) in [
            (6, 1034, 14, 2),
            (6, 1044, 14, 2),
            (17, 1030, 2, 20),
            (9, 1030, 2, 8),
        ] {
            c.fill(x + dx, y, w, h, [252; 3]);
        }
    }
    assert!(!m.places(&c.shot()), "两种写法都亮着");
    for white in [[250, 250, 250], [250, 245, 225]] {
        for word in 0..2 {
            assert!(!m.places(&shot(white, word, true, None)), "{white:?}");
        }
    }
}

/// 实机：方块图标的底边会伸进数字窗的上沿，一碰到就报读不出数量。清掉它，剩下的笔画够写
/// 一个数字就照常认；数字自己连到了边上、整笔都被清掉的，不能当成空白或别的数。
#[test]
fn repair_count_is_read_under_the_icon_edge() {
    let m = memory();
    let x = 480 + 107 * SLOT + 7;
    for n in [13, 20, 68] {
        let mut c = base(n, 1);
        c.fill(x, 958, 20, 7, [60; 3]);
        assert_eq!(m.read(&c.shot().count_glyphs(SLOT)), Some(n), "{n}");
        // 十位从上到下连成一条，连着窗口的上沿：原来那一位没了。
        let mut c = base(n, 1);
        c.fill(x, 958, 20, 30, [60; 3]);
        assert_eq!(m.read(&c.shot().count_glyphs(SLOT)), None, "{n}");
    }
}

/// 有纹理的地面，往右下挪 `(dx, dy)` 像素；`extra` 是画面上另外多出来的东西。
fn scenery(dx: i32, dy: i32, extra: &[(u32, u32, u32, u32)]) -> crate::sight::Thumb {
    ground(dx, dy, extra, 150)
}
/// 同上，地面的明暗只差 `depth` 级；夜里只有一二十级。
fn ground(dx: i32, dy: i32, extra: &[(u32, u32, u32, u32)], depth: i32) -> crate::sight::Thumb {
    let mut c = Canvas::new();
    if depth < 150 {
        c.fill(0, 0, 1920, 1080, [40; 3]);
    }
    for i in 0..220 {
        let (x, y) = (220 + i * i * 53 % 1400 + dx, 180 + i * 97 % 620 + dy);
        let shade = (40 + i * 37 % depth) as u8;
        c.fill(x as u32, y as u32, 70, 50, [shade; 3]);
    }
    for &(x, y, w, h) in extra {
        c.fill(x, y, w, h, [225, 200, 120]);
    }
    c.shot().thumb()
}

/// 放一块之后画面上本来就多出东西，不能因此说“镜头动了”；镜头真的动了两个缩略像素以上，
/// 或画面没有纹理、看不出动没动，不能说“没动”。
#[test]
fn repair_a_new_block_is_not_a_camera_move() {
    let was = scenery(0, 0, &[]);
    for extra in [&[(880, 380, 260, 260)][..], &[(0, 112, 520, 200)][..]] {
        assert!(scenery(0, 0, extra).still(&was), "{extra:?}");
        assert!(was.still(&scenery(0, 0, extra)), "{extra:?}");
    }
    for (dx, dy) in [(0, 0), (8, 0), (0, -8), (4, 3)] {
        assert!(
            scenery(dx, dy, &[(880, 380, 260, 260)]).still(&was),
            "{dx} {dy}"
        );
    }
    for (dx, dy) in [(16, 0), (0, 16), (-24, 8), (80, 0), (0, -64)] {
        for extra in [&[][..], &[(880, 380, 260, 260)][..]] {
            assert!(!scenery(dx, dy, extra).still(&was), "{dx} {dy} {extra:?}");
        }
    }
    let blank = Canvas::new().shot().thumb();
    assert!(!blank.still(&blank) && !blank.still(&was) && !was.still(&blank));
}

/// 实机：左上角弹出写着地名的横幅，钉在屏幕上不跟着背景走。横幅出没时背景走了多少仍要量得准。
#[test]
fn repair_a_banner_does_not_disturb_the_shift() {
    let banner = (0, 112, 520, 200);
    let was = scenery(0, 0, &[banner]);
    for (dx, dy) in [(0, 0), (200, 0), (0, -160), (-200, 8)] {
        for now in [scenery(dx, dy, &[]), scenery(dx, dy, &[banner])] {
            assert_eq!(now.shift(&was), Some((dx / 8, dy / 8)), "{dx} {dy}");
        }
    }
    // 夜里地面只剩淡淡的起伏，亮横幅就成了画面上最显眼的东西。
    let was = ground(0, 0, &[banner], 40);
    for (dx, dy) in [(0, 0), (80, 0), (0, -80), (-200, 8)] {
        for now in [ground(dx, dy, &[], 40), ground(dx, dy, &[banner], 40)] {
            assert_eq!(now.shift(&was), Some((dx / 8, dy / 8)), "夜里 {dx} {dy}");
        }
    }
    // 地面淡得看不出起伏：横幅一直钉在那里，不能拿它当纹理，说成“没动”。修复前走了一整格
    // 也说没动。
    for depth in [12, 20] {
        let was = ground(0, 0, &[banner], depth);
        for (dx, dy) in [(0, 0), (200, 0), (-200, 8)] {
            let now = ground(dx, dy, &[banner], depth);
            assert!(!now.still(&was), "{depth} {dx} {dy}");
            assert_eq!(now.shift(&was), None, "{depth} {dx} {dy}");
        }
    }
}

/// 评审必改 5：只拍照的飘浮采集也要起飞、读库存、落地，这几样标定得和施工命令查得一样严。
/// 原先只看“有没有这一项”：空白的数字、全亮或全空的 human、写坏的准星标定都放行。
/// 另外，两张空白互相比较算“完全相同”，空白样本会把没有字的画面认成学过的文字。
#[test]
fn repair_capture_checks_what_it_relies_on() {
    let good = flight_memory();
    good.validate_capture().unwrap();
    let texts = serde_json::to_value(&good).unwrap();
    // 同样大小、全空或全亮的小图。
    let flat = |m: &serde_json::Value, lit: bool| json!({ "width": m["width"], "bits": vec![lit; m["bits"].as_array().unwrap().len()] });
    let broken = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut v = texts.clone();
        edit(&mut v);
        serde_json::from_value::<Memory>(v).unwrap()
    };
    let human = &texts["texts"]["human"];
    let cases: [(&str, Memory, &str); 6] = [
        (
            "空白的数字",
            broken(&|v| v["digits"]["3"] = flat(&texts["digits"]["3"], false)),
            "数字",
        ),
        (
            "十个数字是同一个样子",
            broken(&|v| {
                for d in 0..10 {
                    v["digits"][d.to_string()] = texts["digits"]["1"].clone();
                }
            }),
            "数字",
        ),
        (
            "全空的 human",
            broken(&|v| v["texts"]["human"] = flat(human, false)),
            "human",
        ),
        (
            "全亮的 human",
            broken(&|v| v["texts"]["human"] = flat(human, true)),
            "human",
        ),
        (
            "空白的确认框样本",
            broken(&|v| v["texts"]["land_dialog"] = flat(&texts["texts"]["land_dialog"], false)),
            "land_dialog",
        ),
        (
            "写坏的准星标定",
            broken(&|v| v["target"] = json!({ "latency_ms": 100 })),
            "延迟",
        ),
    ];
    for (name, m, why) in &cases {
        let err = m.validate_capture().expect_err(name);
        assert!(err.contains(why), "{name}: {err}");
    }
    // 全亮的 human 放进来的后果：一片发白、没有字的提示行会被当成“正常形态”。
    let glare = serde_json::from_value(flat(human, true)).unwrap();
    assert_eq!(cases[3].1.shows("human", &glare), Some(true));
    // 空白的确认框样本即便进了内存也不起作用：“是”的位置是黄的、底部没有提问，不算确认框，
    // 落地时不会因此按 A。
    let mut c = backdrop(1);
    dialog(&mut c, 1, true);
    c.fill(350, 880, 1210, 200, [150, 205, 70]);
    let bare = c.shot();
    assert!(bare.yes_chosen());
    assert!(!cases[4].1.asks_to_land(&bare));
    // 空白对空白不算认出了文字。
    let blank: crate::sight::Mask = serde_json::from_value(flat(human, false)).unwrap();
    let mut m = Memory::default();
    m.learn_text("x", blank.clone());
    assert_eq!(m.is_text("x", &blank), Some(false));
    // 没有写准星标定照旧可以采集。
    broken(&|v| {
        v.as_object_mut().unwrap().remove("target");
    })
    .validate_capture()
    .unwrap();
}
