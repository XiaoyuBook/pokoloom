//! 离线跑通“飞行 → 拍照 → 拼图 → 写入岛模型 → 中断 → 续扫”，并注入故障。
use island_map::{Date, IslandMap, Pos, Reading, Sight, Status, Surface};
use island_sim::{
    Faults, Flight, Frame, Lens, Pattern, Rect, Rng, Scanner, Session, Stop, World, pattern,
    scan::{Audit, audit, register, write},
};

const SIZE: i32 = 96;

fn day(d: u8) -> Date {
    Date::new(2026, 3, d).unwrap()
}

fn world() -> World {
    World::generate(11, SIZE, SIZE)
}

fn scanner(world: &World, seed: u64) -> Scanner<'_> {
    Scanner::new(world, Lens::default(), Flight::default(), seed)
}

/// 没有噪声的镜头，读数就是真实情况。
fn exact() -> Lens {
    Lens {
        height_noise: 1e-9,
        surface_error: 0.0,
        occupied_error: 0.0,
        max_sigma: 1.0,
        ..Lens::default()
    }
}

fn full_scan(
    world: &World,
    seed: u64,
    faults: Faults,
) -> (IslandMap, Vec<Stop>, Audit, island_sim::Stats) {
    let mut sc = scanner(world, seed);
    sc.faults = faults;
    sc.rescues = 3;
    let mut map = IslandMap::new("测试");
    let stops = sc.scan(&mut map, world.rect(), 0.3, world.center, day(1), 2);
    let a = audit(world, &map, world.rect());
    (map, stops, a, sc.stats.clone())
}

#[test]
fn island_is_deterministic_and_varied() {
    let (a, b) = (world(), world());
    assert!(
        a.cells()
            .all(|p| a.truth(p) == b.truth(p) && a.top(p) == b.top(p))
    );
    assert_eq!((a.center, a.home), (b.center, b.home));
    let other = World::generate(12, SIZE, SIZE);
    assert!(a.cells().any(|p| a.truth(p) != other.truth(p)));
    // 宝可梦中心是原点，地面高度 0，空着；门后是房子。
    assert_eq!(a.center, Pos::new(0, 0));
    assert_eq!(
        a.truth(a.center),
        Reading {
            height: 0,
            surface: Surface::Path,
            occupied: false
        }
    );
    assert!(a.truth(Pos::new(0, -1)).occupied);
    assert!(!a.truth(a.home).occupied && a.home != a.center);
    // 山、水、草、沙、泥路、岩石、树和占用物都有。
    let count = |f: &dyn Fn(Reading) -> bool| a.cells().filter(|p| f(a.truth(*p))).count();
    for s in [
        Surface::Grass,
        Surface::Path,
        Surface::Water,
        Surface::Sand,
        Surface::Rock,
    ] {
        assert!(count(&|r| r.surface == s) > 20, "{s:?}");
    }
    assert!(count(&|r| r.occupied) > 50);
    assert!(count(&|r| r.height >= 8) > 50 && count(&|r| r.height < 0) > 50);
    // 岛外全是海。
    assert_eq!(a.truth(Pos::new(SIZE, 0)).surface, Surface::Water);
    assert_eq!(a.truth(Pos::new(SIZE, 0)).height, a.sea);
}

#[test]
fn lens_footprint_follows_altitude_and_pitch() {
    let down = Lens::default().footprint(false).unwrap();
    assert_eq!(down.east.0, -down.east.1, "正下方看，左右对称");
    assert_eq!(down.south.0, -down.south.1);
    assert!(down.width() > down.depth(), "画面是横的");
    let low = Lens {
        altitude: 5.0,
        ..Lens::default()
    }
    .footprint(false)
    .unwrap();
    assert!(low.width() < down.width(), "飞得低看得窄");
    assert!(
        Lens {
            altitude: 30.0,
            ..Lens::default()
        }
        .footprint(false)
        .is_none(),
        "太高读不出"
    );
    let tilted = Lens {
        pitch_deg: 55.0,
        ..Lens::default()
    }
    .footprint(false)
    .unwrap();
    assert!(tilted.south.1 < 0, "俯角小于 90 时看的是北边");
    let moving = Lens {
        altitude: 5.0,
        ..Lens::default()
    };
    assert!(
        moving.footprint(true).unwrap().width() <= low.width(),
        "边飞边拍看清的不会更多"
    );
}

