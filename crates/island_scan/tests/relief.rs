//! 场地以外的地形：梯田、深坑、高台、石面、水面；以及照片本身有问题时不许硬读。

use island_scan::{
    fit::{Area, Frame, solve},
    lens::Lens,
    photo::Kind,
    read::{Reading, Trust, read},
    synth::World,
};

const LENS: Lens = Lens {
    focal: 1293.6,
    pitch: 0.7639,
    height: 8.975,
};
const BODY: f64 = 5.0;

/// 中间是带泥路的平地；东面一大片比基准低五层的洼地；南面是高四层的台地；
/// 西面一片石面。范围以外是水。
///
/// 镜头总朝南看：往南低下去的台阶，下沿紧挨着的几排被台阶自己挡住，哪张照片都看不到，
/// 所以低处放在侧面、高处放在南面，才是照片读得出来的地形。
fn world() -> World {
    let mut world = World::flat(-8, -12, 26, 40);
    for z in -12..=27 {
        for x in -8..=17 {
            let height = match (x, z) {
                (_, 10..) => 4,
                (8.., _) => -5,
                _ => 0,
            };
            world.set(x, z, height, (3..=4).contains(&x) && z <= 9);
            if (-5..=-2).contains(&x) && (2..=6).contains(&z) {
                world.pave(x, z);
            }
        }
    }
    world
}

/// 来回三列，每两格一张。角色的绝对高度不随脚下地面变。
fn shots(world: &World, cells: impl Fn((i32, i32)) -> (i32, i32)) -> Vec<Frame> {
    let mut frames = vec![];
    for (n, x) in [-1, 3, 7].into_iter().enumerate() {
        for k in 0..9 {
            let z = -5 + 2 * k;
            let lag = if n == 1 { -3.56 } else { -4.77 };
            let eye = (f64::from(x), f64::from(z) + lag);
            let photo = world.shoot(
                &LENS,
                eye,
                Some((f64::from(x), f64::from(z), BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, cells((x, z))).expect("角色在画面里"));
        }
    }
    frames
}

const AREA: Area = Area {
    x0: -6,
    z0: -4,
    width: 22,
    depth: 26,
};

/// 看清的格里读错的，以及某一片里看清了几格。
fn check(world: &World, reading: &Reading) -> (Vec<String>, impl Fn(i32) -> usize + use<>) {
    let mut wrong = vec![];
    let mut clear = vec![];
    for (x, z) in AREA.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        let truth = world.height_at(x, z).expect("在地形范围里");
        if c.height == truth {
            clear.push(truth);
        } else {
            wrong.push(format!("({x},{z}) 应为 {truth} 读成 {}", c.height));
        }
    }
    (wrong, move |height| {
        clear.iter().filter(|h| **h == height).count()
    })
}

#[test]
fn terraces_far_from_the_base_level_are_read() {
    let world = world();
    let frames = shots(&world, |c| c);
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    let reading = read(&frames, &fit, AREA);
    assert!(reading.sound);
    let (wrong, clear) = check(&world, &reading);
    eprintln!(
        "各层看清：0 层 {}，-5 层 {}，4 层 {}；读错 {wrong:?}",
        clear(0),
        clear(-5),
        clear(4)
    );
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    // 不止基准上下三层：低五层、高四层都要读得出。
    assert!(clear(0) >= 60, "平地只看清 {} 格", clear(0));
    assert!(clear(-5) >= 15, "低五层只看清 {} 格", clear(-5));
    assert!(clear(4) >= 8, "高四层只看清 {} 格", clear(4));
}

#[test]
fn stone_mud_grass_and_water_are_told_apart() {
    let world = world();
    let frames = shots(&world, |c| c);
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    let reading = read(&frames, &fit, AREA);
    let kinds = |cells: &[(i32, i32)], want: Kind| {
        cells
            .iter()
            .filter(|c| reading.at(c.0, c.1).is_some_and(|col| col.kind == want))
            .count()
    };
    let stone: Vec<(i32, i32)> = (-5..=-2)
        .flat_map(|x| (2..=6).map(move |z| (x, z)))
        .collect();
    let mud: Vec<(i32, i32)> = (0..=8).flat_map(|z| [(3, z), (4, z)]).collect();
    let grass: Vec<(i32, i32)> = (0..=8).flat_map(|z| [(1, z), (6, z)]).collect();
    assert!(
        kinds(&stone, Kind::Stone) >= stone.len() * 8 / 10,
        "石面：{}",
        kinds(&stone, Kind::Stone)
    );
    assert!(
        kinds(&mud, Kind::Mud) >= mud.len() * 9 / 10,
        "泥路：{}",
        kinds(&mud, Kind::Mud)
    );
    assert!(
        kinds(&grass, Kind::Grass) >= grass.len() * 9 / 10,
        "草：{}",
        kinds(&grass, Kind::Grass)
    );
    assert_eq!(kinds(&grass, Kind::Mud) + kinds(&stone, Kind::Mud), 0);
    // 水面没有花样，高度读不出：不许标成看清。
    let sea = World::flat(0, 0, 1, 1);
    let far: Vec<Frame> = shots(&sea, |c| c);
    let fit = solve(&far, Some((LENS, BODY))).unwrap();
    let wet = read(&far, &fit, AREA);
    assert!(
        AREA.cells()
            .all(|(x, z)| wet.at(x, z).is_none_or(|c| c.trust != Trust::Seen))
    );
}

#[test]
fn photos_that_do_not_fit_together_are_refused() {
    let world = world();
    // 记录的格子是乱的：拍摄时角色其实不在记录的那一格。
    let jumbled = shots(&world, |(x, z)| {
        (x + (z / 2) % 3 - 1, z + (x + z / 2) % 4 - 2)
    });
    let fit = solve(&jumbled, Some((LENS, BODY))).unwrap();
    let reading = read(&jumbled, &fit, AREA);
    let clear = AREA
        .cells()
        .filter(|c| {
            reading
                .at(c.0, c.1)
                .is_some_and(|col| col.trust == Trust::Seen)
        })
        .count();
    assert!(!reading.sound, "乱的照片居然看清了 {clear} 格");
    assert_eq!(clear, 0);
    // 镜头给错了也一样。
    let frames = shots(&world, |c| c);
    let tilted = Lens {
        pitch: LENS.pitch + 0.12,
        ..LENS
    };
    let fit = solve(&frames, Some((tilted, BODY))).unwrap();
    let reading = read(&frames, &fit, AREA);
    let (wrong, _) = check(&world, &reading);
    assert!(wrong.is_empty(), "镜头错了还把读错的格当看清：{wrong:?}");
}

#[test]
fn the_rows_under_a_step_are_not_read_as_the_upper_level() {
    // 往南低两层的台阶。下沿紧挨着的几排被台阶挡住；取样若伸到格子外面，
    // 会把台阶边那条线取进来，把这几排读成上面一层（修之前就是这样）。
    let mut world = World::flat(-8, -12, 26, 40);
    for z in 10..=27 {
        for x in -8..=17 {
            world.set(x, z, -2, false);
        }
    }
    let frames = shots(&world, |c| c);
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    let reading = read(&frames, &fit, AREA);
    let (wrong, clear) = check(&world, &reading);
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    assert!(
        clear(0) >= 60 && clear(-2) >= 10,
        "平地 {}，低处 {}",
        clear(0),
        clear(-2)
    );
}
