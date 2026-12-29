//! 没有泥路当尺时：假地形拍出假照片，把泥路遮掉，只靠重叠处的地面花样和角色位置定位。

use island_scan::{
    fit::{Frame, eye_from_body},
    lens::Lens,
    synth::World,
    track::{Hide, Link, Patch, Pin, Way, adjust, chain, register, two_step},
};

const LENS: Lens = Lens {
    focal: 1293.6,
    pitch: 0.7639,
    height: 8.975,
    yaw: 0.0,
};
const BODY: f64 = 5.0;
type Point = (f64, f64);

/// 一条泥路，路边几块高出地面的东西：高出地面的东西会把整片比的结果带偏。
fn world() -> World {
    let mut world = World::flat(-16, -14, 44, 48);
    for z in -8..=12 {
        world.set(3, z, 0, true);
        world.set(4, z, 0, true);
    }
    for (x, z) in [
        (-3, 3),
        (-3, 4),
        (-2, 4),
        (8, 1),
        (8, 2),
        (9, 6),
        (0, 9),
        (1, 9),
    ] {
        world.set(x, z, 2, false);
    }
    world
}

/// 沿一列每两格拍一张，再横移三格往回拍。
fn shots(world: &World) -> (Vec<Frame>, Vec<Point>) {
    let mut cells: Vec<(i32, i32)> = (0..5).map(|k| (2, -4 + 2 * k)).collect();
    cells.extend((0..5).map(|k| (5, 4 - 2 * k)));
    let mut frames = vec![];
    let mut eyes = vec![];
    for (n, (x, z)) in cells.into_iter().enumerate() {
        let lag = if n < 5 { -4.77 } else { -3.56 };
        let wobble = f64::from(n as i32 % 3 - 1) * 0.07;
        let eye = (f64::from(x) + wobble, f64::from(z) + lag - wobble);
        let photo = world.shoot(
            &LENS,
            eye,
            Some((f64::from(x), f64::from(z), BODY)),
            (640, 360),
        );
        frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        eyes.push(eye);
    }
    (frames, eyes)
}

