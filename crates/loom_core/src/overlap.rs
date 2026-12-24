//! Find overlapping boxes without comparing every pair or expanding cells.
//!
//! Two intervals intersect exactly when one starts inside the other. On each axis,
//! intervals are assigned to the balanced-tree nodes whose start points they fully
//! cover, and only those candidates descend to the next axis. The cost is
//! O(n log³ n) for any layout: unlike a single-axis sweep or spatial buckets, one
//! plane, long strips or mixed sizes cannot degrade it to all pairs.

use crate::blueprint::{checked_end, GridBox};
use std::ops::Range;

/// Below this size on either side, compare directly.
const SMALL: usize = 8;

/// A box on doubled coordinates with inclusive ends, so touching faces stay apart.
pub(crate) struct Item {
    /// Unique among all items of a query; also breaks ties between equal starts.
    id: usize,
    lo: [i64; 3],
    hi: [i64; 3],
    /// Axes with zero size. Two items flat on the same axis never overlap.
    flat: usize,
}
impl Item {
    pub(crate) fn new(id: usize, b: &GridBox) -> Self {
        let Ok(end) = checked_end(&b.min, &b.size) else {
            // An overflowing box counts as overlapping everything.
            return Self {
                id,
                lo: [0; 3],
                hi: [2 * i64::from(u32::MAX); 3],
                flat: 0,
            };
        };
        let mut lo = [b.min.width_x, b.min.height_y, b.min.depth_z].map(|v| 2 * i64::from(v));
        let mut hi = [end.width_x, end.height_y, end.depth_z].map(|v| 2 * i64::from(v));
        let mut flat = 0;
        for axis in 0..3 {
            if lo[axis] == hi[axis] {
                flat |= 1 << axis;
            } else {
                lo[axis] += 1;
                hi[axis] -= 1;
            }
        }
        Self { id, lo, hi, flat }
    }
    fn start(&self, axis: usize) -> (i64, usize) {
        (self.lo[axis], self.id)
    }
    fn holds_start_of(&self, other: &Item, axis: usize) -> bool {
        self.start(axis) < other.start(axis) && other.lo[axis] <= self.hi[axis]
    }
    fn meets(&self, other: &Item, axis: usize) -> bool {
        self.lo[axis] <= other.hi[axis] && other.lo[axis] <= self.hi[axis]
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pairs {
    /// The first pairs in lexicographic order, up to the requested limit.
    pub(crate) listed: Vec<(usize, usize)>,
    /// All pairs, including those not listed.
    pub(crate) total: u64,
}
impl Pairs {
    /// Listed pairs of one primary id.
    pub(crate) fn of(&self, id: usize) -> &[(usize, usize)] {
        let start = self.listed.partition_point(|&(primary, _)| primary < id);
        let end = self.listed.partition_point(|&(primary, _)| primary <= id);
        &self.listed[start..end]
    }
}

/// Pairs inside one set as `(earlier id, later id)`. `items` must be in id order.
pub(crate) fn within(items: &[Item], limit: usize) -> Pairs {
    debug_assert!(items.windows(2).all(|w| w[0].id < w[1].id));
    if let Some(total) = all_overlap_total(items) {
        work(items.len());
        if limit == 0 {
            return Pairs {
                listed: Vec::new(),
                total,
            };
        }
        let mut listed = Vec::with_capacity(limit.min(items.len()));
        'outer: for i in 0..items.len() {
            for j in i + 1..items.len() {
                listed.push((items[i].id, items[j].id));
                if listed.len() == limit {
                    break 'outer;
                }
            }
        }
        return Pairs { listed, total };
    }
    first(items.len(), limit, |range, found| {
        let own = by_flat(&items[range.clone()]);
        // Starts against intervals of the same set already visits each pair once.
        stab(&sorted(&own[0], 0), &own[0], 0, &[1, 2], found);
        for a in 0..own.len() {
            for b in a + 1..own.len() {
                if a & b == 0 {
                    cross(&own[a], &own[b], &[0, 1, 2], found);
                }
            }
        }
        cross_all(&own, &by_flat(&items[range.end..]), found);
    })
}

fn all_overlap_total(items: &[Item]) -> Option<u64> {
    if items.is_empty() || items.iter().any(|item| item.flat != 0) {
        return None;
    }
    let mut lo = [i64::MIN; 3];
    let mut hi = [i64::MAX; 3];
    for item in items {
        for axis in 0..3 {
            lo[axis] = lo[axis].max(item.lo[axis]);
            hi[axis] = hi[axis].min(item.hi[axis]);
        }
    }
    if (0..3).any(|axis| lo[axis] > hi[axis]) {
        return None;
    }
    let n = items.len() as u64;
    Some(n.saturating_mul(n.saturating_sub(1)) / 2)
}

/// Pairs between two sets as `(primary id, secondary id)`.
/// Both must be in id order, with every primary id below every secondary id.
pub(crate) fn between(primary: &[Item], secondary: &[Item], limit: usize) -> Pairs {
    debug_assert!(primary.windows(2).all(|w| w[0].id < w[1].id));
    debug_assert!(secondary.windows(2).all(|w| w[0].id < w[1].id));
    if all_overlap_between(primary, secondary) {
        work(primary.len() + secondary.len());
        if limit == 0 {
            return Pairs {
                listed: Vec::new(),
                total: (primary.len() as u64) * (secondary.len() as u64),
            };
        }
        let mut listed =
            Vec::with_capacity(limit.min(primary.len().saturating_mul(secondary.len())));
        'outer: for a in primary {
            for b in secondary {
                listed.push((a.id, b.id));
                if listed.len() == limit {
                    break 'outer;
                }
            }
        }
        return Pairs {
            listed,
            total: (primary.len() as u64) * (secondary.len() as u64),
        };
    }
    let secondary = by_flat(secondary);
    first(primary.len(), limit, |range, found| {
        cross_all(&by_flat(&primary[range]), &secondary, found);
    })
}

