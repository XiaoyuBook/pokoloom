//! 合并规则：一致更新日期、不一致标矛盾、没看清不猜、人工改正优先。
use island_map::{Cell, Change, Date, IslandMap, Pos, Reading, Side, Sight, Status, Surface};
use proptest::prelude::*;

fn day(d: u8) -> Date {
    Date::new(2026, 12, d).unwrap()
}

fn grass(height: i16) -> Reading {
    Reading {
        height,
        surface: Surface::Grass,
        occupied: false,
    }
}

const P: Pos = Pos::new(-3, 40);

#[test]
fn consistent_rescan_only_updates_date() {
    let mut m = IslandMap::new("t");
    assert_eq!(m.observe(P, Sight::Clear(grass(4)), day(1)), Change::Filled);
    assert_eq!(
        m.observe(P, Sight::Clear(grass(4)), day(5)),
        Change::Confirmed
    );
    assert_eq!(
        m.get(P),
        Cell::Seen {
            reading: grass(4),
            date: day(5),
            manual: false
        }
    );
    // 较早的一致观测不会把日期改回去。
    m.observe(P, Sight::Clear(grass(4)), day(2));
    assert_eq!(m.get(P).date(), Some(day(5)));
}

#[test]
fn disagreement_becomes_conflict_not_overwrite() {
    let mut m = IslandMap::new("t");
    m.observe(P, Sight::Clear(grass(4)), day(1));
    assert_eq!(
        m.observe(P, Sight::Clear(grass(5)), day(2)),
        Change::Conflicted
    );
    assert_eq!(
        m.get(P),
        Cell::Conflict {
            kept: grass(4),
            kept_date: day(1),
            seen: grass(5),
            seen_date: day(2)
        }
    );
    assert_eq!(m.get(P).reading(), None, "矛盾格不给出可用读数");
    assert_eq!(m.conflicts(), vec![P]);
    // 再看到任何一边都仍是矛盾，只更新那一边的日期。
    assert_eq!(
        m.observe(P, Sight::Clear(grass(4)), day(3)),
        Change::StillConflict
    );
    assert_eq!(
        m.observe(P, Sight::Clear(grass(9)), day(4)),
        Change::StillConflict
    );
    assert_eq!(
        m.get(P),
        Cell::Conflict {
            kept: grass(4),
            kept_date: day(3),
            seen: grass(9),
            seen_date: day(4)
        }
    );
    // 只差一项（是否被占用）也算矛盾。
    let mut m = IslandMap::new("t");
    m.observe(P, Sight::Clear(grass(4)), day(1));
    let taken = Reading {
        occupied: true,
        ..grass(4)
    };
    assert_eq!(
        m.observe(P, Sight::Clear(taken), day(2)),
        Change::Conflicted
    );
}

#[test]
fn unclear_never_guesses_and_never_erases() {
    let mut m = IslandMap::new("t");
    assert_eq!(m.observe(P, Sight::Unclear, day(1)), Change::MarkedUnclear);
    assert_eq!(m.get(P), Cell::Unclear { date: day(1) });
    assert_eq!(m.get(P).status(), Status::Unknown);
    assert_eq!(m.get(P).reading(), None);
    m.observe(P, Sight::Clear(grass(2)), day(2));
    assert_eq!(m.observe(P, Sight::Unclear, day(3)), Change::None);
    assert_eq!(m.get(P).reading(), Some(grass(2)));
    assert_eq!(m.get(P).date(), Some(day(2)), "没看清不算一次测量");
}

#[test]
fn manual_fix_survives_scans_and_resolves_conflict() {
    let mut m = IslandMap::new("t");
    m.observe(P, Sight::Clear(grass(4)), day(1));
    m.observe(P, Sight::Clear(grass(5)), day(2));
    assert!(m.correct(P, grass(6), day(3)));
    let fixed = m.get(P);
    assert!(fixed.is_manual());
    assert_eq!(
        m.observe(P, Sight::Clear(grass(5)), day(9)),
        Change::ManualKept { differs: true }
    );
    assert_eq!(
        m.observe(P, Sight::Clear(grass(6)), day(9)),
        Change::ManualKept { differs: false }
    );
    assert_eq!(
        m.observe(P, Sight::Unclear, day(9)),
        Change::ManualKept { differs: false }
    );
    assert_eq!(m.get(P), fixed);
    // 再次人工改正才会变；忘掉以后可以重扫。
    m.correct(P, grass(7), day(10));
    assert_eq!(m.get(P).reading(), Some(grass(7)));
    m.forget(P);
    assert_eq!(m.get(P), Cell::Unseen);
    assert_eq!(m, IslandMap::new("t"), "全空的块不留痕迹");
}

