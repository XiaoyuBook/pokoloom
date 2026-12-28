//! 用程序画出的俯视场地核对自动定位，不含任何游戏画面。

use auto_build::{
    field::Field,
    locate::{Match, Scene, confirm, judge, look},
    plan::{Cell, Column},
    sight::{HEIGHT, Shot, WIDTH},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use vision_ops::pixel::RgbaImage;

const SITE: &str = include_str!("../../../examples/field_test_site.json");

/// 画面的样子。镜头数字照实机标定的抄一份，不引用被测代码，免得两边一起错。
#[derive(Clone)]
struct View {
    /// 角色站在哪里，可以不在整格上。
    at: (f32, f32),
    /// 角色中心在画面里的位置，1080p 像素。
    body: (f32, f32),
    pitch: f32,
    blocks: BTreeSet<Cell>,
    path: [u8; 3],
    grass: [u8; 3],
    pouch: bool,
    /// 帽兜的颜色。
    hood: [u8; 3],
}

impl View {
    fn at(x: f32, z: f32) -> Self {
        Self {
            at: (x, z),
            body: (960.0, 520.0),
            pitch: 0.75,
            blocks: BTreeSet::new(),
            path: [240, 210, 150],
            grass: [130, 210, 60],
            pouch: true,
            hood: [215, 185, 225],
        }
    }

    fn draw(&self, soil: &dyn Fn(Column) -> Option<bool>) -> Shot {
        let (focus, above, waist) = (1288.0, 3.935, 0.484);
        let (sin, cos) = self.pitch.sin_cos();
        // 画面上一点朝哪边看：右、下、深。
        let ray = |u: f32, v: f32| {
            let (a, b) = ((u - 960.0) / focus, (v - 540.0) / focus);
            [a, sin + b * cos, cos - b * sin]
        };
        // 镜头位置由角色该出现在哪里反推。
        let to = ray(self.body.0, self.body.1);
        let k = above / to[1];
        let eye = [self.at.0 - to[0] * k, above + waist, self.at.1 - to[2] * k];
        let color = |u: f32, v: f32| -> [u8; 3] {
            let d = ray(u, v);
            if d[1] <= 0.01 {
                return [120, 180, 220];
            }
            let far = eye[1] / d[1];
            for i in 0..240 {
                let t = far * i as f32 / 240.0;
                let p = [eye[0] + d[0] * t, eye[1] - d[1] * t, eye[2] + d[2] * t];
                let cell = Cell {
                    x: p[0].round() as i32,
                    y: p[1].floor() as i32,
                    z: p[2].round() as i32,
                };
                if self.blocks.contains(&cell) {
                    return [200, 190, 180];
                }
            }
            let (x, z) = (eye[0] + d[0] * far, eye[2] + d[2] * far);
            match soil((x.round() as i32, z.round() as i32)) {
                Some(true) => self.path,
                Some(false) => self.grass,
                None => [140, 140, 140],
            }
        };
        let mut px = vec![255u8; (WIDTH * HEIGHT * 4) as usize];
        let mut fill = |x: u32, y: u32, n: u32, [r, g, b]: [u8; 3]| {
            for y in y..(y + n).min(HEIGHT) {
                for x in x..(x + n).min(WIDTH) {
                    let i = ((y * WIDTH + x) * 4) as usize;
                    px[i..i + 3].copy_from_slice(&[r, g, b]);
                }
            }
        };
        // 标定用的中心比整个轮廓的正中低 3.5 个缩略像素。
        let middle = self.body.1 - 28.0;
        for y in (0..HEIGHT).step_by(8) {
            for x in (0..WIDTH).step_by(8) {
                let (u, v) = (x as f32 + 4.0, y as f32 + 4.0);
                let off = ((u - self.body.0) / 60.0).hypot((v - middle) / 60.0);
                let pouch = self.pouch && (864..1000).contains(&y) && (400..1520).contains(&x);
                let tone = if pouch {
                    [245, 245, 245]
                } else if off < 1.0 {
                    // 上面是帽兜，下面是浅蓝的身子。
                    if v < middle + 16.0 {
                        self.hood
                    } else {
                        [110, 180, 235]
                    }
                } else {
                    color(u, v)
                };
                fill(x, y, 8, tone);
            }
        }
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, px).unwrap()).unwrap()
    }
}

/// 直接从文件读各格是不是泥路，不经过被测的换算。
fn site() -> BTreeMap<Column, bool> {
    let json: Value = serde_json::from_str(SITE).unwrap();
    let rows = json["surface"].as_array().unwrap();
    let n = |k: &str| json["origin"][k].as_i64().unwrap() as i32;
    let (left, near) = (n("x"), n("z"));
    let mut out = BTreeMap::new();
    for (i, row) in rows.iter().rev().enumerate() {
        for (j, b) in row.as_str().unwrap().bytes().enumerate() {
            if b != b'?' {
                out.insert((left + j as i32, near + i as i32), b == b'p');
            }
        }
    }
    out
}