fn all_overlap_between(a: &[Item], b: &[Item]) -> bool {
    if a.is_empty() || b.is_empty() || a.iter().chain(b).any(|item| item.flat != 0) {
        return false;
    }
    let all = a.iter().chain(b);
    let mut lo = [i64::MIN; 3];
    let mut hi = [i64::MAX; 3];
    for item in all {
        for axis in 0..3 {
            lo[axis] = lo[axis].max(item.lo[axis]);
            hi[axis] = hi[axis].min(item.hi[axis]);
        }
    }
    (0..3).all(|axis| lo[axis] <= hi[axis])
}

/// Pairs between two sets sharing the id space `0..ids`, as `(later id, earlier id)`.
/// Both must be in id order.
pub(crate) fn opposing(a: &[Item], b: &[Item], limit: usize) -> Pairs {
    debug_assert!(a.windows(2).all(|w| w[0].id < w[1].id));
    debug_assert!(b.windows(2).all(|w| w[0].id < w[1].id));
    debug_assert!(a
        .iter()
        .all(|item| !b.iter().any(|other| other.id == item.id)));
    let ids = a
        .iter()
        .chain(b)
        .map(|item| item.id)
        .max()
        .map_or(0, |id| id + 1);
    if all_overlap_between(a, b) {
        work(a.len() + b.len());
        if limit == 0 {
            return Pairs {
                listed: Vec::new(),
                total: (a.len() as u64) * (b.len() as u64),
            };
        }
        let mut all: Vec<_> = a.iter().chain(b).collect();
        all.sort_unstable_by_key(|item| item.id);
        let mut listed = Vec::new();
        'outer: for (i, later) in all.iter().enumerate() {
            for earlier in &all[..i] {
                let later_a = a.binary_search_by_key(&later.id, |item| item.id).is_ok();
                let earlier_a = a.binary_search_by_key(&earlier.id, |item| item.id).is_ok();
                if later_a != earlier_a {
                    listed.push((later.id, earlier.id));
                    if listed.len() == limit {
                        break 'outer;
                    }
                }
            }
        }
        let total = (a.len() as u64) * (b.len() as u64);
        if limit == 0 {
            return Pairs {
                listed: Vec::new(),
                total,
            };
        }
        listed.truncate(limit);
        return Pairs { listed, total };
    }
    let upto = |items: &[Item], id| items.partition_point(|item| item.id < id);
    first(ids, limit, |range, found| {
        found.later_first = true;
        let (a_start, a_end) = (upto(a, range.start), upto(a, range.end));
        let (b_start, b_end) = (upto(b, range.start), upto(b, range.end));
        cross_all(&by_flat(&a[a_start..a_end]), &by_flat(&b[..b_end]), found);
        cross_all(&by_flat(&b[b_start..b_end]), &by_flat(&a[..a_start]), found);
    })
}

