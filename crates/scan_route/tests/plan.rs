//! 规划器：返回能量永不为负、覆盖无遗漏、三种食物情况都出方案。
use island_map::{Date, IslandMap, Pos, Reading, Sight, Status, Surface};
use proptest::prelude::*;
use scan_route::{
    End, Food, Footprint, Pace, Pattern, Plan, Rect, Request, Scheme, Step, Supply, View, pick,
    plan, plan_all,
};
use std::collections::HashSet;

fn view() -> View {
    View {
        footprint: Footprint {
            east: (-7, 7),
            south: (-4, 4),
        },
        overlap: 0.3,
        pattern: Pattern::Spiral,
    }
}

fn square(half: i32) -> Rect {
    Rect {
        east: (-half, half - 1),
        south: (-half, half - 1),
    }
}

fn request(map: &IslandMap, half: i32, food: Food) -> Request<'_> {
    Request {
        map,
        region: square(half),
        home: Pos::new(-25, 30),
        center: Pos::new(0, 0),
        start: Pos::new(0, 0),
        energy: 100.0,
        view: view(),
        food,
        supply: Supply {
            center_free_today: true,
            date_change: true,
        },
        pace: Pace::default(),
    }
}

/// 独立于规划器的算法：两点之间飞一趟的秒数。
fn seconds(p: &Pace, a: Pos, b: Pos) -> f64 {
    let run = f64::from(b.east - a.east).hypot(f64::from(b.south - a.south));
    let stops = if p.fix_every > 0.0 {
        (run / p.fix_every).floor()
    } else {
        0.0
    };
    run / p.speed * p.terrain + stops * p.settle
}

/// 照着方案走一遍账，核对每一条承诺。返回拍过的点。
fn replay(req: &Request, plan: &Plan) -> Result<Vec<Pos>, String> {
    let p = &req.pace;
    let (mut at, mut energy, mut left) = (req.start, req.energy, req.food);
    let (mut center_free, mut total, mut shot) = (req.supply.center_free_today, 0.0, Vec::new());
    let stock = |f: &Food| {
        f64::from(f.meals) * 100.0 + f64::from(f.carrots) * 75.0 + f64::from(f.berries) * 25.0
    };
    let eps = 1e-6;
    for (n, trip) in plan.trips.iter().enumerate() {
        let fail = |why: String| Err(format!("第 {} 趟：{why}", n + 1));
        if trip.from != at || (trip.energy_start - energy).abs() > eps {
            return fail(format!("出发点或出发能量不对：{:?} {energy}", trip.from));
        }
        if trip.to != req.home && trip.to != req.center && trip.to != trip.from {
            return fail("没有回到补给点".into());
        }
        let began = total;
        for (i, step) in trip.steps.iter().enumerate() {
            match *step {
                Step::Shoot(s) => {
                    let t = seconds(p, at, s.pos()) + p.settle;
                    energy -= t * p.drain;
                    total += t;
                    at = s.pos();
                    shot.push(at);
                    if energy < p.reserve - eps {
                        return fail(format!("拍第 {} 张后能量只剩 {energy:.2}", shot.len()));
                    }
                    // 回得去：能量够，或者包里的食物补得上。
                    let back = seconds(p, at, trip.to) * p.drain;
                    if energy - back < p.reserve - eps
                        && energy + stock(&left) - back < p.reserve - eps
                    {
                        return fail(format!("在 {at:?} 回不去了：{energy:.2} 回程要 {back:.2}"));
                    }
                    if plan.scheme == Scheme::SupplyOnly && energy - back < p.reserve - eps {
                        return fail("没有食物时没留够返回的能量".into());
                    }
                }
                Step::Eat {
                    meals,
                    carrots,
                    berries,
                } => {
                    if plan.scheme == Scheme::SupplyOnly {
                        return fail("不该吃东西".into());
                    }
                    if meals > left.meals || carrots > left.carrots || berries > left.berries {
                        return fail("吃的比带的多".into());
                    }
                    // 真的不够走下一步才吃。
                    let next = match trip.steps.get(i + 1) {
                        Some(Step::Shoot(s)) => (seconds(p, at, s.pos()) + p.settle) * p.drain,
                        _ => seconds(p, at, trip.to) * p.drain * p.margin,
                    };
                    if energy >= next + p.reserve + eps {
                        return fail(format!("能量 {energy:.2} 还够走下一步（{next:.2}）就吃了"));
                    }
                    left.meals -= meals;
                    left.carrots -= carrots;
                    left.berries -= berries;
                    // 先料理、再红萝卜、最后树果；除了第一口，不吃会溢出一截的。
                    for (count, gain) in [(meals, 100.0), (carrots, 75.0), (berries, 25.0)] {
                        for _ in 0..count {
                            if energy + gain > 105.0 + eps && energy >= next + p.reserve {
                                return fail(format!("能量 {energy:.2} 时又吃了回 {gain} 的"));
                            }
                            energy = (energy + gain).min(100.0);
                        }
                    }
                    total += f64::from(meals + carrots + berries) * p.eat;
                }
            }
        }
        let t = seconds(p, at, trip.to);
        energy -= t * p.drain;
        total += t;
        at = trip.to;
        if energy < p.reserve - eps && !(trip.steps.is_empty() && trip.to == trip.from) {
            return fail(format!("回到补给点时能量只剩 {energy:.2}"));
        }
        if (trip.energy_end - energy).abs() > eps {
            return fail(format!(
                "记的结束能量 {} 与实际 {energy} 不符",
                trip.energy_end
            ));
        }
        match trip.end {
            End::Finish if n + 1 != plan.trips.len() => return fail("没到最后就结束".into()),
            End::Finish => {}
            End::RestAtCenter => {
                if !center_free || at != req.center {
                    return fail("今天已经在中心休息过，或者人不在中心".into());
                }
                center_free = false;
                energy = 100.0;
                total += p.rest;
            }
            End::ChangeDate => {
                if !req.supply.date_change {
                    return fail("没同意调日期".into());
                }
                center_free = true;
                energy = 100.0;
                at = req.home;
                total += p.date;
            }
            End::WaitNextDay => {
                energy = 100.0;
                at = req.center;
                total += p.rest;
            }
        }
        if (trip.seconds - (total - began)).abs() > 1e-3 {
            return fail(format!(
                "用时 {} 与实际 {} 不符",
                trip.seconds,
                total - began
            ));
        }
    }
    let count = |f: &dyn Fn(&End) -> bool| plan.trips.iter().filter(|t| f(&t.end)).count() as u32;
    let waits = count(&|e| *e == End::WaitNextDay);
    if (plan.seconds - total).abs() > 1e-3
        || plan.eaten.meals != req.food.meals - left.meals
        || plan.eaten.carrots != req.food.carrots - left.carrots
        || plan.eaten.berries != req.food.berries - left.berries
        || plan.center_rests != count(&|e| *e == End::RestAtCenter) + waits
        || plan.date_changes != count(&|e| *e == End::ChangeDate)
        || plan.days_waited != waits
    {
        return Err("合计与各趟对不上".into());
    }
    Ok(shot)
}