#[test]
fn exact_lens_reads_the_truth_and_marks_hidden_cells() {
    let w = world();
    let mut rng = Rng::new(1);
    let frame = exact().shoot(&w, w.center, false, &mut rng);
    assert!(frame.cells.len() > 100);
    for &(dx, dz, sight) in &frame.cells {
        if let Sight::Clear(r) = sight {
            assert_eq!(r, w.truth(Pos::new(dx, dz)));
        }
    }
    // 斜着看时，房子北边紧挨着的格被房子挡住，读不出。
    let tilted = Lens {
        pitch_deg: 45.0,
        altitude: 8.0,
        ..exact()
    };
    let frame = tilted.shoot(&w, Pos::new(0, 3), false, &mut rng);
    let at = |dx: i32, dz: i32| {
        frame
            .cells
            .iter()
            .find(|c| (c.0, c.1) == (dx, dz))
            .map(|c| c.2)
    };
    assert_eq!(at(0, -3 - 6), Some(Sight::Unclear), "房子后面");
    assert!(
        matches!(at(0, -3 - 3), Some(Sight::Clear(r)) if r.occupied),
        "房子本身看得见"
    );
}

/// 镜头在 `at` 时的无噪声照片。
fn shot(w: &World, at: Pos) -> Frame {
    exact().shoot(w, at, false, &mut Rng::new(1))
}

#[test]
fn registration_recovers_small_offsets_and_flags_big_ones() {
    let w = world();
    let flight = Flight::default();
    let mut map = IslandMap::new("t");
    // 先在中心周围写一片，房子、泥路都在里面。
    for at in [
        Pos::new(0, 0),
        Pos::new(6, 0),
        Pos::new(-6, 0),
        Pos::new(0, 5),
        Pos::new(0, -5),
    ] {
        write(&mut map, &shot(&w, at), at, (0, 0), day(1));
    }
    assert_eq!(audit(&w, &map, w.rect()).wrong, 0);
    for (de, ds) in [(0, 0), (1, 0), (-2, 1), (0, -2), (2, 2)] {
        // 真实位置在 (3+de, 1+ds)，程序以为在 (3, 1)。
        let frame = shot(&w, Pos::new(3 + de, 1 + ds));
        let fit = register(&map, &frame, Pos::new(3, 1), &flight, 3);
        assert_eq!(fit.shift, (de, ds));
        assert!(
            !fit.lost && !fit.shaky && fit.certain == (true, true),
            "{fit:?}"
        );
    }
    // 差得比搜索范围还远：发现对不上，不给出位置。
    let fit = register(&map, &shot(&w, Pos::new(3, 8)), Pos::new(3, 1), &flight, 3);
    assert!(fit.lost, "{fit:?}");
    // 大海上处处一样：保持估计位置，但不算确定。
    let mut sea = IslandMap::new("海");
    let far = Pos::new(SIZE, SIZE);
    write(&mut sea, &shot(&w, far), far, (0, 0), day(1));
    let fit = register(
        &sea,
        &shot(&w, Pos::new(SIZE + 2, SIZE)),
        Pos::new(SIZE + 1, SIZE),
        &flight,
        3,
    );
    assert_eq!(
        (fit.shift, fit.certain, fit.lost),
        ((0, 0), (false, false), false)
    );
}