struct Found {
    pairs: Vec<(usize, usize)>,
    total: u64,
    /// Beyond this many, pairs are only counted.
    limit: usize,
    later_first: bool,
}
impl Found {
    fn add(&mut self, a: &[&Item], b: &[&Item]) {
        self.total += (a.len() as u64) * (b.len() as u64);
        if self.total <= self.limit as u64 {
            for a in a {
                work(b.len());
                for b in b {
                    let (early, late) = (a.id.min(b.id), a.id.max(b.id));
                    self.pairs.push(if self.later_first {
                        (late, early)
                    } else {
                        (early, late)
                    });
                }
            }
        }
    }
}

/// `search` must report exactly the pairs whose primary position is in its range.
fn first(n: usize, limit: usize, search: impl Fn(Range<usize>, &mut Found)) -> Pairs {
    let run = |range: Range<usize>, limit: usize| {
        let mut found = Found {
            pairs: Vec::new(),
            total: 0,
            limit,
            later_first: false,
        };
        search(range, &mut found);
        found.pairs.sort_unstable();
        found
    };
    let all = run(0..n, limit);
    if all.total <= limit as u64 {
        return Pairs {
            listed: all.pairs,
            total: all.total,
        };
    }
    // Dense prefixes contain the complete lexicographic answer. Materialize a
    // bounded prefix once instead of repeatedly rescanning the untouched tail.
    let prefix_len = n.min(64);
    let prefix = run(0..prefix_len, usize::MAX);
    if prefix.pairs.len() >= limit {
        return Pairs {
            listed: prefix.pairs.into_iter().take(limit).collect(),
            total: all.total,
        };
    }
    let mut listed = Vec::new();
    let mut range = 0..n;
    while listed.len() < limit {
        let left = limit - listed.len();
        if range.len() == 1 {
            let last = run(range, usize::MAX);
            listed.extend(last.pairs.into_iter().take(left));
            break;
        }
        let mid = range.start + range.len() / 2;
        let half = run(range.start..mid, left);
        if half.total <= left as u64 {
            listed.extend(half.pairs);
            range.start = mid;
        } else {
            range.end = mid;
        }
    }
    Pairs {
        listed,
        total: all.total,
    }
}

type ByFlat<'a> = [Vec<&'a Item>; 8];

fn by_flat(items: &[Item]) -> ByFlat<'_> {
    work(items.len());
    let mut groups = ByFlat::default();
    for item in items {
        groups[item.flat].push(item);
    }
    groups
}

fn cross_all(a: &ByFlat, b: &ByFlat, found: &mut Found) {
    for (i, a) in a.iter().enumerate() {
        for (j, b) in b.iter().enumerate() {
            if i & j == 0 {
                cross(a, b, &[0, 1, 2], found);
            }
        }
    }
}