fn shoot(view: &View) -> Shot {
    let site = site();
    view.draw(&|c| site.get(&c).copied())
}

fn read(shot: &Shot, blocks: &BTreeSet<Cell>, given: Option<Column>) -> Result<Match, String> {
    let field = Field::parse(SITE).unwrap();
    let scene = Scene::grounded(&field, blocks);
    let all = look(shot, &scene)?;
    match given {
        Some(cell) => confirm(&field, &all, cell),
        None => judge(&scene, &all),
    }
}

fn found(view: &View) -> Result<Column, String> {
    read(&shoot(view), &BTreeSet::new(), None).map(|m| m.cell)
}

fn wall() -> BTreeSet<Cell> {
    let cells = (0..5).flat_map(|x| (0..3).map(move |y| Cell { x, y, z: 0 }));
    cells.collect()
}

/// 飞回场地常落在 z=-5，那几格也要认得出。
#[test]
fn each_usual_landing_cell_is_recognised() {
    for (x, z) in [
        (0, -5),
        (1, -5),
        (2, -5),
        (3, -5),
        (3, -4),
        (2, -6),
        (4, -2),
    ] {
        assert_eq!(found(&View::at(x as f32, z as f32)), Ok((x, z)));
    }
}

#[test]
fn dusk_and_night_colors_work_too() {
    for (path, grass) in [
        ([240, 150, 60], [140, 130, 20]),
        ([150, 120, 170], [40, 110, 130]),
    ] {
        let view = View {
            path,
            grass,
            ..View::at(2.0, -5.0)
        };
        assert_eq!(found(&view), Ok((2, -5)));
    }
}

/// 反例：日落前帽兜被照成白色，按颜色只剩身子边缘的蓝，实机上角色中心因此偏了 5 个像素，
/// 站在整格上也被说成没对齐。
#[test]
fn a_hood_bleached_by_the_low_sun_does_not_shift_the_character() {
    let plain = shoot(&View::at(3.0, -4.0));
    let bleached = shoot(&View {
        hood: [250, 245, 235],
        ..View::at(3.0, -4.0)
    });
    let (a, b) = (plain.floater().unwrap(), bleached.floater().unwrap());
    assert!((a.1 - b.1).abs() >= 3, "只按颜色找确实会偏：{a:?} {b:?}");
    assert_eq!(plain.floater_outline(), bleached.floater_outline());
    let none = BTreeSet::new();
    assert_eq!(read(&bleached, &none, None).unwrap().cell, (3, -4));
}

/// 反例：到处都是草地，哪一格都说得通，不能猜。
#[test]
fn ground_that_looks_the_same_everywhere_is_refused() {
    for soil in [Some(false), Some(true), None] {
        let shot = View::at(2.0, -5.0).draw(&|_| soil);
        read(&shot, &BTreeSet::new(), None).unwrap_err();
        read(&shot, &BTreeSet::new(), Some((2, -5))).unwrap_err();
    }
}

/// 反例：一条望不到头的直路，前后各格一模一样。
#[test]
fn a_straight_path_gives_no_depth_and_is_refused() {
    let row = |n: usize| vec!["gggggppggggg"; n];
    let field = serde_json::json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "直路", "anchor": {},
        "origin": {"x": 0, "z": 0}, "clear_layers": 3,
        "height": vec!["444444444444"; 24], "surface": row(24), "obstacles": []
    });
    let field = Field::parse(&field.to_string()).unwrap();
    let shot = View::at(5.0, 8.0).draw(&|(x, _)| Some(x == 5 || x == 6));
    let none = BTreeSet::new();
    let scene = Scene::grounded(&field, &none);
    let all = look(&shot, &scene).unwrap();
    assert_eq!(all[0].cell.0, 5, "左右仍分得出");
    judge(&scene, &all).unwrap_err();
}

