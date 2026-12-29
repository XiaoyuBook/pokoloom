use super::*;
use crate::{
    plan::Dir,
    record::{Cells, Header, Record, Step},
    run::Site,
    sight::{HEIGHT, Memory, WIDTH},
};
use serde_json::json;
#[path = "../tests/support/mod.rs"]
mod sample;
use sample::{Canvas, SLOT, taught};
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
        normal_front: v.clone(),
        front_offsets: [[0, 0], [150, 0], [0, 150], [-150, 0]],
        normal_under: View {
            after_place: [0, 80],
            after_break: [0, -80],
            ..v.clone()
        },
        float: View {
            origin: [0, 0],
            ..v
        },
        latency_ms: 400,
    }
}
fn base(count: u32, size: u32) -> Canvas {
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
    let cal = calibration();
    let mut c = base(
        if a.remove == after { 20 } else { 19 },
        a.cells.len() as u32,
    );
    let v = match a.pose {
        Pose::Float(..) => &cal.float,
        Pose::Under => &cal.normal_under,
        _ => &cal.normal_front,
    };
    let body = base(20, 1).shot().floater().unwrap();
    for (i, &cell) in a.cells.iter().enumerate() {
        let mut p = v.origin;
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
    c.shot()
}
fn memory() -> Memory {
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
    a.cells = air::cover(AT, air::Size::Nine, air::Tilt::Flat);
    for after in [false, true] {
        Site::review_pixels(&m, SLOT, &frame(&a, after, ""), &a, after).unwrap();
    }
    assert!(Site::review_pixels(&m, SLOT, &frame(&a, true, "missing"), &a, true).is_err());
}