#[test]
fn uncertain_position_only_writes_cells_that_cannot_be_wrong() {
    let w = world();
    let frame = shot(&w, Pos::new(0, 0));
    let mut sure = IslandMap::new("确定");
    assert_eq!(write(&mut sure, &frame, Pos::new(0, 0), (0, 0), day(1)), 0);
    // 以为的位置差了一格，但知道自己可能差一格：写下去的都不会错。
    let mut unsure = IslandMap::new("不确定");
    let withheld = write(&mut unsure, &frame, Pos::new(1, 0), (1, 1), day(1));
    assert!(withheld > 0);
    let a = audit(&w, &unsure, w.rect());
    assert!(a.clear > 0 && a.clear < audit(&w, &sure, w.rect()).clear);
    assert_eq!(a.wrong, 0);
    assert!(
        unsure.cells().all(|(_, c)| c.status() == Status::Clear),
        "没把握时连“没看清”也不记"
    );
    // 不留余地硬写，就会写错。
    let mut careless = IslandMap::new("硬写");
    write(&mut careless, &frame, Pos::new(1, 0), (0, 0), day(1));
    assert!(audit(&w, &careless, w.rect()).wrong > 0);
}

#[test]
fn patterns_cover_the_region_from_the_base_outward() {
    let w = world();
    let fp = Lens::default().footprint(false).unwrap();
    for how in [Pattern::Rows, Pattern::Columns, Pattern::Spiral] {
        let shots = pattern(w.rect(), fp, 0.3, w.center, how);
        let mut seen = std::collections::HashSet::new();
        for s in &shots {
            seen.extend(fp.at(s.pos()).cells());
        }
        assert!(
            w.rect().cells().all(|p| seen.contains(&p)),
            "{how:?} 有漏的格"
        );
        let unique = shots
            .iter()
            .map(|s| (s.east, s.south))
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), shots.len(), "{how:?} 有重复的拍照点");
        let first = shots[0].pos();
        assert!(
            (first.east - w.center.east).abs() <= fp.width()
                && (first.south - w.center.south).abs() <= fp.depth()
                || how != Pattern::Spiral
        );
    }
}

#[test]
fn full_scan_is_accurate() {
    let w = world();
    let (map, stops, a, stats) = full_scan(&w, 1, Faults::default());
    assert_eq!(stops.last(), Some(&Stop::Done), "{stops:?}");
    assert!(
        !stops.contains(&Stop::LandedOut),
        "正常情况下不该在外面耗尽能量"
    );
    assert!(a.clear * 100 >= a.cells * 80, "{a:?}");
    assert!(a.wrong * 500 <= a.clear, "看清的格里读错不超过 0.2%：{a:?}");
    assert!(stats.trips > 1, "一管能量扫不完，要分趟");
    // 写成文件再读回来，一格不差。
    assert_eq!(IslandMap::from_json(&map.to_json()).unwrap(), map);
    // 同一颗种子，结果相同。
    assert_eq!(full_scan(&w, 1, Faults::default()).0, map);
}

/// 一趟趟飞，直到这一轮拍完；每趟之间把模型和进度存成文件再读回来，像重新打开软件一样。
fn finish(
    w: &World,
    seed: u64,
    map: &mut IslandMap,
    session: &mut Session,
    shots: &mut Vec<usize>,
) -> Vec<Stop> {
    let mut stops = Vec::new();
    while session.remaining() > 0 && stops.len() < 200 {
        *map = IslandMap::from_json(&map.to_json()).unwrap();
        *session = Session::from_json(&session.to_json()).unwrap();
        let mut sc = scanner(w, seed + stops.len() as u64);
        sc.place(w.center, true);
        let before = session.done.clone();
        let stop = sc.trip(map, session, w.center, day(2));
        shots.extend((0..before.len()).filter(|&i| session.done[i] && !before[i]));
        stops.push(stop);
        // 位置丢了的那一趟，当作有人把角色带回了出发点，下一趟接着扫。
        if stop == Stop::OutOfReach {
            break;
        }
    }
    stops
}

