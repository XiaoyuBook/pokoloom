//! 整条流程：假地形拍出假照片，求镜头，按格读数，再与假地形对照。

use island_scan::{
    fit::{Area, Fit, Frame, solve},
    lens::Lens,
    read::{Trust, read},
    site::{Site, compare, rows},
    synth::World,
};

const LENS: Lens = Lens {
    focal: 1293.6,
    pitch: 0.7639,
    height: 8.975,
    yaw: 0.0,
};
const BODY: f64 = 5.0;

/// 一片场地：一条拐两次的泥路，右后方一块高一层的台地，左边一块高两层的。
fn world() -> World {
    let mut world = World::flat(-14, -14, 40, 44);
    for z in -8..=11 {
        let xs: &[i32] = match z {
            ..=2 => &[3, 4],
            3..=7 => &[3, 4, 5],
            _ => &[4, 5],
        };
        for &x in xs {
            world.set(x, z, 0, true);
        }
    }
    for x in 9..=11 {
        for z in 9..=11 {
            world.set(x, z, 1, false);
        }
    }
    for (x, z) in [(-4, 6), (-4, 7), (-3, 7)] {
        world.set(x, z, 2, false);
    }
    world
}

/// 来回走三列，每两格拍一张；镜头落在角色身后，往远处走和往回走落后的距离不同。
fn shots(world: &World) -> (Vec<Frame>, Vec<(f64, f64)>) {
    let mut frames = vec![];
    let mut eyes = vec![];
    for (n, (x, lag)) in [(2, -4.77), (5, -3.56), (-1, -4.77)]
        .into_iter()
        .enumerate()
    {
        for k in 0..5 {
            let z = -4 + 2 * k;
            let wobble = f64::from((n as i32 * 5 + k) % 3 - 1) * 0.04;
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
    }
    (frames, eyes)
}

fn check_reading(world: &World, frames: &[Frame], fit: &Fit) {
    let area = Area {
        x0: -6,
        z0: -3,
        width: 19,
        depth: 15,
    };
    let reading = read(frames, fit, area);
    let (mut seen, mut wrong) = (0, vec![]);
    for (x, z) in area.cells() {
        let Some(column) = reading.at(x, z) else {
            continue;
        };
        if column.trust != Trust::Seen {
            continue;
        }
        seen += 1;
        let truth = (world.height_at(x, z).unwrap(), world.mud_at(x, z).unwrap());
        if (column.height, column.mud()) != truth {
            wrong.push(((x, z), truth, column));
        }
    }
    assert!(seen >= 19 * 15 * 50 / 100, "只看清 {seen} 格");
    assert!(
        wrong.len() * 50 <= seen,
        "{} 格读错：{wrong:?}",
        wrong.len()
    );
    // 台地：九格里至少有几格看清，看清的高度要对；其余是跟着邻格猜的，可能猜错，但标了没看清。
    let mut clear = 0;
    for x in 9..=11 {
        for z in 9..=11 {
            let column = reading.at(x, z).expect("台地在视野里");
            if column.trust == Trust::Seen {
                assert_eq!(column.height, 1, "({x},{z})");
                clear += 1;
            }
        }
    }
    eprintln!("看清 {seen} 格，台地九格里看清 {clear} 格");
    assert!(clear >= 3, "台地只看清 {clear} 格");
    // 只有三格的小高台太小，周围没有同高的格可以互相印证，不要求看清，但不许当成看清的平地。
    for cell in [(-4, 6), (-4, 7), (-3, 7)] {
        let column = reading.at(cell.0, cell.1);
        assert!(
            column.is_none_or(|c| c.trust != Trust::Seen || c.height == 2),
            "{cell:?} {column:?}"
        );
    }
    // 有读数的格，泥路与否要对；泥路至少读出一半。
    let (mut mud, mut read_mud) = (0, 0);
    for (x, z) in area.cells() {
        let truth = world.mud_at(x, z).unwrap();
        mud += usize::from(truth);
        if let Some(c) = reading.at(x, z) {
            assert_eq!(c.mud(), truth, "({x},{z})");
            read_mud += usize::from(truth);
        }
    }
    assert!(read_mud * 2 >= mud, "泥路 {mud} 格只读出 {read_mud} 格");

    // 写成场地文件那样的字符行，再按场地文件对照，应当与逐格比较的结论一致。
    let (height, surface) = rows(&reading, 4);
    let text = serde_json::json!({ "origin": { "x": area.x0, "z": area.z0 }, "height": height, "surface": surface }).to_string();
    let tally = compare(&Site::parse(&text).unwrap(), &reading, 4);
    assert!(tally.both >= seen && tally.clashes.is_empty(), "{tally:?}");
}

#[test]
fn photos_alone_give_the_lens_and_the_ground() {
    let world = world();
    let (frames, eyes) = shots(&world);
    let fit = solve(&frames, None).expect("求得出镜头");
    assert!((fit.lens.focal - LENS.focal).abs() < 45.0, "{:?}", fit.lens);
    assert!((fit.lens.pitch - LENS.pitch).abs() < 0.02, "{:?}", fit.lens);
    assert!(
        (fit.lens.height - LENS.height).abs() < 0.3,
        "{:?}",
        fit.lens
    );
    assert!(fit.miss < 0.05, "泥路与格线不符 {}", fit.miss);
    // 镜头参数之间可以互相补偿，单看哪一个都不准；要紧的是画面上的点落到地面的哪里。
    let mut worst = 0f64;
    for (eye, truth) in fit.eyes.iter().zip(&eyes) {
        for (u, v) in [
            (400.0, 350.0),
            (960.0, 330.0),
            (1500.0, 350.0),
            (700.0, 700.0),
            (1300.0, 760.0),
        ] {
            let got = fit.lens.land(u, v, fit.lens.height).unwrap();
            let want = LENS.land(u, v, LENS.height).unwrap();
            worst = worst
                .max((got.0 + eye.0 - want.0 - truth.0).hypot(got.1 + eye.1 - want.1 - truth.1));
        }
    }
    assert!(worst < 0.12, "地面上最多差 {worst} 格");
    check_reading(&world, &frames, &fit);
}

#[test]
fn a_known_lens_only_needs_placing() {
    let world = world();
    let (frames, eyes) = shots(&world);
    let fit = solve(&frames, Some((LENS, BODY))).expect("定得出位置");
    assert_eq!(fit.lens, LENS);
    for (got, want) in fit.eyes.iter().zip(&eyes) {
        assert!(
            (got.0 - want.0).abs() < 0.08 && (got.1 - want.1).abs() < 0.08,
            "{got:?} {want:?}"
        );
    }
    check_reading(&world, &frames, &fit);
}

#[test]
fn too_few_photos_are_refused() {
    let world = world();
    let (mut frames, _) = shots(&world);
    frames.truncate(2);
    assert!(solve(&frames, None).is_err());
}
