//! 规划器排出的分趟路线，交给模拟逐趟执行：不在外面耗尽能量，扫得完。
use island_map::{Date, IslandMap};
use island_sim::{Flight, Lens, Scanner, Session, Stop, World, scan::audit};
use scan_route::{End, Food, Pace, Pattern, Request, Scheme, Supply, View, plan};

#[test]
fn a_no_food_plan_runs_in_the_simulator() {
    let world = World::generate(2, 128, 128);
    let lens = Lens::default();
    let fp = lens.footprint(false).unwrap();
    let mut map = IslandMap::new("按方案扫");
    let req = Request {
        map: &IslandMap::new("空"),
        region: world.rect(),
        home: world.home,
        center: world.center,
        start: world.center,
        energy: 100.0,
        view: View {
            footprint: fp,
            overlap: 0.3,
            pattern: Pattern::Spiral,
        },
        food: Food::default(),
        supply: Supply {
            center_free_today: true,
            date_change: true,
        },
        pace: Pace::default(),
    };
    let p = plan(&req, Scheme::SupplyOnly);
    assert!(p.unreachable.is_empty() && p.trips.len() > 2);
    let mut sc = Scanner::new(&world, lens, Flight::default(), 3);
    let date = Date::new(2026, 2, 1).unwrap();
    let (mut worst, mut lost) = (f64::INFINITY, 0);
    for trip in &p.trips {
        // 补给点的位置是确知的；出发时的能量照方案给。
        sc.place(trip.from, false);
        sc.energy = trip.energy_start;
        let shots = trip.shots().collect::<Vec<_>>();
        let mut session = Session {
            region: world.rect(),
            done: vec![false; shots.len()],
            shots,
        };
        let stop = sc.trip(&mut map, &mut session, trip.to, date);
        // 位置丢失时停下（模拟里当作有人带回补给点）；除此之外每趟都应按方案拍完并回到补给点。
        match stop {
            Stop::Done => worst = worst.min(sc.energy),
            Stop::Drifted => lost += 1,
            other => panic!(
                "这一趟没按方案走完：{other:?}，剩 {} 张",
                session.remaining()
            ),
        }
        assert!(matches!(
            trip.end,
            End::RestAtCenter | End::ChangeDate | End::Finish
        ));
    }
    assert!(lost <= 2, "位置丢失 {lost} 次");
    assert!(
        worst >= sc.flight.reserve,
        "回到补给点时最少只剩 {worst:.1}%"
    );
    // 这里只飞方案里的一遍、不补扫，看清比例本来就只有四到六成；错得少才是要守住的。
    let a = audit(&world, &map, world.rect());
    assert!(
        a.clear * 100 >= a.cells * 35 && a.wrong * 500 <= a.clear,
        "{a:?}"
    );
}