/// 区域里每一个还没看清的格，都落在某张照片里。
fn covers(req: &Request, shots: &[Pos]) -> bool {
    let seen = shots
        .iter()
        .flat_map(|s| req.view.footprint.at(*s).cells())
        .collect::<HashSet<_>>();
    req.region
        .cells()
        .all(|p| req.map.get(p).status() == Status::Clear || seen.contains(&p))
}

fn check(req: &Request, plan: &Plan) -> Vec<Pos> {
    let shots = replay(req, plan).unwrap_or_else(|why| panic!("{:?}：{why}", plan.scheme));
    assert!(
        plan.unreachable.is_empty(),
        "{:?} 有够不着的点",
        plan.scheme
    );
    assert!(covers(req, &shots), "{:?} 有漏的格", plan.scheme);
    assert_eq!(
        shots.iter().collect::<HashSet<_>>().len(),
        shots.len(),
        "有重复的拍照点"
    );
    assert_eq!(plan.shots, shots.len());
    shots
}

#[test]
fn no_food_still_finishes_with_center_and_date() {
    let map = IslandMap::new("空");
    let req = request(&map, 120, Food::default());
    assert_eq!(pick(&req), Scheme::SupplyOnly);
    let p = plan(&req, Scheme::SupplyOnly);
    check(&req, &p);
    assert!(p.trips.len() > 3 && p.eaten.is_empty());
    // 第一趟从中心出发，回中心休息；之后调日期，从家出发，再回中心。
    let ends = p.trips.iter().map(|t| t.end).collect::<Vec<_>>();
    assert_eq!(
        ends[..3],
        [End::RestAtCenter, End::ChangeDate, End::RestAtCenter]
    );
    assert_eq!(p.trips[2].from, req.home);
    assert_eq!(*ends.last().unwrap(), End::Finish);
    assert!(p.center_rests >= p.date_changes && p.days_waited == 0);
    // 每趟都留着保留量回到补给点。
    assert!(p.trips.iter().all(|t| t.energy_end >= req.pace.reserve));
}

