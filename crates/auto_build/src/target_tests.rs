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
/// 飘浮持方块并按住 ZL 时的提示行：不再显示一次放几块，末尾是放置模式。
pub(crate) fn held(mut c: Canvas, replace: bool) -> Canvas {
    c.fill(986, 1024, 32, 32, [50; 3]);
    c.fill(1180, 1022, 80, 36, [50; 3]);
    if replace {
        c.fill(1060, 1044, 100, 6, [255; 3]);
        c.fill(1200, 1028, 20, 24, [255; 3]);
    } else {
        c.fill(1060, 1030, 60, 6, [255; 3]);
        c.fill(1140, 1030, 30, 20, [255; 3]);
    }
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
        m.learn_mode(name, held(base(20, 1), replace).shot().mode_text())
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
    m.learn_text("land_dialog", shot.ability_text());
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
