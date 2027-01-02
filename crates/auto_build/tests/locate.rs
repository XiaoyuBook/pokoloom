//! 用程序画出的俯视场地核对自动定位，不含任何游戏画面。

use auto_build::{
    field::Field,
    locate::{Match, Scene, confirm, judge, look, outlook, overhead, recheck},
    plan::{Cell, Column},
    sight::{HEIGHT, Shot, WIDTH},
};
use std::collections::BTreeSet;

#[path = "support/view.rs"]
mod view;
use view::{SITE, View, site};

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

/// 6×4 的房子，近侧左角在场地 (-1,-2)，只有四面墙，搭到四层。
fn house() -> BTreeSet<Cell> {
    let mut out = BTreeSet::new();
    for (x, z) in (0..6).flat_map(|x| (0..4).map(move |z| (x, z))) {
        if x == 0 || x == 5 || z == 0 || z == 3 {
            out.extend((0..4).map(|y| Cell {
                x: x - 1,
                y,
                z: z - 2,
            }));
        }
    }
    out
}

/// 影子或落叶盖住的格，颜色看反了。
fn shaded(view: &View, spoiled: &[Column]) -> Shot {
    let site = site();
    view.draw(&|c| site.get(&c).map(|path| path != &spoiled.contains(&c)))
}

fn from_above(shot: &Shot, blocks: &BTreeSet<Cell>, near: Column) -> Result<Match, String> {
    let field = Field::parse(SITE).unwrap();
    let scene = Scene {
        height: 4.0,
        ..Scene::grounded(&field, blocks)
    };
    overhead(shot, &scene, near, 6).map(|(m, _)| m)
}

fn touchdown(
    shot: &Shot,
    blocks: &BTreeSet<Cell>,
    account: Column,
    slack: i32,
) -> Result<Match, String> {
    let field = Field::parse(SITE).unwrap();
    let scene = Scene::grounded(&field, blocks);
    recheck(&scene, &look(shot, &scene)?, account, slack)
}

fn aloft(at: Column, blocks: BTreeSet<Cell>) -> View {
    View {
        height: 4.0,
        blocks,
        ..View::at(at.0 as f32, at.1 as f32)
    }
}

/// 贴地时把 (1,-5) 一带的成数拉到 92% 的两格，与实机被影子盖住时一样。
const SHADE: [Column; 2] = [(0, -6), (4, -5)];

/// 反例：房子搭到四层，从高处只看得见十几格地面，空场的下限把认对的也拦了。
#[test]
fn a_known_house_leaves_little_ground_but_enough_beside_the_account() {
    let shot = shoot(&aloft((1, -6), house()));
    for account in [(1, -6), (1, -7), (2, -6)] {
        let m = from_above(&shot, &house(), account).unwrap();
        assert_eq!(m.cell, (1, -6), "{account:?}");
        assert!(m.seen < 40.0, "{m}");
    }
    // 认出的格与记账隔着两格：看得见的这么少，不足以推翻记账。
    for account in [(3, -6), (1, -8), (2, -7)] {
        let why = from_above(&shot, &house(), account).unwrap_err();
        assert!(why.contains("太少"), "{account:?} {why}");
    }
}

/// 反例：真在 (1,-4) 时，高处最像的却是 (0,2)。看得见的地面少就是会这样，不能认。
#[test]
fn a_far_look_alike_over_a_house_is_refused() {
    for account in [(1, -4), (1, -5)] {
        from_above(&shoot(&aloft((1, -4), house())), &house(), account).unwrap_err();
    }
}

/// 没报给程序的房子不放宽：看得见的偏少正说明有东西挡着。
#[test]
fn an_undeclared_house_does_not_relax_anything() {
    let none = BTreeSet::new();
    let view = aloft((1, -5), house());
    if let Ok(m) = from_above(&shoot(&view), &none, (1, -5)) {
        panic!("不该认：{m}");
    }
    let low = shoot(&View {
        height: 0.0,
        ..view
    });
    touchdown(&low, &none, (1, -5), 1).unwrap_err();
    // 单看各项条件：地面只有 30 格、成数九成二，空场一律不认。
    let field = Field::parse(SITE).unwrap();
    let few = Match {
        cell: (3, -4),
        score: 28.0,
        square: 28.0,
        seen: 30.0,
        right: 27.6,
        path: 10.0,
        gap: 0.15,
        lean: (0.0, 0.0),
    };
    let (none, some) = (BTreeSet::new(), house());
    assert!(recheck(&Scene::grounded(&field, &none), &[few], (3, -4), 1).is_err());
    assert!(recheck(&Scene::grounded(&field, &some), &[few], (3, -4), 1).is_ok());
}