#[test]
fn interrupted_scan_resumes_without_repeating_or_losing() {
    let w = world();
    let fp = Lens::default().footprint(false).unwrap();
    for before_save in [false, true] {
        let mut map = IslandMap::new("续扫");
        let mut session = Session::plan(&map, w.rect(), fp, 0.3, w.center, Pattern::Spiral);
        let total = session.shots.len();
        // 第一趟：写完第 30 张后断开。
        let mut sc = scanner(&w, 5);
        sc.faults.disconnect_after = Some(30);
        sc.faults.disconnect_before_save = before_save;
        sc.place(w.center, true);
        assert_eq!(
            sc.trip(&mut map, &mut session, w.center, day(1)),
            Stop::Disconnected
        );
        let done_first = session.done.iter().filter(|d| **d).count();
        assert!(done_first > 10 && session.remaining() > 0);
        let kept = map.clone();
        // 重新打开，接着扫完。
        let mut shots = Vec::new();
        let stops = finish(&w, 100, &mut map, &mut session, &mut shots);
        assert_eq!(stops.last(), Some(&Stop::Done), "{stops:?}");
        // 不重复：续扫只拍没拍过的点，每个点只记一次。
        assert_eq!(shots.len(), total - done_first);
        shots.sort_unstable();
        shots.dedup();
        assert_eq!(shots.len(), total - done_first);
        // 不丢：断开前看清的格都还在，读数没被悄悄改掉。
        for (p, old) in kept.cells() {
            let new = map.get(p);
            if let Some(reading) = old.reading() {
                assert!(
                    new.reading() == Some(reading) || new.status() == Status::Conflict,
                    "{p:?}"
                );
            }
            assert!(new.date() >= old.date());
        }
        // 不错位：与真实情况对照。
        let a = audit(&w, &map, w.rect());
        assert!(a.wrong * 500 <= a.clear, "{a:?}");
        assert!(a.clear * 100 >= a.cells * 60, "{a:?}");
    }
}

#[test]
fn scan_continues_from_a_map_alone() {
    let w = world();
    let (mut map, _, first, _) = full_scan(&w, 2, Faults::default());
    // 只有模型文件、没有进度文件：重新排点时，已经看清的地方不再去。
    let fp = Lens::default().footprint(false).unwrap();
    let fresh = Session::plan(
        &IslandMap::new("空"),
        w.rect(),
        fp,
        0.3,
        w.center,
        Pattern::Spiral,
    );
    let again = Session::plan(&map, w.rect(), fp, 0.3, w.center, Pattern::Spiral);
    assert!(
        again.shots.len() * 4 < fresh.shots.len() * 3,
        "{} / {}",
        again.shots.len(),
        fresh.shots.len()
    );
    // 再扫一遍不会把看清的格变少，也不会多出读错的。
    let mut sc = scanner(&w, 9);
    sc.rescues = 3;
    sc.scan(&mut map, w.rect(), 0.3, w.center, day(5), 1);
    let second = audit(&w, &map, w.rect());
    assert!(second.clear + second.conflict >= first.clear + first.conflict);
    assert!(second.wrong * 500 <= second.clear, "{second:?}");
}

#[test]
fn dropped_frames_are_retaken() {
    let w = world();
    let faults = Faults {
        drop_frame: 0.2,
        ..Faults::default()
    };
    let (_, stops, a, stats) = full_scan(&w, 3, faults);
    assert_eq!(stops.last(), Some(&Stop::Done), "{stops:?}");
    assert!(stats.dropped > 20);
    assert!(
        a.clear * 100 >= a.cells * 80 && a.wrong * 500 <= a.clear,
        "{a:?}"
    );
}

#[test]
fn energy_running_out_early_keeps_progress() {
    let w = world();
    // 实际耗能是预计的 2.5 倍：回不到出发点，只能就地降落。
    let faults = Faults {
        energy_scale: 2.5,
        ..Faults::default()
    };
    let (_, stops, a, _) = full_scan(&w, 4, faults);
    assert!(stops.contains(&Stop::LandedOut), "{stops:?}");
    assert_eq!(stops.last(), Some(&Stop::Done), "{stops:?}");
    assert!(
        a.clear * 100 >= a.cells * 80 && a.wrong * 500 <= a.clear,
        "{a:?}"
    );
    // 降落那一刻能量没有用到负数：低于保留量就落地。
    let mut sc = scanner(&w, 4);
    sc.faults.energy_scale = 2.5;
    let mut map = IslandMap::new("t");
    let fp = Lens::default().footprint(false).unwrap();
    let mut session = Session::plan(&map, w.rect(), fp, 0.3, w.center, Pattern::Spiral);
    sc.place(w.center, true);
    let mut last = Stop::Done;
    for _ in 0..50 {
        last = sc.trip(&mut map, &mut session, w.center, day(1));
        if last == Stop::LandedOut {
            break;
        }
        sc.place(w.center, true);
    }
    assert_eq!(last, Stop::LandedOut);
    assert!(
        sc.energy > 0.0 && sc.energy < sc.flight.reserve,
        "{}",
        sc.energy
    );
}

