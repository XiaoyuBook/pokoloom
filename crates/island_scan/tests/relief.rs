//! 场地以外的地形：梯田、深坑、高台、石面、水面；以及照片本身有问题时不许硬读。

use island_scan::{
    fit::{Area, Frame, solve},
    lens::Lens,
    photo::Kind,
    read::{Reading, Trust, read},
    stereo::{calibrate, tune},
    synth::World,
};

const LENS: Lens = Lens {
    focal: 1293.6,
    pitch: 0.7639,
    height: 8.975,
    yaw: 0.0,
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
    shots_off(world, cells, |_| 0.0)
}

/// 同上，但第 n 列实际停的位置比记下的格偏南 `slide(n)` 格。
fn shots_off(
    world: &World,
    cells: impl Fn((i32, i32)) -> (i32, i32),
    slide: impl Fn(usize) -> f64,
) -> Vec<Frame> {
    let mut frames = vec![];
    for (n, x) in [-1, 3, 7].into_iter().enumerate() {
        for k in 0..9 {
            let z = -5 + 2 * k;
            let lag = if n == 1 { -3.56 } else { -4.77 };
            let at = f64::from(z) + slide(n);
            let eye = (f64::from(x), at + lag);
            let photo = world.shoot(&LENS, eye, Some((f64::from(x), at, BODY)), (640, 360));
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
    assert!(clear(-5) >= 8, "低五层只看清 {} 格", clear(-5));
    assert!(clear(4) >= 6, "高四层只看清 {} 格", clear(4));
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
        kinds(&mud, Kind::Mud) >= mud.len() * 7 / 10,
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

#[test]
fn stops_that_overshoot_are_tuned_back() {
    // 往南飞的两列冲过头 0.2 格，往北飞的中间一列冲过头 0.2 格（方向相反），记下的格还是整格。
    // 不调时两趟照片互相错开 0.4 格，花样对不上；按花样细调后应当对回来。
    let world = world();
    let frames = shots_off(&world, |c| c, |n| if n == 1 { -0.2 } else { 0.2 });
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    let plain = read(&frames, &fit, AREA);
    let tuned = tune(&frames, &fit, &AREA, &[]);
    assert!(tuned.anchors > 0, "没有可用的格");
    assert!(
        tuned.after > tuned.before + 0.1,
        "{} → {}",
        tuned.before,
        tuned.after
    );
    let unused = tuned.usable().iter().filter(|ok| !**ok).count();
    assert!(unused <= 2, "不用的照片太多：{:.2?}", tuned.each);
    // 两趟之间的相对错位应当从 0.4 格收到 0.1 格以内。
    let gap = |f: &island_scan::fit::Fit| {
        let mean = |pick: &dyn Fn(usize) -> bool| {
            let all: Vec<f64> = frames
                .iter()
                .zip(&f.eyes)
                .enumerate()
                .filter(|(n, _)| pick(n / 9))
                .map(|(_, (frame, eye))| eye.1 - f64::from(frame.cell.1))
                .collect();
            all.iter().sum::<f64>() / all.len() as f64
        };
        // 中间一列的镜头本来就近 1.21 格（合成时设的），扣掉。
        mean(&|col| col != 1) - mean(&|col| col == 1) - (-4.77 + 3.56)
    };
    assert!(
        (gap(&fit)).abs() < 0.15,
        "调前按记下的格算，两趟不该有差：{}",
        gap(&fit)
    );
    assert!(
        (gap(&tuned.fit) - 0.4).abs() < 0.1,
        "调后两趟应差出 0.4 格：{}",
        gap(&tuned.fit)
    );
    let reading = read(&frames, &tuned.fit, AREA);
    let (wrong, clear) = check(&world, &reading);
    let before = AREA
        .cells()
        .filter(|c| {
            plain
                .at(c.0, c.1)
                .is_some_and(|col| col.trust == Trust::Seen)
        })
        .count();
    eprintln!("调前看清 {before} 格，调后平地看清 {} 格", clear(0));
    assert!(wrong.is_empty(), "调后看清的格里读错了：{wrong:?}");
    assert!(
        clear(0) >= 60 && clear(0) > before * 2,
        "调前 {before}，调后 {}",
        clear(0)
    );
}

#[test]
fn a_lens_that_is_off_is_calibrated_on_known_ground() {
    // 镜头给得不准（俯角差 1.7 度、离地差 0.3 格）。拿地形本身当答案标定后，
    // 俯角应当回到真值附近，按它读出的格无一读错。
    let world = world();
    let frames = shots(&world, |c| c);
    let off = Lens {
        pitch: LENS.pitch + 0.03,
        height: LENS.height + 0.3,
        ..LENS
    };
    let fit = solve(&frames, Some((off, BODY))).unwrap();
    let known: Vec<_> = AREA
        .cells()
        .filter(|&(x, z)| z <= 9 && x <= 7)
        .map(|(x, z)| {
            (
                (x, z),
                world.height_at(x, z).unwrap(),
                world.mud_at(x, z).unwrap(),
            )
        })
        .collect();
    let tuned = calibrate(&frames, &fit, &known, &[]);
    assert!(
        tuned.after > tuned.before,
        "{} → {}",
        tuned.before,
        tuned.after
    );
    assert!(tuned.surface > 0.9, "地表只对上 {}", tuned.surface);
    let lens = tuned.fit.lens;
    eprintln!(
        "标定后 {lens:?}，角色高 {:.2}，花样相像 {:.2}",
        tuned.fit.body_height, tuned.like
    );
    assert!(
        (lens.pitch - LENS.pitch).abs() < 0.012,
        "俯角 {}",
        lens.pitch
    );
    let reading = read(&frames, &tuned.fit, AREA);
    let (wrong, clear) = check(&world, &reading);
    assert!(wrong.is_empty(), "标定后看清的格里读错了：{wrong:?}");
    assert!(clear(0) >= 60, "平地只看清 {} 格", clear(0));
}

#[test]
fn straight_down_shots_read_some_of_the_row_right_below_a_step() {
    // 镜头垂直往下（并且绕竖直轴偏了不到两度，实拍就是这样）。往南一级级低下去的台阶，
    // 斜着朝南拍时下沿被台阶自己挡住，哪张都看不到；垂直拍时只有镜头还在台阶北面的那几张被挡，
    // 所以紧挨台阶的一排也有一部分读得出（不是全部：被挡的那几张把平均拉低了）。
    let down = Lens {
        focal: 1330.0,
        pitch: std::f64::consts::FRAC_PI_2,
        height: 11.1,
        yaw: 0.03,
    };
    let mut world = World::flat(-12, -12, 34, 40);
    for z in -12..=27 {
        for x in -12..=21 {
            let height = match z {
                14.. => -2,
                10.. => -1,
                _ => 0,
            };
            world.set(x, z, height, (3..=4).contains(&x));
        }
    }
    let mut frames = vec![];
    for x in [-1, 3, 7] {
        for k in 0..9 {
            let z = 1 + 2 * k;
            let eye = (f64::from(x), f64::from(z) - 0.65);
            let photo = world.shoot(
                &down,
                eye,
                Some((f64::from(x), f64::from(z), BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    let fit = solve(&frames, Some((down, BODY))).unwrap();
    let area = Area {
        x0: -4,
        z0: 2,
        width: 14,
        depth: 16,
    };
    let reading = read(&frames, &fit, area);
    assert!(reading.sound, "整批被判为对不上");
    let (mut wrong, mut edge, mut clear) = (vec![], 0, 0);
    for (x, z) in area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        clear += 1;
        if Some(c.height) != world.height_at(x, z) {
            wrong.push(format!("({x},{z}) 读成 {}", c.height));
        }
        // 紧挨两级台阶下沿的两排。
        edge += usize::from(z == 10 || z == 14);
    }
    eprintln!("垂直：看清 {clear} 格，台阶下沿两排看清 {edge} 格");
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    assert!(clear >= 110, "只看清 {clear} 格");
    assert!(edge >= 6, "台阶下沿两排只看清 {edge} 格");
}

#[test]
fn straight_down_shots_read_a_beach_far_below_where_the_character_took_off() {
    // 实拍遇到的情形：从场地起飞往南拍，北面还是起飞的高度，南面是比它低十一级的沙滩，泥路一直通下去。
    // 两条性质：一、垂直且镜头已知时各张照片的位置只凭角色推出，不按“地面都在基准高度”的泥路格线去挪
    // （低处的泥路投到基准面上对不上格线，挪了反而错）；二、低十一级的地面也读得出，不被高度范围截掉。
    let down = Lens {
        focal: 1330.0,
        pitch: std::f64::consts::FRAC_PI_2,
        height: 11.1,
        yaw: 0.0,
    };
    let mut world = World::flat(-12, -12, 34, 40);
    for z in -12..=27 {
        for x in -12..=21 {
            let height = if z >= 8 { -11 } else { 0 };
            world.set(x, z, height, (3..=4).contains(&x));
        }
    }
    let mut frames = vec![];
    for x in [-1, 3, 7] {
        for k in 0..9 {
            let z = 1 + 2 * k;
            let eye = (f64::from(x), f64::from(z) - 0.65);
            let photo = world.shoot(
                &down,
                eye,
                Some((f64::from(x), f64::from(z), BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    let fit = solve(&frames, Some((down, BODY))).unwrap();
    assert!(
        fit.nudge.iter().all(|n| *n == (0.0, 0.0)),
        "垂直时不该按泥路挪位置：{:?}",
        fit.nudge
    );
    let area = Area {
        x0: -4,
        z0: 2,
        width: 14,
        depth: 18,
    };
    let reading = read(&frames, &fit, area);
    assert!(reading.sound, "整批被判为对不上");
    let (mut wrong, mut low) = (vec![], 0);
    for (x, z) in area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        if Some(c.height) != world.height_at(x, z) {
            wrong.push(format!("({x},{z}) 读成 {}", c.height));
        }
        low += usize::from(c.height == -11);
    }
    eprintln!("垂直：低十一级的沙滩看清 {low} 格");
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    assert!(low >= 30, "低十一级的地面只看清 {low} 格");
}

#[test]
fn grass_that_repeats_every_cell_is_not_read_as_twice_as_far_away() {
    // 每格花样都一样的平地。把地面当成离镜头两倍远来取样时，各张照片取到的点正好差整数格，
    // 花样照样对得上；而且远处看得更宽，照片拍不到真实高度的边上几格，在“两倍远”上反而有足够的照片。
    // 性质：真实高度没法比的格不许读成两倍远的高度。
    let down = Lens {
        focal: 1330.0,
        pitch: std::f64::consts::FRAC_PI_2,
        height: 11.0,
        yaw: 0.0,
    };
    let mut world = World::flat(-30, -30, 70, 70);
    world.tiled = true;
    let mut frames = vec![];
    for x in [-1, 3] {
        for k in 0..6 {
            let z = 1 + 2 * k;
            let eye = (f64::from(x), f64::from(z) - 0.65);
            let photo = world.shoot(
                &down,
                eye,
                Some((f64::from(x), f64::from(z), BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    let fit = solve(&frames, Some((down, BODY))).unwrap();
    let area = Area {
        x0: -16,
        z0: -6,
        width: 36,
        depth: 26,
    };
    // 整批是否算对得上不在这条性质里，所以不管它，只看有没有哪格被当成看清却读错。
    let reading = island_scan::read::read_even_if(&frames, &fit, area, true);
    let wrong: Vec<String> = area
        .cells()
        .filter_map(|(x, z)| {
            let c = reading.at(x, z).filter(|c| c.trust == Trust::Seen)?;
            (c.height != 0).then(|| format!("({x},{z}) 读成 {}", c.height))
        })
        .collect();
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
}

#[test]
fn a_batch_with_nothing_to_tune_on_keeps_one_verdict_per_photo() {
    // 一格可用来细调的都没有时（实拍遇到过：给的水平偏角方向反了，照片全对不上），
    // “哪些照片可用”仍然要一张一个；原来给出空表，调用的地方按张数去取就崩了。
    let world = world();
    let frames = shots(&world, |c| c);
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    let nowhere = Area {
        x0: 0,
        z0: 0,
        width: 0,
        depth: 0,
    };
    let tuned = tune(&frames, &fit, &nowhere, &[]);
    assert_eq!(tuned.anchors, 0);
    assert_eq!(tuned.usable(), vec![true; frames.len()]);
}

/// 垂直往下、三列每两格一张，站位从 z=1 到 z=17。
fn down_shots(world: &World, down: &Lens) -> Vec<Frame> {
    let mut frames = vec![];
    for x in [-1, 3, 7] {
        for k in 0..9 {
            let z = 1 + 2 * k;
            let eye = (f64::from(x), f64::from(z) - 0.65);
            let photo = world.shoot(
                down,
                eye,
                Some((f64::from(x), f64::from(z), BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    frames
}

const DOWN: Lens = Lens {
    focal: 1330.0,
    pitch: std::f64::consts::FRAC_PI_2,
    height: 11.1,
    yaw: 0.0,
};

/// 读一片，返回看清的格数和其中读错的。
fn seen(world: &World, frames: &[Frame], area: Area) -> (usize, Vec<String>) {
    let fit = solve(frames, Some((DOWN, BODY))).unwrap();
    let reading = read(frames, &fit, area);
    assert!(reading.sound, "整批被判为对不上");
    let (mut wrong, mut clear) = (vec![], 0);
    for (x, z) in reading.area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        clear += 1;
        if Some(c.height) != world.height_at(x, z) {
            wrong.push(format!("({x},{z}) 读成 {}", c.height));
        }
    }
    (clear, wrong)
}

#[test]
fn the_edge_line_of_an_upper_step_does_not_lift_the_cell_below_it() {
    // 实拍遇到的：上面一层的边线从正上方看落在下面那格里零点一格左右。在上面一层的高度上，
    // 这条线在每张照片里都对得上，而下面那格自己的地面被台阶挡掉一部分、各张挡得不一样，对不上，
    // 于是下面那格被读成上面一层。看清的格里不许有这种。
    let mut world = World::flat(-12, -12, 40, 40);
    world.lip = 0.12;
    for z in -12..=27 {
        for x in -12..=27 {
            // 东面一块高一级的台地，边在站位以东六格开外；南面再低一级。
            let height = match (x, z) {
                (13.., ..=8) => 1,
                (_, 12..) => -1,
                _ => 0,
            };
            world.set(x, z, height, (3..=4).contains(&x));
        }
    }
    let frames = down_shots(&world, &DOWN);
    let area = Area {
        x0: -4,
        z0: 2,
        width: 22,
        depth: 16,
    };
    let (clear, wrong) = seen(&world, &frames, area);
    eprintln!("带边线的台阶：看清 {clear} 格");
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    assert!(clear >= 120, "只看清 {clear} 格");
}

#[test]
fn a_fence_on_the_brink_is_not_read_as_the_foot_of_the_cliff() {
    // 实拍遇到的：高台边上那一排格立着栅栏，格自己的高度上各张照片看到的栅栏错开、对不上；
    // 低处一侧的照片看到的是崖壁，崖壁是一层层横纹，顺着崖壁排开的照片怎么看都一样，
    // 于是这排格被读成崖脚的高度。看清的格里不许有这种。
    let mut world = World::flat(-12, -12, 40, 40);
    world.banded = true;
    for z in -12..=27 {
        for x in -12..=27 {
            // 起飞的高台在东面，站位下面是低三级的洼地。
            world.set(x, z, if x >= 9 { 0 } else { -3 }, false);
        }
    }
    world.rails = (4..=14).map(|z| (9, z)).collect();
    let frames = down_shots(&world, &DOWN);
    let area = Area {
        x0: -4,
        z0: 2,
        width: 18,
        depth: 16,
    };
    let (clear, wrong) = seen(&world, &frames, area);
    eprintln!("崖边栅栏：看清 {clear} 格");
    assert!(wrong.is_empty(), "看清的格里读错了：{wrong:?}");
    assert!(clear >= 200, "只看清 {clear} 格");
}
