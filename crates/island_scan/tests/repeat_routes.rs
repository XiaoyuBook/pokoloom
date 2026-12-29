//! 地面花样逐格重复时（游戏里的草地大致如此），垂直往下拍的照片在“两倍远”这类假高度上也对得上。
//! 性质：标为看清的格，高度必须对；读不准就不算看清。
//! 每条测试另有“至少读对几格”的下限，防止靠把所有格都标没看清来过关。

use island_scan::{
    fit::{Area, Frame, solve},
    lens::Lens,
    read::{Trust, read_even_if},
    stereo::tune,
    synth::World,
};

const BODY: f64 = 5.0;
const DOWN: Lens = Lens {
    focal: 1330.0,
    pitch: std::f64::consts::FRAC_PI_2,
    height: 11.0,
    yaw: 0.0,
};

/// 站位：哪几列、每列几张；和读哪一片。
struct Route {
    columns: &'static [i32],
    rows: i32,
    area: Area,
}
const TWO: Route = Route {
    columns: &[-1, 3],
    rows: 6,
    area: Area {
        x0: -8,
        z0: -3,
        width: 20,
        depth: 20,
    },
};
/// 三列左右对称，只读东半边，省时间。
const THREE: Route = Route {
    columns: &[-1, 3, 7],
    rows: 8,
    area: Area {
        x0: 3,
        z0: -3,
        width: 13,
        depth: 22,
    },
};

/// 整片同高的草地。
fn plain(height: i32, tiled: bool) -> World {
    let mut world = World::flat(-40, -40, 90, 100);
    world.height.fill(height);
    world.tiled = tiled;
    world
}

/// 垂直往下、每两格一张。实际停的位置比记下的格各偏 `slide` 格以内（每张不同）。
fn shots(world: &World, route: &Route, slide: f64) -> Vec<Frame> {
    let mut frames = vec![];
    for &x in route.columns {
        for k in 0..route.rows {
            let z = 1 + 2 * k;
            let n = 8 + frames.len();
            let off = |m: usize| ((n * m % 11) as f64 / 5.0 - 1.0) * slide;
            let at = (f64::from(x) + off(7919), f64::from(z) + off(104_729));
            let photo = world.shoot(
                &DOWN,
                (at.0, at.1 - 0.65),
                Some((at.0, at.1, BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    frames
}

/// 读一片，返回看清且对的格数，和看清却读错的格。`tuned` 为真时先按花样细调（实际用的流程就是这样）。
///
/// 整批是否算对得上不在这里的性质里，所以不管它，只看有没有哪格被当成看清却读错。
fn tally(name: &str, world: &World, route: &Route, slide: f64, tuned: bool) -> (usize, usize) {
    let frames = shots(world, route, slide);
    let mut fit = solve(&frames, Some((DOWN, BODY))).unwrap();
    if tuned {
        fit = tune(&frames, &fit, &route.area, &[]).fit;
    }
    let reading = read_even_if(&frames, &fit, route.area, true);
    let (mut right, mut wrong) = (0, vec![]);
    for (x, z) in route.area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        let truth = world.height_at(x, z).expect("在地形范围里");
        if c.height == truth {
            right += 1;
        } else {
            wrong.push(format!("({x},{z}) 应为 {truth} 读成 {}", c.height));
        }
    }
    eprintln!(
        "{name}：看清 {}，对 {right}，错 {}  {}",
        right + wrong.len(),
        wrong.len(),
        wrong.first().map_or("", String::as_str)
    );
    (right, wrong.len())
}

/// 逐个高度各读一遍；`cases` 是（地面高度，至少读对几格）。
fn sweep(name: &str, cases: &[(i32, usize)], route: &Route, tiled: bool, slide: f64, tuned: bool) {
    let mut bad = vec![];
    for &(height, least) in cases {
        let name = format!("{name} 地面 {height:+}");
        let (right, wrong) = tally(&name, &plain(height, tiled), route, slide, tuned);
        if wrong > 0 || right < least {
            bad.push(format!("{name}：对 {right}（至少 {least}），错 {wrong}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn raised_repeating_grass_is_never_misread_from_two_columns() {
    // 地面抬高后离镜头近，拍到每格的照片少，真实高度没法比；“两倍远”的假高度没有对手，就被当成看清。
    let cases = [0, 1, 2, 3, 4, 5].map(|h| (h, 0));
    sweep("重复、两列", &cases, &TWO, true, 0.0, false);
}

#[test]
fn raised_repeating_grass_is_never_misread_from_three_columns() {
    let cases = [0, 1, 2, 3, 4, 5].map(|h| (h, 0));
    sweep("重复、三列", &cases, &THREE, true, 0.0, false);
}

#[test]
fn lowered_repeating_grass_is_never_misread_from_two_columns() {
    // 不只两倍远会冒充：低三级、五级时是三分之四远，低七级时是三分之二，低十一级时是一半。
    // 低十八级已在试的范围以外，真实高度根本没试，更不能让假高度过关。
    let cases = [(-3, 130), (-5, 135), (-7, 85), (-11, 0), (-18, 0)];
    sweep("重复、两列", &cases, &TWO, true, 0.0, false);
}

#[test]
fn lowered_repeating_grass_is_never_misread_from_three_columns() {
    let cases = [(-2, 0), (-3, 100), (-5, 100)];
    sweep("重复、三列", &cases, &THREE, true, 0.0, false);
}

#[test]
fn a_raised_repeating_terrace_beside_the_flat_is_not_misread() {
    // 半边是起飞的高度，半边高三级：台地边上的格，旁边一格不同高，也不许读错。
    for (west, east) in [(3, 0), (0, 3)] {
        let mut world = plain(west, true);
        for z in -40..60 {
            for x in 4..50 {
                world.set(x, z, east, false);
            }
        }
        let name = format!("重复、台地，西 {west} 东 {east}");
        let (_, wrong) = tally(&name, &world, &TWO, 0.0, false);
        assert_eq!(wrong, 0, "{name}");
    }
}

#[test]
fn tuning_does_not_bend_the_stops_to_fit_a_false_height() {
    // 停的位置有零点一格以内的误差，先细调再读。细调若拿假高度当准，会把各张照片的位置拉歪去凑它，
    // 与起飞面同高的草地也会整片读错。
    let cases = [(0, 60), (2, 0), (3, 0)];
    sweep("重复、两列、细调", &cases, &TWO, true, 0.1, true);
}

#[test]
fn grass_that_does_not_repeat_is_read_as_before_from_two_columns() {
    let cases = [(0, 88), (1, 20), (-1, 114), (-3, 140)];
    sweep("不重复、两列", &cases, &TWO, false, 0.0, false);
}

#[test]
fn grass_that_does_not_repeat_is_read_as_before_from_three_columns() {
    let cases = [(0, 90), (-1, 112), (-3, 1)];
    sweep("不重复、三列", &cases, &THREE, false, 0.0, false);
}