#[test]
fn resolve_picks_a_side() {
    let mut m = IslandMap::new("t");
    m.observe(P, Sight::Clear(grass(4)), day(1));
    assert!(!m.resolve(P, Side::Seen), "不矛盾的格没有可裁定的");
    m.observe(P, Sight::Clear(grass(5)), day(2));
    assert!(m.resolve(P, Side::Seen));
    assert_eq!(
        m.get(P),
        Cell::Seen {
            reading: grass(5),
            date: day(2),
            manual: false
        }
    );
}

#[test]
fn merge_reports_what_happened() {
    let (a, b, c, d) = (
        Pos::new(0, 0),
        Pos::new(31, 0),
        Pos::new(32, 0),
        Pos::new(-1, -1),
    );
    let mut old = IslandMap::new("旧");
    old.observe(a, Sight::Clear(grass(1)), day(1));
    old.observe(b, Sight::Clear(grass(1)), day(1));
    old.correct(c, grass(1), day(1));
    let mut new = IslandMap::new("新");
    new.observe(a, Sight::Clear(grass(1)), day(2));
    new.observe(b, Sight::Clear(grass(2)), day(2));
    new.observe(c, Sight::Clear(grass(2)), day(2));
    new.observe(d, Sight::Clear(grass(3)), day(2));
    let report = old.merge(&new);
    assert_eq!((report.filled, report.confirmed), (1, 1));
    assert_eq!(report.conflicts, vec![b]);
    assert_eq!(report.manual_disagreed, vec![c]);
    assert_eq!(old.get(a).date(), Some(day(2)));
    assert_eq!(old.get(c).reading(), Some(grass(1)));
    assert_eq!(old.name, "旧");
    // 对方的人工改正优先于自己的扫描读数，也能了结矛盾。
    let mut fix = IslandMap::new("改");
    fix.correct(b, grass(2), day(3));
    assert_eq!(old.merge(&fix).manual_taken, 1);
    assert!(old.get(b).is_manual());
    // 两边都人工改过：较新的赢，同一天保留自己的。
    let mut older = IslandMap::new("更早");
    older.correct(b, grass(8), day(2));
    old.merge(&older);
    assert_eq!(old.get(b).reading(), Some(grass(2)));
    let mut same_day = IslandMap::new("同日");
    same_day.correct(b, grass(8), day(3));
    old.merge(&same_day);
    assert_eq!(old.get(b).reading(), Some(grass(2)));
}

#[test]
fn rejects_out_of_range() {
    let mut m = IslandMap::new("t");
    let far = Pos::new(island_map::LIMIT + 1, 0);
    assert_eq!(m.observe(far, Sight::Clear(grass(0)), day(1)), Change::None);
    assert!(!m.correct(P, grass(i16::MAX), day(1)));
    assert_eq!(m, IslandMap::new("t"));
    assert!(m.correct(
        Pos::new(-island_map::LIMIT, island_map::LIMIT),
        grass(0),
        day(1)
    ));
}

// ---------- 属性测试 ----------

fn reading() -> impl Strategy<Value = Reading> {
    // 取值故意少，容易撞上“一致”和“矛盾”两种情况。
    (
        0i16..3,
        prop::sample::select(vec![Surface::Grass, Surface::Path, Surface::Water]),
        any::<bool>(),
    )
        .prop_map(|(height, surface, occupied)| Reading {
            height,
            surface,
            occupied,
        })
}

#[derive(Clone, Debug)]
enum Op {
    See(Pos, Sight, Date),
    Fix(Pos, Reading, Date),
    Forget(Pos),
    Resolve(Pos, bool),
}

fn pos() -> impl Strategy<Value = Pos> {
    // 跨过块边界和正负号。
    (
        prop::sample::select(vec![-33, -32, -1, 0, 1, 31, 32]),
        -1i32..2,
    )
        .prop_map(|(e, s)| Pos::new(e, s))
}

fn date() -> impl Strategy<Value = Date> {
    (1u8..6).prop_map(day)
}

fn sight() -> impl Strategy<Value = Sight> {
    prop_oneof![1 => Just(Sight::Unclear), 4 => reading().prop_map(Sight::Clear)]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        8 => (pos(), sight(), date()).prop_map(|(p, s, d)| Op::See(p, s, d)),
        2 => (pos(), reading(), date()).prop_map(|(p, r, d)| Op::Fix(p, r, d)),
        1 => pos().prop_map(Op::Forget),
        1 => (pos(), any::<bool>()).prop_map(|(p, b)| Op::Resolve(p, b)),
    ]
}

