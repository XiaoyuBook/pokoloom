//! 垂直往下拍、地面花样逐格重复时，不许把高处的地面读成“两倍远”还标成看清。
//!
//! 性质：标为看清的格，高度必须等于真实高度；读不准只能是没看清。

use island_scan::{
    fit::{Area, Fit, Frame, solve},
    lens::Lens,
    photo::Photo,
    read::{Trust, read_even_if},
    synth::World,
};

const DOWN: Lens = Lens {
    focal: 1330.0,
    pitch: std::f64::consts::FRAC_PI_2,
    height: 11.0,
    yaw: 0.0,
};
/// 角色身体比起飞面高多少。
const BODY: f64 = 5.0;

/// 看清的格里读对几格、读错几格，读错的都读成多少。
#[derive(Debug, Default, PartialEq)]
struct Tally {
    right: usize,
    wrong: usize,
    as_level: Vec<(i32, usize)>,
}

/// 整片同高的平地，比起飞面高 `rise` 级。
fn plain(rise: i32, tiled: bool) -> World {
    let mut world = World::flat(-30, -30, 70, 70);
    world.tiled = tiled;
    world.height.fill(rise);
    world
}

/// 在 `columns` 各列上从 z=1 起每两格拍一张，每列 `rows` 张。
/// `grain` 是每个像素随机加减的亮度，模拟实拍里花样弱、噪点多。
fn shots(world: &World, lens: &Lens, columns: &[i32], rows: i32, grain: f64) -> Vec<Frame> {
    let mut frames = vec![];
    for &x in columns {
        for k in 0..rows {
            let z = 1 + 2 * k;
            let (at_x, at_z) = (f64::from(x), f64::from(z));
            let size = (640, 360);
            let photo = world.shoot(lens, (at_x, at_z - 0.65), Some((at_x, at_z, BODY)), size);
            let photo = if grain > 0.0 {
                let mut seed = (x * 1000 + z + 5000) as u32;
                let mut rgb = vec![];
                for j in 0..size.1 {
                    for i in 0..size.0 {
                        let pick =
                            |n: usize, all: usize, full: f64| (n as f64 + 0.5) * full / all as f64;
                        let c = photo
                            .rgb(pick(i, size.0, 1920.0), pick(j, size.1, 1080.0))
                            .expect("在画面里");
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let add = (f64::from(seed % 2001) / 1000.0 - 1.0) * grain;
                        rgb.extend(c.map(|v| (f64::from(v) + add).clamp(0.0, 255.0) as u8));
                    }
                }
                Photo::new(size.0, size.1, rgb).expect("大小没变")
            } else {
                photo
            };
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    frames
}

/// 只读站位附近的一小片：读错时是整片错，不必多读，测试才不至于太慢。
const AREA: Area = Area {
    x0: 0,
    z0: 3,
    width: 10,
    depth: 8,
};

/// 整批是否算对得上不在这条性质里，所以不管它，只看标为看清的格。
fn tally(world: &World, frames: &[Frame], fit: &Fit) -> Tally {
    let reading = read_even_if(frames, fit, AREA, true);
    let mut out = Tally::default();
    for (x, z) in AREA.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        if Some(c.height) == world.height_at(x, z) {
            out.right += 1;
            continue;
        }
        out.wrong += 1;
        match out.as_level.iter_mut().find(|l| l.0 == c.height) {
            Some(l) => l.1 += 1,
            None => out.as_level.push((c.height, 1)),
        }
    }
    out
}

/// 站位的各列和每列几张。
type Stops = (&'static [i32], i32);
const TWO: Stops = (&[-1, 3], 6);
const THREE: Stops = (&[-1, 3, 7], 8);
/// 推荐拍法里列距可以是 3 格；这时花样重合的高度与列距 4 格时不同。
const NARROW: Stops = (&[-1, 2, 5], 7);

fn go(name: &str, world: &World, lens: Lens, (columns, rows): Stops, grain: f64) -> Tally {
    let frames = shots(world, &lens, columns, rows, grain);
    let fit = solve(&frames, Some((lens, BODY))).unwrap();
    let t = tally(world, &frames, &fit);
    eprintln!("{name}：对 {}，错 {} {:?}", t.right, t.wrong, t.as_level);
    t
}

/// 整片同高的地面，逐个高度各读一遍：一格也不许读错，读对的不许少于给出的格数。
fn sweep(stops: Stops, tiled: bool, cases: &[(i32, usize)]) {
    let mut bad = vec![];
    for &(rise, least) in cases {
        let name = format!("{} 列，重复 {tiled}，抬高 {rise}", stops.0.len());
        let t = go(&name, &plain(rise, tiled), DOWN, stops, 0.0);
        if t.wrong > 0 || t.right < least {
            bad.push(format!("{name}：至少应对 {least}，{t:?}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn raised_grass_is_not_read_as_twice_as_far_with_two_columns() {
    sweep(TWO, true, &[(0, 3), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]);
}

#[test]
fn raised_grass_is_not_read_as_twice_as_far_with_three_columns() {
    sweep(THREE, true, &[0, 1, 2, 3, 4, 5].map(|r| (r, 0)));
}

#[test]
fn lowered_grass_is_still_read_and_never_wrong() {
    sweep(TWO, true, &[(-3, 60), (-5, 42), (-8, 35)]);
    sweep(THREE, true, &[(-2, 0), (-3, 58), (-5, 10)]);
}

#[test]
fn ground_that_does_not_repeat_is_still_read() {
    // 抬高 3、4 级时画面太窄，本来就读不出，只要求不读错。
    sweep(TWO, false, &[(-4, 59), (0, 51), (3, 0), (4, 0)]);
    sweep(THREE, false, &[(-11, 74), (0, 75), (3, 15)]);
}

/// 实拍标定出的镜头：离地不是整数，水平偏角也不是零。
const REAL: Lens = Lens {
    height: 11.08,
    yaw: 0.02,
    ..DOWN
};

fn none_wrong(all: &[(String, Tally)]) {
    let bad: Vec<_> = all.iter().filter(|(_, t)| t.wrong > 0).collect();
    assert!(bad.is_empty(), "看清的格里读错了：{bad:#?}");
}

#[test]
fn a_terrace_or_a_small_platform_does_not_hide_the_true_ground() {
    // 按两倍远取样时视线落在别处的地面上，与这一格自己有多高无关。起飞面上立着小台子时，
    // 台子上的格自己的高度没法比、起飞面的高度又比不上，拿这个去排除“其实是起飞面”就错了：
    // 只看“那个高度比过而且输了”的做法在这里会读成低 11 级。
    let mut all = vec![];
    for (rise, least, x, z) in [
        (3, 30, 5..40, -30..40),
        (-11, 37, 5..40, -30..40),
        (4, 56, 1..3, 5..7),
    ] {
        let mut world = plain(0, true);
        world.lip = 0.12;
        for z in z.clone() {
            for x in x.clone() {
                world.set(x, z, rise, false);
            }
        }
        let name = format!("x {x:?}、z {z:?} 高 {rise}");
        let t = go(&name, &world, REAL, THREE, 0.0);
        assert!(t.right >= least, "{name} 只读对 {} 格", t.right);
        all.push((name, t));
    }
    none_wrong(&all);
}

#[test]
fn stops_three_cells_apart_have_their_own_false_heights() {
    // 列距 3 格时，三分之二远处也有一部分照片对得上，不只是一半远。
    let mut all = vec![];
    for rise in [-3, 2, 4] {
        let name = format!("列距 3，抬高 {rise}");
        let t = go(&name, &plain(rise, true), REAL, NARROW, 0.0);
        all.push((name, t));
    }
    none_wrong(&all);
}

#[test]
fn noisy_photos_do_not_favour_a_nearer_false_height() {
    // 假设得越近，取样的方块盖住的花样越多、越不怕噪点，真实高度虽然也有足够的照片可比，却会输给近处的假高度。
    let mut all = vec![];
    for (rise, grain) in [(-1, 15.0), (-1, 30.0), (3, 15.0)] {
        let name = format!("噪点 {grain}，抬高 {rise}");
        let t = go(&name, &plain(rise, true), REAL, THREE, grain);
        all.push((name, t));
    }
    none_wrong(&all);
}
