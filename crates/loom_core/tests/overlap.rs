//! Overlap checks compared with the plain pairwise definition they replaced (#38).
use loom_core::blueprint::{Dimensions, Entity, Fill, MAX_ERRORS_PER_CODE, Zone, ZoneKind};
use loom_core::{Blueprint, BlueprintError, CapabilityLevel, Catalog, GridBox, Point, RotationDeg};
use std::collections::{BTreeMap, BTreeSet};

const SAMPLE: &str = include_str!("../../../tools/catalog/samples/catalog.sample.json");
const GROUND: &str = include_str!("../../../examples/blueprint_m1_ground_10x10.json");
const BENCHES: &str = include_str!("../../../examples/blueprint_rotating_furniture.json");
const PAIR_CODES: [&str; 4] = [
    "geometry_conflict",
    "zone_conflict",
    "keep_overlap",
    "must_be_empty_overlap",
];

fn end(b: &GridBox) -> Option<[u32; 3]> {
    Some([
        b.min.width_x.checked_add(b.size.width_x)?,
        b.min.height_y.checked_add(b.size.height_y)?,
        b.min.depth_z.checked_add(b.size.depth_z)?,
    ])
}
fn overlap(a: &GridBox, b: &GridBox) -> bool {
    let (Some(ae), Some(be)) = (end(a), end(b)) else {
        return true;
    };
    let start = |b: &GridBox| [b.min.width_x, b.min.height_y, b.min.depth_z];
    let (a, b) = (start(a), start(b));
    (0..3).all(|k| a[k] < be[k] && b[k] < ae[k])
}
fn occupied(b: &Blueprint, c: &Catalog) -> Vec<(String, GridBox)> {
    let fills = b.fills.iter().enumerate();
    let mut out: Vec<_> = fills
        .map(|(i, f)| (format!("fills[{i}]"), f.bounds.clone()))
        .collect();
    for (i, e) in b.entities.iter().enumerate() {
        let p = c.placeable(&e.placeable_id).unwrap();
        let d = &p.rotation.bounds_by_deg[&u16::from(e.rotation_deg).to_string()];
        let size = Dimensions {
            width_x: d.width,
            height_y: d.height,
            depth_z: d.depth,
        };
        let min = e.at.clone();
        out.push((format!("entities[{i}]({})", e.uid), GridBox { min, size }));
    }
    out
}

type Row = (&'static str, String, String);
fn row(e: &BlueprintError) -> Row {
    (e.code, e.path.clone(), e.message.clone())
}

/// The complete error list of the original pairwise loops. Errors of single boxes are
/// taken from `singles`, whose code did not change.
fn pairwise(b: &Blueprint, c: &Catalog, singles: &[Row]) -> Vec<Row> {
    let boxes = occupied(b, c);
    let (mut out, zone_singles): (Vec<Row>, Vec<Row>) = singles
        .iter()
        .cloned()
        .partition(|(_, path, _)| !path.starts_with("zones["));
    for (i, (name, a)) in boxes.iter().enumerate() {
        for (other, b) in &boxes[i + 1..] {
            if overlap(a, b) {
                let message = format!("{a:?} overlaps {other} {b:?}");
                out.push(("geometry_conflict", name.clone(), message));
            }
        }
    }
    for (i, z) in b.zones.iter().enumerate() {
        let path = format!("zones[{i}]");
        let own = |p: &str| p == path || p == format!("{path}.bounds");
        out.extend(zone_singles.iter().filter(|(_, p, _)| own(p)).cloned());
        let code = match z.kind {
            ZoneKind::Place => continue,
            ZoneKind::Keep => "keep_overlap",
            ZoneKind::MustBeEmpty => "must_be_empty_overlap",
        };
        for prior in &b.zones[..i] {
            if prior.kind != ZoneKind::Place
                && prior.kind != z.kind
                && overlap(&prior.bounds, &z.bounds)
            {
                let message = "keep and must_be_empty zones intersect".to_owned();
                out.push(("zone_conflict", path.clone(), message));
            }
        }
        for (name, b) in &boxes {
            if overlap(&z.bounds, b) {
                let message = format!("zone overlaps planned occupancy at {name} {b:?}");
                out.push((code, path.clone(), message));
            }
        }
    }
    out
}

/// Returns the codes that did not fit.
fn check(b: &Blueprint, c: &Catalog, context: &str) -> BTreeSet<&'static str> {
    let report = b.diagnose(c);
    let actual: Vec<_> = report.errors.iter().map(row).collect();
    let singles: Vec<_> = actual
        .iter()
        .filter(|e| !PAIR_CODES.contains(&e.0))
        .cloned()
        .collect();
    let all = pairwise(b, c, &singles);
    let mut counts = BTreeMap::new();
    let listed: Vec<_> = all
        .iter()
        .filter(|e| {
            let n = counts.entry(e.0).or_insert(0);
            *n += 1;
            *n <= MAX_ERRORS_PER_CODE
        })
        .cloned()
        .collect();
    assert!(
        actual == listed,
        "{context}: listed errors differ\n{b:?}\nactual {}, expected {}, first difference {:?}",
        actual.len(),
        listed.len(),
        actual.iter().zip(&listed).find(|(a, b)| a != b)
    );
    assert_eq!(report.error_total, all.len() as u64, "{context}");

    // Omitting errors must not change what the plan is allowed to do.
    let codes: BTreeSet<_> = all.iter().map(|e| e.0).collect();
    for code in &codes {
        assert!(report.capability.reasons.iter().any(|r| r == code));
    }
    if all.is_empty() {
        assert_eq!(b.validate(c).unwrap(), report.entries);
        assert_eq!(b.capability(c).unwrap(), report.capability);
    } else {
        assert_eq!(report.capability.level, CapabilityLevel::ViewOnly);
        for entry in &report.entries {
            assert_eq!(entry.level, CapabilityLevel::ViewOnly);
            assert_eq!(entry.reasons.last().unwrap(), "invalid_blueprint");
        }
        for errors in [b.validate(c).unwrap_err(), b.capability(c).unwrap_err()] {
            let marker = errors.last().unwrap().code == "errors_truncated";
            assert_eq!(marker, all.len() > listed.len(), "{context}");
            assert_eq!(errors.len(), listed.len() + usize::from(marker));
            assert_eq!(&errors[..listed.len()], &report.errors[..]);
            if marker {
                assert_eq!(errors.last().unwrap().path, "$");
            }
        }
    }
    let over = |code: &&str| counts[code] > MAX_ERRORS_PER_CODE;
    codes.into_iter().filter(over).collect()
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) % u64::from(n)) as u32
    }
}