#[test]
fn without_date_change_it_waits_for_the_next_day() {
    let map = IslandMap::new("空");
    let mut req = request(&map, 120, Food::default());
    req.supply.date_change = false;
    let p = plan(&req, Scheme::SupplyOnly);
    check(&req, &p);
    assert_eq!(p.date_changes, 0);
    assert!(p.days_waited > 0, "只靠中心，一天一管，要等好几天");
    let with_date = plan(&request(&map, 120, Food::default()), Scheme::SupplyOnly);
    assert!(p.trips.len() >= with_date.trips.len());
}

#[test]
fn plenty_of_food_scans_in_one_go() {
    let map = IslandMap::new("空");
    let req = request(
        &map,
        120,
        Food {
            meals: 30,
            carrots: 0,
            berries: 0,
        },
    );
    assert_eq!(pick(&req), Scheme::EatInPlace);
    let p = plan(&req, Scheme::EatInPlace);
    check(&req, &p);
    assert_eq!((p.trips.len(), p.center_rests, p.date_changes), (1, 0, 0));
    assert!(
        p.eaten.meals > 0 && p.eaten.meals < 30,
        "吃到够用为止，不多吃"
    );
    let none = plan(&req, Scheme::SupplyOnly);
    assert!(p.seconds < none.seconds, "原地吃最省时间");
    // 推荐的排第一，其余方案也给出来供改选。
    let all = plan_all(&req);
    assert_eq!(
        all.iter().map(|p| p.scheme).collect::<Vec<_>>(),
        [Scheme::EatInPlace, Scheme::Mixed, Scheme::SupplyOnly]
    );
}

#[test]
fn partial_food_goes_to_the_far_places() {
    let map = IslandMap::new("空");
    let req = request(
        &map,
        120,
        Food {
            meals: 2,
            carrots: 1,
            berries: 2,
        },
    );
    assert_eq!(pick(&req), Scheme::Mixed);
    let p = plan(&req, Scheme::Mixed);
    let shots = check(&req, &p);
    assert!(p.eaten.meals + p.eaten.carrots + p.eaten.berries > 0);
    assert!(
        p.center_rests + p.date_changes > 0,
        "食物不够，还要靠补给点"
    );
    let none = plan(&req, Scheme::SupplyOnly);
    assert!(p.seconds < none.seconds && p.trips.len() <= none.trips.len());
    // 吃东西的地方比拍照点的平均位置离补给点更远。
    let far = |at: Pos| {
        let d = |b: Pos| f64::from(at.east - b.east).hypot(f64::from(at.south - b.south));
        d(req.home).min(d(req.center))
    };
    let mean = shots.iter().map(|s| far(*s)).sum::<f64>() / shots.len() as f64;
    let mut at = req.start;
    let mut eaten_at = Vec::new();
    for step in p.trips.iter().flat_map(|t| &t.steps) {
        match step {
            Step::Shoot(s) => at = s.pos(),
            Step::Eat { .. } => eaten_at.push(far(at)),
        }
    }
    assert!(eaten_at.iter().all(|d| *d > mean), "{eaten_at:?} / {mean}");
}

#[test]
fn only_berries_are_eaten_several_at_a_time_without_waste() {
    let map = IslandMap::new("空");
    let req = request(
        &map,
        60,
        Food {
            meals: 0,
            carrots: 0,
            berries: 40,
        },
    );
    let p = plan(&req, pick(&req));
    check(&req, &p);
    let bites = p
        .trips
        .iter()
        .flat_map(|t| &t.steps)
        .filter_map(|s| match s {
            Step::Eat { berries, .. } => Some(*berries),
            Step::Shoot(_) => None,
        });
    let bites = bites.collect::<Vec<_>>();
    assert!(
        bites.iter().any(|b| *b >= 2),
        "一颗只回 25%，要连着吃：{bites:?}"
    );
    assert!(bites.iter().all(|b| *b <= 4), "四颗就满了：{bites:?}");
    assert!(p.eaten.berries < 40);
}