/// 高处成数九成出头：与记账相差不到一格才算数。
#[test]
fn a_shaded_view_from_above_only_confirms_the_account() {
    // 一条斜着的影子。
    let spoiled: Vec<Column> = (-1..9).map(|x| (x, 1 - x)).collect();
    let shot = shaded(&aloft((3, -4), BTreeSet::new()), &spoiled);
    let none = BTreeSet::new();
    let m = from_above(&shot, &none, (3, -4)).unwrap();
    assert!((0.9..0.935).contains(&(m.right / m.seen)), "{m}");
    assert!(m.cell.0 == 3 && (m.cell.1 + 4).abs() <= 1);
    for account in [(5, -4), (1, -4), (3, -7)] {
        from_above(&shot, &none, account).unwrap_err();
    }
}

/// 反例：影子盖住一片，贴地只有 92% 对得上，站对了也被拦下。
#[test]
fn a_shaded_touchdown_confirms_only_the_expected_cell() {
    let low = View {
        height: 0.0,
        ..aloft((1, -5), house())
    };
    let shot = shaded(&low, &SHADE);
    let m = touchdown(&shot, &house(), (1, -5), 0).unwrap();
    assert!(m.cell == (1, -5) && m.right / m.seen < 0.95, "{m}");
    // 高处认过的，前后左右差一格也算印证；差两格不算。
    assert_eq!(
        touchdown(&shot, &house(), (1, -4), 1).unwrap().cell,
        (1, -5)
    );
    for account in [(1, -3), (3, -5), (2, -4), (0, -6)] {
        touchdown(&shot, &house(), account, 1).unwrap_err();
    }
    // 照记账降下来的，差一格也不行。
    for account in [(1, -4), (1, -6), (0, -5), (2, -5)] {
        touchdown(&shot, &house(), account, 0).unwrap_err();
    }
}

/// 事先算的“看得见几格”要与画面实际比对的相符，才能拿来挑落脚格。
#[test]
fn the_outlook_matches_what_the_picture_shows() {
    let field = Field::parse(SITE).unwrap();
    for (cell, blocks) in [((3, -4), BTreeSet::new()), ((1, -5), house())] {
        let scene = Scene::grounded(&field, &blocks);
        let view = View {
            height: 0.0,
            ..aloft(cell, blocks.clone())
        };
        let m = judge(&scene, &look(&shoot(&view), &scene).unwrap()).unwrap();
        let (seen, path) = outlook(&scene, cell);
        assert!(
            (seen - m.seen).abs() < 4.0 && (path - m.path).abs() < 3.0,
            "{seen} {path} {m:?}"
        );
    }
}

/// 影子盖住这三格时，真在 (2,-7)，五格外的 (3,-4) 却只差 1.6 格。
const BLUR: [Column; 3] = [(1, -3), (2, -3), (3, -3)];

/// 反例：出门时被挤偏一格，实在 (2,-7)、记账 (1,-7)。远处一格分数接近，高处就不认，没机会补走。
#[test]
fn one_cell_off_is_recognised_although_a_far_cell_looks_alike() {
    let shot = shaded(&aloft((2, -7), house()), &BLUR);
    let m = from_above(&shot, &house(), (1, -7)).unwrap();
    assert_eq!(m.cell, (2, -7));
    // 最像的没有紧挨着记账，就不放宽。
    from_above(&shot, &house(), (1, -6)).unwrap_err();
}

/// 放宽只对远处的对手：站在两格正中，左右两格只差两三格，仍然说不准。
#[test]
fn between_two_cells_beside_the_account_nothing_is_recognised() {
    for bad in [&[][..], &[(0, -5), (0, -4)]] {
        let view = View {
            at: (1.55, -7.0),
            ..aloft((1, -7), house())
        };
        let why = from_above(&shaded(&view, bad), &house(), (1, -7)).unwrap_err();
        assert!(why.contains("也差不多"), "{why}");
    }
}

/// 认出的只能是真在的那一格（前后可差一格）：真在记账那格时不会认成别的格，把认左右全靠的
/// 几格颜色都弄反也不会；真在几格以外时，也不会被记账旁边的格顶替。
#[test]
fn the_account_never_turns_into_another_cell() {
    let edge = [(2, -6), (2, -3), (3, -5), (4, -3)];
    let mut views: Vec<(Column, Vec<Column>)> = vec![((1, -7), BLUR.to_vec())];
    views.extend((0..=edge.len()).map(|n| ((1, -7), edge[..n].to_vec())));
    for far in [(3, -4), (4, -4), (4, -5), (1, -3), (0, -4), (-1, -5)] {
        views.extend([(far, vec![]), (far, BLUR.to_vec())]);
    }
    let mut hits = 0;
    for (truth, bad) in views {
        let shot = shaded(&aloft(truth, house()), &bad);
        if let Ok(m) = from_above(&shot, &house(), (1, -7)) {
            hits += 1;
            assert!(
                m.cell.0 == truth.0 && (m.cell.1 - truth.1).abs() <= 1,
                "{truth:?} {bad:?} {m}"
            );
        }
    }
    assert!(hits >= 3, "{hits}");
}