/// `degenerate` also produces zero-size, overflowing and out-of-bounds boxes.
fn random_box(r: &mut Rng, area: u32, longest: u32, degenerate: bool) -> GridBox {
    let mut min = [0; 3].map(|_| r.below(area));
    let mut size = [0; 3].map(|_| 1 + r.below(longest));
    if r.below(4) == 0 {
        size[r.below(3) as usize] = area; // long strip
    }
    if degenerate {
        match r.below(8) {
            0 => size[r.below(3) as usize] = 0,
            1 => {
                min[r.below(3) as usize] = u32::MAX;
                size[r.below(3) as usize] = r.below(2);
            }
            _ => {}
        }
    }
    GridBox {
        min: Point {
            width_x: min[0],
            height_y: min[1],
            depth_z: min[2],
        },
        size: Dimensions {
            width_x: size[0],
            height_y: size[1],
            depth_z: size[2],
        },
    }
}

fn random_plan(seed: u64) -> Blueprint {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut b = Blueprint::from_json_str(GROUND).unwrap();
    let fill = b.fills.remove(0);
    let bench = Blueprint::from_json_str(BENCHES)
        .unwrap()
        .entities
        .remove(0);
    let area = [3, 6, 12, 40][r.below(4) as usize];
    let longest = 1 + r.below(area.min(6));
    let count = [4, 20, 60, 100][r.below(4) as usize];
    let degenerate = r.below(2) == 0;
    b.bounds.min = Point {
        width_x: 0,
        height_y: 0,
        depth_z: 0,
    };
    let extent = if r.below(2) == 0 { u32::MAX } else { area };
    b.bounds.size = Dimensions {
        width_x: extent,
        height_y: extent,
        depth_z: extent,
    };
    for _ in 0..r.below(count + 1) {
        let bounds = random_box(&mut r, area, longest, degenerate);
        b.fills.push(Fill {
            bounds,
            ..fill.clone()
        });
    }
    for i in 0..r.below(count + 1) {
        b.entities.push(Entity {
            uid: format!("e{i}"),
            at: random_box(&mut r, area, 1, false).min,
            rotation_deg: RotationDeg::try_from(r.below(4) as u16 * 90).unwrap(),
            ..bench.clone()
        });
    }
    for _ in 0..r.below(2 * count + 1) {
        let kind = match r.below(5) {
            0 => ZoneKind::Place,
            1 | 2 => ZoneKind::Keep,
            _ => ZoneKind::MustBeEmpty,
        };
        let bounds = random_box(&mut r, area, longest, degenerate);
        b.zones.push(Zone { kind, bounds });
    }
    b
}

#[test]
fn random_plans_match_the_pairwise_definition() {
    let c = Catalog::from_json_str(SAMPLE).unwrap();
    let mut truncated = BTreeSet::new();
    let (mut clean, mut complete) = (0, 0);
    for seed in 0..600 {
        let b = random_plan(seed);
        let over = check(&b, &c, &format!("seed {seed}"));
        let any = !b.diagnose(&c).errors.is_empty();
        clean += usize::from(!any);
        complete += usize::from(any && over.is_empty());
        truncated.extend(over);
    }
    // Guard against a generator that stops reaching the interesting cases.
    assert!(clean > 10 && complete > 100, "{clean} {complete}");
    assert_eq!(truncated, BTreeSet::from(PAIR_CODES));
}