#[test]
fn small_push_is_corrected_and_big_push_stops_the_scan() {
    let w = world();
    let run = |push: (usize, i32, i32)| {
        let mut sc = scanner(&w, 6);
        sc.faults.push = Some(push);
        let mut map = IslandMap::new("t");
        let stops = sc.scan(&mut map, w.rect(), 0.3, w.center, day(1), 0);
        (stops, audit(&w, &map, w.rect()), sc.stats.clone())
    };
    // 在中心附近（有房子和泥路可对）被推开一格：配准时挪回来，接着扫。
    let (stops, a, stats) = run((4, 1, 0));
    assert_eq!(stops.last(), Some(&Stop::Done), "{stops:?}");
    assert!(stats.shifted > 0);
    assert!(a.wrong * 500 <= a.clear, "{a:?}");
    // 被推开九格：发现对不上，停下等人确认，已扫的部分留着，没有写进错位的内容。
    let (stops, a, stats) = run((4, 9, 0));
    assert_eq!(stops, vec![Stop::Drifted]);
    assert_eq!(stats.frames, 4);
    assert!(a.clear > 100 && a.wrong * 100 <= a.clear, "{a:?}");
}

#[test]
fn heavy_drift_never_slips_in_silently() {
    let w = world();
    // 定位误差是程序预计的三倍多：要么被配准纠正，要么停下，不能悄悄写错一大片。
    let faults = Faults {
        drift: 0.05,
        ..Faults::default()
    };
    let (_, stops, a, stats) = full_scan(&w, 7, faults);
    assert!(stats.shifted > 0);
    assert!(a.wrong * 100 <= a.clear.max(100), "{a:?} {stops:?}");
}

#[test]
fn rescanning_points_out_a_changed_object() {
    let mut w = world();
    let (mut map, ..) = full_scan(&w, 8, Faults::default());
    // 找一格看清、空着、周围也都看清的草地，放上一件东西。
    let spot = w
        .rect()
        .cells()
        .find(|p| {
            p.east.abs().max(p.south.abs()) > 8
                && (-3..=3).all(|dz| {
                    (-3..=3).all(|dx| {
                        let q = Pos::new(p.east + dx, p.south + dz);
                        map.get(q).reading() == Some(w.truth(q)) && !w.truth(q).occupied
                    })
                })
        })
        .expect("总有一片看清的空地");
    w.set_object(spot, 2);
    let fp = Lens::default().footprint(false).unwrap();
    let mut session = Session {
        region: Rect {
            east: (spot.east, spot.east),
            south: (spot.south, spot.south),
        },
        shots: vec![island_sim::Shot {
            east: spot.east,
            south: spot.south - 1,
        }],
        done: vec![false],
    };
    assert!(fp.at(session.shots[0].pos()).contains(spot));
    // 从紧挨着的、位置确知的地方起飞：位置有把握，才敢说是东西变了。
    let base = session.shots[0].pos();
    let mut sc = Scanner::new(&w, exact(), Flight::default(), 1);
    sc.place(base, true);
    assert_eq!(sc.trip(&mut map, &mut session, base, day(9)), Stop::Done);
    assert_eq!(
        map.get(spot).status(),
        Status::Conflict,
        "变化要指出来，不能悄悄覆盖"
    );
    assert!(map.conflicts().contains(&spot));
}