#[test]
fn known_cells_are_not_visited_again() {
    let date = Date::new(2026, 1, 1).unwrap();
    let ground = Sight::Clear(Reading {
        height: 0,
        surface: Surface::Grass,
        occupied: false,
    });
    let mut map = IslandMap::new("扫过一半");
    let whole = request(&map, 60, Food::default());
    let before = plan(&whole, Scheme::SupplyOnly).shots;
    for p in square(60).cells().filter(|p| p.east < 0) {
        map.observe(p, ground, date);
    }
    let req = request(&map, 60, Food::default());
    let p = plan(&req, Scheme::SupplyOnly);
    let shots = check(&req, &p);
    assert!(p.shots * 10 < before * 7, "{} / {before}", p.shots);
    assert!(
        shots.iter().all(|s| s.east + 7 >= 0),
        "西半边已经看清，不用再去"
    );
    // 没看清和矛盾的格还要去。
    map.observe(
        Pos::new(-40, -40),
        Sight::Clear(Reading {
            height: 3,
            surface: Surface::Grass,
            occupied: false,
        }),
        date,
    );
    assert_eq!(map.get(Pos::new(-40, -40)).status(), Status::Conflict);
    let req = request(&map, 60, Food::default());
    assert!(
        replay(&req, &plan(&req, Scheme::SupplyOnly))
            .unwrap()
            .iter()
            .any(|s| s.east < -30)
    );
    // 全都看清了：没有要飞的。
    for p in square(60).cells() {
        map.correct(
            p,
            Reading {
                height: 0,
                surface: Surface::Grass,
                occupied: false,
            },
            date,
        );
    }
    let req = request(&map, 60, Food::default());
    let p = plan(&req, Scheme::SupplyOnly);
    assert!(p.trips.is_empty() && p.seconds == 0.0);
}

#[test]
fn starting_low_on_energy_refuels_first() {
    let map = IslandMap::new("空");
    let mut req = request(&map, 60, Food::default());
    req.energy = 3.0;
    let p = plan(&req, Scheme::SupplyOnly);
    check(&req, &p);
    assert!(p.trips[0].steps.is_empty() && p.trips[0].end == End::RestAtCenter);
    // 人在家、能量不够：调日期。
    req.start = req.home;
    let p = plan(&req, Scheme::SupplyOnly);
    check(&req, &p);
    assert_eq!(p.trips[0].end, End::ChangeDate);
}

#[test]
fn too_far_is_reported_not_attempted() {
    let map = IslandMap::new("空");
    let mut req = request(&map, 30, Food::default());
    // 把区域挪到一管能量飞得到、但飞不了来回的地方。
    req.region = Rect {
        east: (600, 630),
        south: (0, 30),
    };
    let p = plan(&req, Scheme::SupplyOnly);
    assert!(replay(&req, &p).is_ok());
    assert!(!p.unreachable.is_empty() && p.trips.is_empty());
    // 有食物就去得了。
    req.food = Food {
        meals: 40,
        carrots: 0,
        berries: 0,
    };
    let p = plan(&req, Scheme::EatInPlace);
    check(&req, &p);
}

#[allow(clippy::type_complexity)]
fn any_request() -> impl Strategy<
    Value = (
        i32,
        (i32, i32),
        bool,
        f64,
        (u32, u32, u32),
        (bool, bool),
        f64,
        u8,
        (i32, i32),
    ),
> {
    (
        10i32..90,
        (-80i32..80, -80i32..80),
        any::<bool>(),
        0.0f64..100.0,
        (0u32..6, 0u32..6, 0u32..12),
        (any::<bool>(), any::<bool>()),
        0.0f64..0.6,
        0u8..3,
        (2i32..9, 1i32..6),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]
    /// 任意输入下，三种方案都守住同样的承诺。
    #[test]
    fn every_plan_keeps_its_promises((half, home, at_home, energy, food, supply, overlap, how, fp) in any_request()) {
        let map = IslandMap::new("空");
        let home = Pos::new(home.0, home.1);
        let req = Request {
            map: &map,
            region: square(half),
            home,
            center: Pos::new(0, 0),
            start: if at_home { home } else { Pos::new(0, 0) },
            energy,
            view: View {
                footprint: Footprint { east: (-fp.0, fp.0), south: (-fp.1, fp.1) },
                overlap,
                pattern: [Pattern::Rows, Pattern::Columns, Pattern::Spiral][how as usize],
            },
            food: Food { meals: food.0, carrots: food.1, berries: food.2 },
            supply: Supply { center_free_today: supply.0, date_change: supply.1 },
            pace: Pace::default(),
        };
        let plans = plan_all(&req);
        prop_assert_eq!(plans[0].scheme, pick(&req));
        prop_assert!(plans.iter().any(|p| p.scheme == Scheme::SupplyOnly), "没有食物的方案总要给");
        for p in &plans {
            let shots = replay(&req, p).map_err(|why| TestCaseError::fail(format!("{:?}：{why}", p.scheme)))?;
            // 这么小的区域，不靠食物也够得着，必须扫完。
            prop_assert!(p.unreachable.is_empty());
            prop_assert!(covers(&req, &shots));
            prop_assert_eq!(shots.iter().collect::<HashSet<_>>().len(), shots.len());
            prop_assert!(p.eaten.meals <= food.0 && p.eaten.carrots <= food.1 && p.eaten.berries <= food.2);
            if !supply.1 {
                prop_assert_eq!(p.date_changes, 0);
            }
        }
    }
}