/// Issue #38: every overlapping pair was kept, so memory grew with n².
#[test]
fn identical_boxes_list_a_bounded_prefix_and_the_real_total() {
    let c = Catalog::from_json_str(SAMPLE).unwrap();
    let mut b = Blueprint::from_json_str(GROUND).unwrap();
    let fill = b.fills[0].clone();
    // The 1,000/1,001 boundary is crossed between 45 boxes (990 pairs) and
    // 46 boxes (1,035 pairs); the latter must list exactly 1,000 and count all.
    for n in [45, 46, 400] {
        b.fills = vec![fill.clone(); n];
        let report = b.diagnose(&c);
        assert_eq!(report.errors.len(), (n * (n - 1) / 2).min(1000));
        assert_eq!(report.error_total, (n * (n - 1) / 2) as u64);
        check(&b, &c, &format!("{n} identical"));
    }

    // Exactly 1,001 overlaps: 45 mutually overlapping boxes plus one that
    // intersects only the first 11. This exercises both sides of the cutoff.
    let mut edge = Blueprint::from_json_str(GROUND).unwrap();
    edge.bounds.size.width_x = 1000;
    let mut base = edge.fills[0].clone();
    base.bounds.size.width_x = 100;
    edge.fills = (0..45)
        .map(|i| {
            let mut fill = base.clone();
            fill.bounds.min.width_x = i;
            fill
        })
        .collect();
    let mut tail = base;
    tail.bounds.size.width_x = 11;
    edge.fills.push(tail);
    let report = edge.diagnose(&c);
    assert_eq!(
        report
            .errors
            .iter()
            .filter(|e| e.code == "geometry_conflict")
            .count(),
        1000
    );
    assert_eq!(report.error_total, 1001);
    let listed = edge.validate(&c).unwrap_err();
    assert_eq!(listed.len(), 1001);
    assert_eq!(listed.last().unwrap().code, "errors_truncated");
    let capability = edge.capability(&c).unwrap_err();
    assert_eq!(&capability[..1000], report.errors.as_slice());
    assert_eq!(capability.last().unwrap().code, "errors_truncated");

    let mut exact = edge.clone();
    exact.fills.last_mut().unwrap().bounds.size.width_x = 10;
    let report = exact.diagnose(&c);
    assert_eq!(report.error_total, 1000);
    assert_eq!(report.errors.len(), 1000);
    let errors = exact.validate(&c).unwrap_err();
    assert_eq!(errors.len(), 1000);
    assert_ne!(errors.last().unwrap().code, "errors_truncated");
    let capability = exact.capability(&c).unwrap_err();
    assert_eq!(capability, errors);
}

#[test]
fn pair_totals_cross_u32_without_overflow() {
    let c = Catalog::from_json_str(SAMPLE).unwrap();
    let mut b = Blueprint::from_json_str(GROUND).unwrap();
    b.bounds.size.width_x = u32::MAX;
    let fill = b.fills[0].clone();
    b.fills = vec![fill; 92_683];
    let report = b.diagnose(&c);
    assert_eq!(report.error_total, 4_295_022_903u64);
    assert_eq!(report.errors.len(), MAX_ERRORS_PER_CODE);
    let errors = b.validate(&c).unwrap_err();
    assert_eq!(errors.last().unwrap().code, "errors_truncated");
    assert_eq!(errors.last().unwrap().path, "$");
    let capability = b.capability(&c).unwrap_err();
    assert_eq!(capability, errors);
}

/// A flood of one code must not hide the others, whichever comes first.
#[test]
fn every_kind_of_error_survives_truncation() {
    let c = Catalog::from_json_str(SAMPLE).unwrap();
    let mut b = Blueprint::from_json_str(GROUND).unwrap();
    b.fills = vec![b.fills[0].clone(); 1200];
    for fill in &mut b.fills {
        fill.placeable_id = "absent".into();
    }
    let bounds = b.fills[0].bounds.clone();
    for kind in [ZoneKind::Keep, ZoneKind::MustBeEmpty] {
        let bounds = bounds.clone();
        b.zones.push(Zone { kind, bounds });
    }
    let report = b.diagnose(&c);
    let count = |code| report.errors.iter().filter(|e| e.code == code).count();
    for code in [
        "placeable_missing",
        "geometry_conflict",
        "keep_overlap",
        "must_be_empty_overlap",
    ] {
        assert_eq!(count(code), MAX_ERRORS_PER_CODE, "{code}");
    }
    assert_eq!(count("zone_conflict"), 1);
    assert_eq!(report.error_total, 1200 + 1200 * 1199 / 2 + 2400 + 1);
    let last = b.validate(&c).unwrap_err().pop().unwrap();
    assert_eq!(last.code, "errors_truncated");
    assert!(
        last.message
            .contains(&(report.error_total - 4001).to_string())
    );
}