/// 各条界线单独核对：其余都合格，只差一样也不认。
#[test]
fn every_limit_is_enforced_on_its_own() {
    let field = Field::parse(SITE).unwrap();
    let (none, some) = (BTreeSet::new(), wall());
    let scene = Scene::grounded(&field, &none);
    let good = Match {
        cell: (3, -4),
        score: 45.0,
        square: 45.0,
        seen: 50.0,
        right: 49.0,
        path: 15.0,
        gap: 0.15,
        lean: (0.1, -0.2),
    };
    let next = Match {
        cell: (3, -3),
        score: 41.0,
        square: 41.0,
        ..good
    };
    let ok = |a: Match, b: Match| judge(&scene, &[a, b]).is_ok();
    assert!(ok(good, next));
    assert!(
        !ok(
            good,
            Match {
                square: 43.0,
                ..next
            }
        ),
        "第二像的太近"
    );
    // 靠大偏差凑出来的高分不算数。
    assert!(ok(
        good,
        Match {
            score: 44.0,
            ..next
        }
    ));
    for (what, bad) in [
        (
            "地面太少",
            Match {
                seen: 38.0,
                right: 38.0,
                ..good
            },
        ),
        ("没有泥路", Match { path: 0.5, ..good }),
        ("颜色分不开", Match { gap: 0.05, ..good }),
        (
            "对不上",
            Match {
                right: 47.0,
                ..good
            },
        ),
        (
            "没对齐",
            Match {
                lean: (0.4, 0.0),
                ..good
            },
        ),
        (
            "没量过",
            Match {
                cell: (-5, -5),
                ..good
            },
        ),
        (
            "有草苗",
            Match {
                cell: (2, -3),
                ..good
            },
        ),
    ] {
        assert!(!ok(bad, next), "{what}");
    }
    // 场上的方块报给了程序，看得见的地面少些也认。
    let few = Match {
        seen: 30.0,
        right: 30.0,
        ..good
    };
    assert!(!ok(few, next));
    assert!(judge(&Scene::grounded(&field, &some), &[few, next]).is_ok());
    assert!(judge(&scene, &[]).is_err());
}

/// 反例：场地外的另一条路。
#[test]
fn ground_of_another_place_is_refused() {
    for (a, b) in [(3, 5), (4, 7), (2, 3)] {
        let shot = View::at(2.0, -5.0).draw(&|(x, z)| Some((x * a + z).rem_euclid(b) == 0));
        read(&shot, &BTreeSet::new(), None).unwrap_err();
    }
}

#[test]
fn standing_between_cells_is_refused() {
    for by in [(0.5, 0.0), (0.0, 0.5), (0.5, 0.5)] {
        let why = found(&View::at(2.0 + by.0, -5.0 + by.1));
        assert!(why.is_err(), "{by:?} {why:?}");
    }
}

/// 反例：镜头没调到施工用的俯角。
#[test]
fn a_wrong_camera_pose_is_refused() {
    for pitch in [0.45, 0.6, 0.95, 1.2] {
        let view = View {
            pitch,
            ..View::at(2.0, -5.0)
        };
        assert!(found(&view).is_err(), "{pitch}");
        assert!(read(&shoot(&view), &BTreeSet::new(), Some((2, -5))).is_err());
    }
}

/// 反例：实机连续后退之后角色落到画面下方，曾把 (4,-3) 认成 (4,-2)。
#[test]
fn a_character_far_from_its_resting_place_on_screen_is_refused() {
    let view = View {
        body: (960.0, 704.0),
        ..View::at(4.0, -3.0)
    };
    assert!(found(&view).unwrap_err().contains("偏离"));
}

#[test]
fn a_hidden_pouch_or_missing_character_is_refused() {
    let view = View {
        pouch: false,
        ..View::at(2.0, -5.0)
    };
    assert!(found(&view).unwrap_err().contains("随身栏"));
    let view = View {
        body: (200.0, 520.0),
        ..View::at(2.0, -5.0)
    };
    assert!(found(&view).unwrap_err().contains("找不到"));
}

#[test]
fn known_blocks_are_looked_around_and_never_mislead_when_unknown() {
    let view = View {
        blocks: wall(),
        ..View::at(3.0, -4.0)
    };
    let shot = shoot(&view);
    assert_eq!(read(&shot, &wall(), None).unwrap().cell, (3, -4));
    // 场上有墙却没告诉程序：可以不认，不能认错。
    if let Ok(m) = read(&shot, &BTreeSet::new(), None) {
        assert_eq!(m.cell, (3, -4));
    }
}

/// 草苗那格站得上去，但没法从那里开工，也不能说成旁边一格。
#[test]
fn a_taken_cell_is_named_but_refused() {
    let why = found(&View::at(2.0, -3.0)).unwrap_err();
    assert!(why.contains("(2, -3)") && why.contains("占着"), "{why}");
}

#[test]
fn a_given_start_must_match_the_picture() {
    let shot = shoot(&View::at(3.0, -4.0));
    let none = BTreeSet::new();
    assert_eq!(read(&shot, &none, Some((3, -4))).unwrap().cell, (3, -4));
    for wrong in [(2, -4), (4, -4), (3, -5), (3, -3), (0, 0)] {
        let why = read(&shot, &none, Some(wrong)).unwrap_err();
        assert!(why.contains("更像 (3, -4)"), "{wrong:?} {why}");
    }
}