fn build(ops: &[Op]) -> IslandMap {
    let mut m = IslandMap::new("随机");
    for op in ops {
        match op.clone() {
            Op::See(p, s, d) => {
                m.observe(p, s, d);
            }
            Op::Fix(p, r, d) => {
                m.correct(p, r, d);
            }
            Op::Forget(p) => m.forget(p),
            Op::Resolve(p, kept) => {
                m.resolve(p, if kept { Side::Kept } else { Side::Seen });
            }
        }
    }
    m
}

fn map() -> impl Strategy<Value = IslandMap> {
    prop::collection::vec(op(), 0..60).prop_map(|ops| build(&ops))
}

proptest! {
    #[test]
    fn file_round_trip(m in map()) {
        let text = m.to_json();
        let back = IslandMap::from_json(&text).unwrap();
        prop_assert_eq!(&back, &m);
        prop_assert_eq!(back.to_json(), text);
    }

    #[test]
    fn merge_is_idempotent_and_empty_is_identity(m in map()) {
        let mut twice = m.clone();
        twice.merge(&m);
        prop_assert_eq!(&twice, &m);
        let mut with_empty = m.clone();
        with_empty.merge(&IslandMap::new("空"));
        prop_assert_eq!(&with_empty, &m);
        let mut from_empty = IslandMap::new("随机");
        from_empty.merge(&m);
        prop_assert_eq!(&from_empty, &m);
    }

    /// 只看扫描观测时，一格的结局由它看到过的读数集合决定，与先后无关。
    #[test]
    fn scans_never_overwrite_silently(sights in prop::collection::vec((sight(), date()), 0..12)) {
        let mut m = IslandMap::new("t");
        for (s, d) in &sights {
            m.observe(P, *s, *d);
        }
        let clear = sights.iter().filter_map(|(s, d)| match s {
            Sight::Clear(r) => Some((*r, *d)),
            Sight::Unclear => None,
        }).collect::<Vec<_>>();
        let distinct = clear.iter().map(|(r, _)| *r).collect::<std::collections::HashSet<_>>();
        match distinct.len() {
            0 => prop_assert_eq!(m.get(P).status(), Status::Unknown),
            1 => prop_assert_eq!(m.get(P), Cell::Seen {
                reading: clear[0].0,
                date: clear.iter().map(|(_, d)| *d).max().unwrap(),
                manual: false,
            }),
            _ => {
                let Cell::Conflict { kept, seen, .. } = m.get(P) else {
                    return Err(TestCaseError::fail("读数不一却没有标矛盾"));
                };
                prop_assert_eq!(kept, clear[0].0, "先有的读数留着");
                prop_assert!(distinct.contains(&seen) && seen != kept);
            }
        }
    }

    #[test]
    fn manual_cells_survive_any_scan_or_merge(
        fix in reading(), d in date(),
        scans in prop::collection::vec((sight(), date()), 0..12),
        other in prop::collection::vec((pos(), sight(), date()), 0..40),
    ) {
        let mut m = IslandMap::new("t");
        let at = Pos::new(0, 0);
        m.correct(at, fix, d);
        let before = m.get(at);
        for (s, when) in scans {
            m.observe(at, s, when);
        }
        let mut scanned = IslandMap::new("扫");
        for (p, s, when) in other {
            scanned.observe(p, s, when);
        }
        m.merge(&scanned);
        prop_assert_eq!(m.get(at), before);
    }

    /// 看清过的格不会因为合并或再扫描变回未知；状态与合并方向无关。
    #[test]
    fn merge_is_monotone_and_status_commutes(a in map(), b in map()) {
        let (mut ab, mut ba) = (a.clone(), b.clone());
        let report = ab.merge(&b);
        ba.merge(&a);
        for e in -34..34 {
            for s in -2..3 {
                let p = Pos::new(e, s);
                prop_assert_eq!(ab.get(p).status(), ba.get(p).status());
                if a.get(p).status() != Status::Unknown || b.get(p).status() != Status::Unknown {
                    prop_assert_ne!(ab.get(p).status(), Status::Unknown);
                }
                if a.get(p).is_manual() {
                    prop_assert!(ab.get(p).is_manual());
                }
                // 两边扫描读数不同，必是矛盾。
                if let (Some(x), Some(y)) = (a.get(p).reading(), b.get(p).reading())
                    && x != y && !a.get(p).is_manual() && !b.get(p).is_manual() {
                    prop_assert_eq!(ab.get(p).status(), Status::Conflict);
                    prop_assert!(report.conflicts.contains(&p));
                }
            }
        }
    }
}