/// Pairs of `a` × `b` that meet on `axis` and all later axes.
fn cross(a: &[&Item], b: &[&Item], axes: &[usize], found: &mut Found) {
    if a.is_empty() || b.is_empty() {
        return;
    }
    let Some(&default_axis) = axes.first() else {
        return found.add(a, b);
    };
    let axis = if axes.len() == 3 {
        choose_axis(a, b, axes).unwrap_or(default_axis)
    } else {
        default_axis
    };
    let rest = axes
        .iter()
        .copied()
        .filter(|&candidate| candidate != axis)
        .collect::<Vec<_>>();
    if a.len().min(b.len()) <= SMALL {
        return compare(a, b, found, |a, b| {
            a.meets(b, axis) && rest.iter().all(|&k| a.meets(b, k))
        });
    }
    stab(&sorted(b, axis), a, axis, &rest, found);
    stab(&sorted(a, axis), b, axis, &rest, found);
}

/// Pairs where the interval holds the point's start on `axis`, and both meet on all
/// later axes. `points` must be sorted by start.
fn stab(points: &[&Item], intervals: &[&Item], axis: usize, rest: &[usize], found: &mut Found) {
    let (Some(min), Some(max)) = (points.first(), points.last()) else {
        return;
    };
    if intervals.is_empty() {
        return;
    }
    if points.len().min(intervals.len()) <= SMALL {
        return compare(points, intervals, found, |point, interval| {
            interval.holds_start_of(point, axis) && rest.iter().all(|&k| interval.meets(point, k))
        });
    }
    work(intervals.len());
    let mut cover = Vec::new();
    let mut partial = Vec::new();
    for &interval in intervals {
        if interval.holds_start_of(min, axis) && interval.holds_start_of(max, axis) {
            cover.push(interval);
        } else if interval.start(axis) < max.start(axis) && min.lo[axis] <= interval.hi[axis] {
            partial.push(interval);
        }
    }
    cross(&cover, points, rest, found);
    drop(cover);
    let (left, right) = points.split_at(points.len() / 2);
    stab(left, &partial, axis, rest, found);
    stab(right, &partial, axis, rest, found);
}

fn choose_axis(a: &[&Item], b: &[&Item], axes: &[usize]) -> Option<usize> {
    let score = |axis: usize| {
        let (a0, a1) = a.iter().fold((i64::MAX, i64::MIN), |(lo, hi), item| {
            (lo.min(item.lo[axis]), hi.max(item.hi[axis]))
        });
        let (b0, b1) = b.iter().fold((i64::MAX, i64::MIN), |(lo, hi), item| {
            (lo.min(item.lo[axis]), hi.max(item.hi[axis]))
        });
        let gap = i128::from(a0.max(b0)) - i128::from(a1.min(b1));
        let span = i128::from(a1.max(b1)) - i128::from(a0.min(b0)) + 1;
        gap.unsigned_abs() * 1_000_000 / span.max(1) as u128
    };
    let first = *axes.first()?;
    let best = axes.iter().copied().max_by_key(|&axis| score(axis))?;
    if score(best) >= score(first).saturating_mul(2) {
        Some(best)
    } else {
        Some(first)
    }
}

fn compare(a: &[&Item], b: &[&Item], found: &mut Found, hit: impl Fn(&Item, &Item) -> bool) {
    for a in a {
        work(b.len());
        for b in b {
            if hit(a, b) {
                found.add(&[*a], &[*b]);
            }
        }
    }
}

fn sorted<'a>(items: &[&'a Item], axis: usize) -> Vec<&'a Item> {
    work(items.len());
    let mut items = items.to_vec();
    items.sort_unstable_by_key(|item| item.start(axis));
    items
}

