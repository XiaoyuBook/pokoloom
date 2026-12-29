//! 地面花样逐格重复时（游戏里的草地大致如此），垂直往下拍的照片在“两倍远”这类假高度上也对得上。
//! 性质：标为看清的格，高度必须对；读不准就不算看清。

use island_scan::{
    fit::{Area, Frame, solve},
    lens::Lens,
    read::{Trust, read_even_if},
    synth::World,
};

const BODY: f64 = 5.0;
const DOWN: Lens = Lens {
    focal: 1330.0,
    pitch: std::f64::consts::FRAC_PI_2,
    height: 11.0,
    yaw: 0.0,
};
const AREA: Area = Area {
    x0: -8,
    z0: -3,
    width: 20,
    depth: 20,
};
/// 两列、每列 6 张；三列、每列 8 张。
const TWO: (&[i32], i32) = (&[-1, 3], 6);
const THREE: (&[i32], i32) = (&[-1, 3, 7], 8);

/// 整片同高的草地。
fn plain(height: i32, tiled: bool) -> World {
    let mut world = World::flat(-40, -40, 90, 100);
    world.height.fill(height);
    world.tiled = tiled;
    world
}

/// 垂直往下、每两格一张。
fn shots(world: &World, lens: &Lens, (columns, rows): (&[i32], i32)) -> Vec<Frame> {
    let mut frames = vec![];
    for &x in columns {
        for k in 0..rows {
            let z = 1 + 2 * k;
            let (fx, fz) = (f64::from(x), f64::from(z));
            let photo = world.shoot(lens, (fx, fz - 0.65), Some((fx, fz, BODY)), (640, 360));
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    frames
}

/// 一片读下来：看清且对的格数，和看清却读错的格。
#[derive(Default)]
struct Tally {
    right: usize,
    wrong: Vec<String>,
}

/// 整批是否算对得上不在这里的性质里，所以不管它，只看有没有哪格被当成看清却读错。
fn tally(world: &World, frames: &[Frame], lens: &Lens, area: Area) -> Tally {
    let fit = solve(frames, Some((*lens, BODY))).unwrap();
    let reading = read_even_if(frames, &fit, area, true);
    let mut out = Tally::default();
    for (x, z) in area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        let truth = world.height_at(x, z).expect("在地形范围里");
        if c.height == truth {
            out.right += 1;
        } else {
            out.wrong
                .push(format!("({x},{z}) 应为 {truth} 读成 {}", c.height));
        }
    }
    out
}

/// 逐个高度各读一遍，返回看清且对的格数；有读错的就不通过。
fn sweep(
    name: &str,
    heights: impl IntoIterator<Item = i32>,
    route: (&[i32], i32),
    tiled: bool,
) -> Vec<(i32, usize)> {
    let (mut right, mut bad) = (vec![], vec![]);
    for h in heights {
        let world = plain(h, tiled);
        let t = tally(&world, &shots(&world, &DOWN, route), &DOWN, AREA);
        eprintln!(
            "{name} 地面 {h:+}：看清 {}，对 {}，错 {}  {}",
            t.right + t.wrong.len(),
            t.right,
            t.wrong.len(),
            t.wrong.first().map_or("", String::as_str)
        );
        right.push((h, t.right));
        if !t.wrong.is_empty() {
            bad.push((h, t.wrong.len()));
        }
    }
    assert!(
        bad.is_empty(),
        "{name}：看清却读错（地面高度，格数）：{bad:?}"
    );
    right
}

#[test]
fn raised_repeating_grass_is_never_misread_from_two_columns() {
    sweep("重复、两列", 0..=5, TWO, true);
}

#[test]
fn raised_repeating_grass_is_never_misread_from_three_columns() {
    sweep("重复、三列", 0..=5, THREE, true);
}

#[test]
fn lowered_repeating_grass_is_never_misread_from_two_columns() {
    sweep("重复、两列", (-12..=-1).rev(), TWO, true);
}

#[test]
fn lowered_repeating_grass_is_never_misread_from_three_columns() {
    sweep("重复、三列", (-12..=-1).rev(), THREE, true);
}

#[test]
fn grass_that_does_not_repeat_is_read_as_before_from_two_columns() {
    sweep("不重复、两列", -6..=5, TWO, false);
}

#[test]
fn grass_that_does_not_repeat_is_read_as_before_from_three_columns() {
    sweep("不重复、三列", -6..=5, THREE, false);
}