fn far(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn step(eyes: &[Point], i: usize, j: usize) -> Point {
    (eyes[j].0 - eyes[i].0, eyes[j].1 - eyes[i].1)
}

/// 按键记录给的初值：只知道走了几格，不知道镜头落后多少、晃了多少。
fn guess(frames: &[Frame], i: usize, j: usize) -> Point {
    (
        f64::from(frames[j].cell.0 - frames[i].cell.0),
        f64::from(frames[j].cell.1 - frames[i].cell.1),
    )
}

const GRASS: Hide = Hide {
    mud: true,
    clutter: true,
};
const ALL: Hide = Hide {
    mud: true,
    clutter: false,
};

#[test]
fn the_body_alone_places_every_photo() {
    let (frames, eyes) = shots(&world());
    for (frame, eye) in frames.iter().zip(&eyes) {
        let got = eye_from_body(frame, &LENS, BODY).expect("角色在画面里");
        assert!(far(got, *eye) < 0.1, "{:?}：{got:?} 对 {eye:?}", frame.cell);
    }
}

#[test]
fn overlap_gives_the_step_with_the_path_hidden() {
    let (frames, eyes) = shots(&world());
    let grass: Vec<Patch> = frames.iter().map(|f| Patch::new(f, &LENS, GRASS)).collect();
    let all: Vec<Patch> = frames.iter().map(|f| Patch::new(f, &LENS, ALL)).collect();
    let mut links = vec![];
    for i in 0..frames.len() - 1 {
        let real = step(&eyes, i, i + 1);
        let start = guess(&frames, i, i + 1);
        for way in [Way::Whole, Way::Blocks] {
            let m = register(&grass[i], &grass[i + 1], start, 2.5, way).expect("配得上");
            eprintln!(
                "{i} {way:?} 草地 差 {:.3} 相像 {:.2}",
                far(m.shift, real),
                m.alike
            );
            assert!(
                far(m.shift, real) < 0.05,
                "{i} {way:?}：{:?} 对 {real:?}",
                m.shift
            );
        }
        let m = two_step(
            (&all[i], &grass[i]),
            (&all[i + 1], &grass[i + 1]),
            start,
            2.5,
        )
        .expect("配得上");
        eprintln!("{i} 先粗后细 差 {:.3}", far(m.shift, real));
        assert!(
            far(m.shift, real) < 0.05,
            "{i} 先粗后细：{:?} 对 {real:?}",
            m.shift
        );
        links.push(Link {
            from: i,
            to: i + 1,
            shift: m.shift,
            weight: 1.0,
        });
    }
    // 只知道第一张在哪，一张接一张推到最后一张（走了 19 格）。
    let route = chain(frames.len(), eyes[0], &links).expect("接得上");
    let last = far(route[frames.len() - 1], eyes[frames.len() - 1]);
    eprintln!("串到最后一张偏 {last:.3}");
    assert!(last < 0.1, "串到最后一张偏了 {last:.3} 格");
    // 每张再用角色位置拉一下，偏移不再累加。
    let pins: Vec<Pin> = frames
        .iter()
        .enumerate()
        .map(|(at, f)| Pin {
            at,
            eye: eye_from_body(f, &LENS, BODY).expect("角色在画面里"),
            weight: 1.0,
        })
        .collect();
    let fixed = adjust(frames.len(), &links, &pins).expect("解得出");
    for (got, eye) in fixed.iter().zip(&eyes) {
        assert!(far(*got, *eye) < 0.1, "{got:?} 对 {eye:?}");
    }
}

#[test]
fn a_step_that_never_happened_shows_up() {
    // 按键记录说走了两格，其实被挡住只走了一格、或者多走了一格：配准量到的是真走的距离。
    let (frames, eyes) = shots(&world());
    let grass: Vec<Patch> = frames.iter().map(|f| Patch::new(f, &LENS, GRASS)).collect();
    let all: Vec<Patch> = frames.iter().map(|f| Patch::new(f, &LENS, ALL)).collect();
    for i in 0..4 {
        let real = step(&eyes, i, i + 1);
        for wrong in [-1.0, 1.0] {
            let start = guess(&frames, i, i + 1);
            let start = (start.0, start.1 + wrong);
            let m = two_step(
                (&all[i], &grass[i]),
                (&all[i + 1], &grass[i + 1]),
                start,
                2.5,
            )
            .expect("配得上");
            eprintln!("{i} 初值错 {wrong:+} 差 {:.3}", far(m.shift, real));
            assert!(
                far(m.shift, real) < 0.05,
                "{i} 初值错 {wrong}：{:?} 对 {real:?}",
                m.shift
            );
        }
    }
}

#[test]
fn things_standing_above_the_ground_pull_the_step_off() {
    // 满地高出两层、顶面不是草色的东西：它们在地面图上挪得比地面多，整片一起比就量偏；只留草地就不偏。
    // 顶面也是草的高台靠颜色分不出来，这个办法管不了。
    let mut world = world();
    for x in (-9..=13).step_by(2) {
        for z in (-3..=13).step_by(3) {
            if x != 3 && x != 5 {
                world.set(x, z, 2, true);
            }
        }
    }
    let (frames, eyes) = shots(&world);
    let (mut with, mut without) = (0.0, 0.0);
    for i in 0..4 {
        let real = step(&eyes, i, i + 1);
        let start = guess(&frames, i, i + 1);
        for (hide, sum) in [(ALL, &mut with), (GRASS, &mut without)] {
            let (a, b) = (
                Patch::new(&frames[i], &LENS, hide),
                Patch::new(&frames[i + 1], &LENS, hide),
            );
            let m = register(&a, &b, start, 2.5, Way::Whole).expect("配得上");
            eprintln!("{i} {hide:?} 差 {:.3}", far(m.shift, real));
            *sum += far(m.shift, real) / 4.0;
        }
    }
    assert!(without < 0.05, "只留草地还偏 {without:.3}");
    assert!(
        with > without * 2.0,
        "整片比 {with:.3}，只留草地 {without:.3}"
    );
}