// Items visited and pairs compared, so tests can bound the cost without a clock.
#[cfg(test)]
thread_local!(static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
#[inline]
fn work(_n: usize) {
    #[cfg(test)]
    WORK.with(|w| w.set(w.get() + _n));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blueprint::{Dimensions, Fill, Zone, ZoneKind};
    use crate::{Blueprint, Catalog, Point};

    fn work_of(b: &Blueprint, c: &Catalog) -> usize {
        WORK.set(0);
        b.diagnose(c);
        WORK.get()
    }

    fn cuboid(min: [u32; 3], size: [u32; 3]) -> GridBox {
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

    type Layout = fn(u32, u32) -> GridBox;
    const SIDE: u32 = u32::MAX - 1;
    /// Every layout yields `n` boxes; the first three have no overlap at all.
    const LAYOUTS: [(&str, Layout); 10] = [
        ("one plane", |i, _| cuboid([i % 300, 0, i / 300], [1, 1, 1])),
        ("long strips in three directions", |i, _| {
            let at = i / 3 * 6;
            match i % 3 {
                0 => cuboid([0, at, at], [SIDE, 1, 1]),
                1 => cuboid([at, 0, at + 2], [1, SIDE, 1]),
                _ => cuboid([at + 2, at + 2, 0], [1, 1, SIDE]),
            }
        }),
        // Overlap on two axes everywhere; only the smallest axis tells them apart.
        ("stacked slabs", |i, n| {
            cuboid([i * 7919 % n * 9999, i, i], [SIDE / 2, 1, SIDE / 2])
        }),
        ("few huge, many tiny", |i, _| match i % 1000 {
            0 => cuboid([0, i, 0], [SIDE, 1, SIDE]),
            _ => cuboid([i * 7919 % 100_000, i + 1, i], [1, 1, 1]),
        }),
        ("all identical", |_, _| {
            cuboid([5, 5, 5], [SIDE / 2, SIDE / 2, 9])
        }),
        ("nested, largest last", |i, n| {
            cuboid([n - i, n - i, n - i], [2 * i + 1, 2 * i + 1, 2 * i + 1])
        }),
        ("zero size and overflowing", |i, _| match i % 2 {
            0 => cuboid([7, 7, 7], [0, 5, 5]),
            _ => cuboid([u32::MAX, i, 0], [1, 1, 1]),
        }),
        // Three interleaved axes defeat a single-axis sweep without endpoint pruning.
        ("three-axis shifted overlap", |i, n| {
            let p = [i * 7919 % n, i * 3571 % n, i * 4057 % n];
            cuboid(p, [n; 3])
        }),
        ("three-axis fixed extent", |i, n| {
            let p = [i * 7919 % n, i * 3571 % n, i * 4057 % n];
            cuboid(p.map(|v| v * 256 / n), [64; 3])
        }),
        ("three-axis disjoint slabs", |i, n| {
            let p = [i * 7919 % n, i * 3571 % n, i * 4057 % n];
            cuboid(p, [n, n, 1])
        }),
    ];

    /// Issue #38: all three pairwise checks took n²/2 comparisons.
    #[test]
    fn work_grows_almost_linearly_for_every_layout() {
        let c = Catalog::from_json_str(include_str!(
            "../../../tools/catalog/samples/catalog.sample.json"
        ))
        .unwrap();
        let sample = Blueprint::from_json_str(include_str!(
            "../../../examples/blueprint_m1_ground_10x10.json"
        ))
        .unwrap();
        let unit = sample.fills[0].clone();
        for (name, layout) in LAYOUTS {
            for (use_name, zones) in [("occupied", 0), ("zones", 1), ("both", 2)] {
                let build = |n: u32| {
                    let mut b = sample.clone();
                    b.bounds = cuboid([0; 3], [u32::MAX; 3]);
                    b.fills.clear();
                    for i in 0..n {
                        let bounds = layout(i, n);
                        if zones == 0 || (zones == 2 && i % 2 == 0) {
                            b.fills.push(Fill {
                                bounds,
                                ..unit.clone()
                            });
                        } else {
                            let kind = if i < n / 2 {
                                ZoneKind::Keep
                            } else {
                                ZoneKind::MustBeEmpty
                            };
                            b.zones.push(Zone { kind, bounds });
                        }
                    }
                    work_of(&b, &c)
                };
                let (small, large) = (build(2_000), build(16_000));
                println!("{name} / {use_name}: {small} {large}");
                assert!(large < 16_000 * 500, "{name} / {use_name}: {large}");
                assert!(
                    large < small * 8 * 3,
                    "{name} / {use_name}: {small} -> {large}"
                );
            }
        }
    }
}
