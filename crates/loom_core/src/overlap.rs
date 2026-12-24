//! Count box intersections and keep only the first diagnostic pairs.
//!
//! Each node partitions a triangle (one group) or a rectangle (two groups) of
//! candidate pairs. Endpoint extrema prove whole blocks empty or full. Splits
//! preserve id order, so a full sample heap can skip listing, never counting.

use crate::blueprint::{GridBox, checked_end};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Compare directly when either side has at most this many items.
const SMALL: usize = 8;

/// A box on doubled coordinates with inclusive ends, so touching faces stay apart.
pub(crate) struct Item {
    /// Unique among all items of a query.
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

/// Pairs inside one set as (earlier id, later id).
pub(crate) fn within(items: &[Item], limit: usize) -> Pairs {
    let groups = by_flat(items);
    let mut query = Query::new(limit, false);
    query.solve(Block::triangle(&groups[0]), limit == 0);
    for (i, a) in groups.iter().enumerate() {
        for (j, b) in groups.iter().enumerate().skip(i + 1) {
            if i & j == 0 {
                query.solve(Block::rectangle(a, b), limit == 0);
            }
        }
    }
    query.finish()
}

/// Pairs between two sets as (primary id, secondary id).
pub(crate) fn between(primary: &[Item], secondary: &[Item], limit: usize) -> Pairs {
    debug_assert!(
        primary
            .last()
            .zip(secondary.first())
            .is_none_or(|(p, s)| p.id < s.id)
    );
    Query::new(limit, false).between_groups(primary, secondary)
}

/// Pairs between two sets with disjoint, possibly interleaved ids, later id first.
pub(crate) fn opposing(a: &[Item], b: &[Item], limit: usize) -> Pairs {
    debug_assert!(disjoint_ids(a, b));
    Query::new(limit, true).between_groups(a, b)
}

fn disjoint_ids(mut a: &[Item], mut b: &[Item]) -> bool {
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        work(1);
        match x.id.cmp(&y.id) {
            Ordering::Less => a = &a[1..],
            Ordering::Greater => b = &b[1..],
            Ordering::Equal => return false,
        }
    }
    true
}

fn by_flat(items: &[Item]) -> [Group<'_>; 8] {
    debug_assert!(items.windows(2).all(|w| {
        work(1);
        w[0].id < w[1].id
    }));
    let mut groups = std::array::from_fn(|_| Group::new());
    work(items.len());
    for item in items {
        groups[item.flat].push(item);
    }
    groups
}

struct Group<'a> {
    items: Vec<&'a Item>,
    min_lo: [i64; 3],
    max_lo: [i64; 3],
    min_hi: [i64; 3],
    max_hi: [i64; 3],
}

impl<'a> Group<'a> {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            min_lo: [i64::MAX; 3],
            max_lo: [i64::MIN; 3],
            min_hi: [i64::MAX; 3],
            max_hi: [i64::MIN; 3],
        }
    }

    fn push(&mut self, item: &'a Item) {
        self.items.push(item);
        for k in 0..3 {
            self.min_lo[k] = self.min_lo[k].min(item.lo[k]);
            self.max_lo[k] = self.max_lo[k].max(item.lo[k]);
            self.min_hi[k] = self.min_hi[k].min(item.hi[k]);
            self.max_hi[k] = self.max_hi[k].max(item.hi[k]);
        }
    }

    fn split(&self, other: &Self, axis: usize, mid: i64, by_hi: bool) -> (Self, Self) {
        let (mut left, mut right) = (Self::new(), Self::new());
        work(self.items.len());
        for &item in &self.items {
            if (0..3).any(|k| item.hi[k] < other.min_lo[k] || item.lo[k] > other.max_hi[k]) {
                continue;
            }
            let endpoint = if by_hi { item.hi[axis] } else { item.lo[axis] };
            if endpoint <= mid {
                left.push(item);
            } else {
                right.push(item);
            }
        }
        (left, right)
    }
}

#[derive(Clone, Copy)]
struct Block<'a> {
    a: &'a Group<'a>,
    b: &'a Group<'a>,
    same: bool,
}

struct Split {
    axis: usize,
    reverse: bool,
    two_way: bool,
}

impl<'a> Block<'a> {
    fn triangle(a: &'a Group<'a>) -> Self {
        Self {
            a,
            b: a,
            same: true,
        }
    }

    fn rectangle(a: &'a Group<'a>, b: &'a Group<'a>) -> Self {
        Self { a, b, same: false }
    }

    fn empty(self) -> bool {
        self.a.items.is_empty() || self.b.items.is_empty() || (self.same && self.a.items.len() < 2)
    }

    /// A nonpositive gap proves one of the two intersection inequalities
    /// for every pair. Split at the largest positive gap relative to its span.
    fn split_axis(self) -> Option<Split> {
        let (a, b) = (self.a, self.b);
        let mut best = None;
        let (mut best_gap, mut best_span) = (0, 1);
        for k in 0..3 {
            let ab = b.max_lo[k] - a.min_hi[k];
            let ba = a.max_lo[k] - b.min_hi[k];
            let gap = i128::from(ab.max(ba));
            let span = i128::from(a.max_hi[k].max(b.max_hi[k]) - a.min_lo[k].min(b.min_lo[k]) + 1);
            if gap * best_span > best_gap * span {
                best = Some(Split {
                    axis: k,
                    reverse: ba > ab,
                    two_way: ab.min(ba) > 0,
                });
                (best_gap, best_span) = (gap, span);
            }
        }
        best
    }
}

/// Charge the actual comparisons, including BinaryHeap sifts and final sorting.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key((usize, usize));

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        work(1);
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct Query {
    total: u64,
    heap: BinaryHeap<Key>,
    limit: usize,
    later_first: bool,
}

impl Query {
    fn new(limit: usize, later_first: bool) -> Self {
        Self {
            total: 0,
            heap: BinaryHeap::new(),
            limit,
            later_first,
        }
    }

    fn between_groups(mut self, a: &[Item], b: &[Item]) -> Pairs {
        let (left, right) = (by_flat(a), by_flat(b));
        for (i, a) in left.iter().enumerate() {
            for (j, b) in right.iter().enumerate() {
                if i & j == 0 {
                    self.solve(Block::rectangle(a, b), self.limit == 0);
                }
            }
        }
        self.finish()
    }

    fn finish(self) -> Pairs {
        work(self.heap.len());
        let listed = self
            .heap
            .into_sorted_vec()
            .into_iter()
            .map(|key| key.0)
            .collect();
        Pairs {
            listed,
            total: self.total,
        }
    }

    fn key(&self, x: usize, y: usize) -> Key {
        if self.later_first {
            Key((x.max(y), x.min(y)))
        } else {
            Key((x.min(y), x.max(y)))
        }
    }

    fn lower_bound(&self, block: Block<'_>) -> Key {
        self.key(
            block.a.items[0].id,
            block.b.items[usize::from(block.same)].id,
        )
    }

    fn add(&mut self, count: u64) {
        self.total = self.total.checked_add(count).expect("pair count overflow");
    }

    /// False means this key and every larger one can be skipped.
    fn offer(&mut self, key: Key) -> bool {
        if self.heap.len() < self.limit {
            self.heap.push(key);
        } else {
            let mut top = self.heap.peek_mut().unwrap();
            if key >= *top {
                return false;
            }
            *top = key;
        }
        true
    }

    fn all_pairs(&mut self, block: Block<'_>, count_only: bool) {
        let (a, b) = (&block.a.items, &block.b.items);
        let n = a.len() as u64;
        let count = if block.same {
            u64::try_from(u128::from(n) * u128::from(n - 1) / 2).ok()
        } else {
            n.checked_mul(b.len() as u64)
        };
        self.add(count.expect("pair count overflow"));
        if count_only {
            return;
        }
        // Both key orders increase along a row and down the row heads,
        // even if ids from the two sides interleave.
        for (i, x) in a.iter().enumerate() {
            let start = if block.same { i + 1 } else { 0 };
            for (j, y) in b[start..].iter().enumerate() {
                work(1);
                if !self.offer(self.key(x.id, y.id)) {
                    if j == 0 {
                        return;
                    }
                    break;
                }
            }
        }
    }

    fn compare(&mut self, block: Block<'_>, count_only: bool) {
        for (i, x) in block.a.items.iter().enumerate() {
            let start = if block.same { i + 1 } else { 0 };
            let row = &block.b.items[start..];
            work(row.len());
            for y in row {
                if (0..3).all(|k| x.lo[k] <= y.hi[k] && y.lo[k] <= x.hi[k]) {
                    self.add(1);
                    if !count_only {
                        self.offer(self.key(x.id, y.id));
                    }
                }
            }
        }
    }

    fn solve(&mut self, block: Block<'_>, count_only: bool) {
        work(1);
        let (mut a, mut b) = (block.a, block.b);
        if block.empty() || (0..3).any(|k| a.max_hi[k] < b.min_lo[k] || b.max_hi[k] < a.min_lo[k]) {
            return;
        }
        let count_only = count_only
            || (self.heap.len() == self.limit
                && self.lower_bound(block) >= *self.heap.peek().unwrap());
        let Some(split) = block.split_axis() else {
            return self.all_pairs(block, count_only);
        };
        if a.items.len().min(b.items.len()) <= SMALL {
            return self.compare(block, count_only);
        }
        if split.reverse {
            std::mem::swap(&mut a, &mut b);
        }
        let k = split.axis;
        if split.two_way {
            let mid = (a.min_lo[k].min(b.min_lo[k]) + a.max_lo[k].max(b.max_lo[k])) / 2;
            let (al, ar) = a.split(b, k, mid, false);
            if block.same {
                self.children(
                    [
                        Block::triangle(&al),
                        Block::triangle(&ar),
                        Block::rectangle(&al, &ar),
                    ],
                    count_only,
                );
            } else {
                let (bl, br) = b.split(a, k, mid, false);
                self.children(
                    [
                        Block::rectangle(&al, &bl),
                        Block::rectangle(&ar, &br),
                        Block::rectangle(&al, &br),
                        Block::rectangle(&ar, &bl),
                    ],
                    count_only,
                );
            }
        } else {
            // Only B.lo <= A.hi is unresolved. AL × BR cannot intersect;
            // AR × BL is now settled on this axis.
            let mid = (a.min_hi[k] + b.max_lo[k]) / 2;
            let (al, ar) = a.split(b, k, mid, true);
            let (bl, br) = b.split(a, k, mid, false);
            self.children(
                [
                    Block::rectangle(&ar, &bl),
                    Block::rectangle(&al, &bl),
                    Block::rectangle(&ar, &br),
                ],
                count_only,
            );
        }
    }

    fn children<const N: usize>(&mut self, mut blocks: [Block<'_>; N], count_only: bool) {
        let mut len = 0;
        work(N);
        for i in 0..N {
            if !blocks[i].empty() {
                blocks.swap(i, len);
                len += 1;
            }
        }
        let children = &mut blocks[..len];
        if !count_only {
            children.sort_unstable_by_key(|&block| self.lower_bound(block));
        }
        for &child in children.iter() {
            self.solve(child, count_only);
        }
    }
}

// Count scans, node visits, candidate pairs and key comparisons without a clock.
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

    fn work_of(b: &Blueprint, c: &Catalog) -> (usize, u64) {
        WORK.set(0);
        let total = b.diagnose(c).error_total;
        (WORK.get(), total)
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

    #[test]
    fn one_way_gap_keeps_seventeen_pairs_in_both_directions() {
        // Nine per side forces a split. Only a[0] or b[0] can participate.
        let a: Vec<_> = (0..9)
            .map(|i| {
                let x = if i == 0 { 9 } else { 10 };
                Item::new(i, &cuboid([x, 0, 0], [1; 3]))
            })
            .collect();
        let b: Vec<_> = (9..18)
            .map(|i| {
                let width = if i == 9 { 11 } else { 10 };
                Item::new(i, &cuboid([0; 3], [width, 1, 1]))
            })
            .collect();
        let expected: Vec<_> = (0..9)
            .map(|i| (9, i))
            .chain((10..18).map(|i| (i, 0)))
            .collect();
        for limit in [0, 1, 5, 17] {
            for pairs in [opposing(&a, &b, limit), opposing(&b, &a, limit)] {
                assert_eq!(pairs.total, 17);
                assert_eq!(pairs.listed, expected[..limit]);
            }
        }
    }

    // The original predicate on the unscaled boxes, independent of flat buckets.
    fn overlaps(a: &GridBox, b: &GridBox) -> bool {
        let (Ok(a_end), Ok(b_end)) = (checked_end(&a.min, &a.size), checked_end(&b.min, &b.size))
        else {
            return true;
        };
        let before = |p: &Point, end: &Point| {
            p.width_x < end.width_x && p.height_y < end.height_y && p.depth_z < end.depth_z
        };
        before(&a.min, &b_end) && before(&b.min, &a_end)
    }

    fn check_queries(name: &str, boxes: &[GridBox]) {
        // Ids are ordered but neither dense nor safe to increment.
        let item = |i: usize| {
            let id = if i + 1 == boxes.len() {
                usize::MAX
            } else {
                i * 17 + 3
            };
            Item::new(id, &boxes[i])
        };
        let all: Vec<_> = (0..boxes.len()).map(item).collect();
        let even: Vec<_> = (0..boxes.len()).step_by(2).map(item).collect();
        let odd: Vec<_> = (1..boxes.len()).step_by(2).map(item).collect();
        let mid = all.len() / 2;
        let mut inside = Vec::new();
        let mut halves = Vec::new();
        let mut interleaved = Vec::new();
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                if overlaps(&boxes[i], &boxes[j]) {
                    let (x, y) = (all[i].id, all[j].id);
                    inside.push((x, y));
                    if i < mid && j >= mid {
                        halves.push((x, y));
                    }
                    if i % 2 != j % 2 {
                        interleaved.push((y, x));
                    }
                }
            }
        }
        interleaved.sort_unstable();
        for limit in [0, 1, 5, inside.len()] {
            let check = |pairs: Pairs, expected: &[(usize, usize)]| {
                assert_eq!(pairs.total, expected.len() as u64, "{name}, limit {limit}");
                assert_eq!(
                    pairs.listed,
                    expected[..limit.min(expected.len())],
                    "{name}, limit {limit}"
                );
            };
            check(within(&all, limit), &inside);
            check(between(&all[..mid], &all[mid..], limit), &halves);
            check(opposing(&even, &odd, limit), &interleaved);
            check(opposing(&odd, &even, limit), &interleaved);
        }
    }

    #[test]
    fn sparse_interleaved_ids_match_pairwise_prefixes_on_every_layout() {
        for (name, layout) in LAYOUTS {
            let boxes: Vec<_> = (0..127).map(|i| layout(i, 127)).collect();
            check_queries(name, &boxes);
        }
    }

    #[test]
    fn flat_axes_match_strict_bounds_even_at_zero_max_and_overflow() {
        let mut boxes = Vec::new();
        for mask in 0..8 {
            let flat = [1, 2, 4].map(|bit| mask & bit != 0);
            for p in [0, 1, u32::MAX] {
                boxes.push(cuboid(
                    flat.map(|f| if f { p } else { 0 }),
                    flat.map(|f| if f { 0 } else { u32::MAX }),
                ));
            }
        }
        // A single overflowing axis makes the whole box universal, even
        // when the other two axes have zero size.
        for k in 0..3 {
            let mut size = [0; 3];
            size[k] = 1;
            boxes.push(cuboid([u32::MAX; 3], size));
        }
        check_queries("boundary", &boxes);
    }

    #[test]
    fn dense_totals_exceed_u32_without_materializing_all_pairs() {
        let bounds = cuboid([0; 3], [1; 3]);
        let all: Vec<_> = (0..131_072).map(|i| Item::new(i, &bounds)).collect();
        let (a, b) = all.split_at(65_536);
        for limit in [0, 1, 5] {
            let ab = between(a, b, limit);
            let ba = opposing(a, b, limit);
            let same = within(&all, limit);
            assert_eq!(ab.total, 1_u64 << 32);
            assert_eq!(ba.total, 1_u64 << 32);
            assert_eq!(same.total, 131_072_u64 * 131_071 / 2);
            assert!(
                ab.listed
                    .into_iter()
                    .eq((0..limit).map(|i| (0, 65_536 + i)))
            );
            assert!(ba.listed.into_iter().eq((0..limit).map(|i| (65_536, i))));
            assert!(same.listed.into_iter().eq((0..limit).map(|i| (0, i + 1))));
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

    /// Expected error_total in [occupied, zones, both] order, before truncation.
    fn expected_totals(name: &str, n: u32) -> [u64; 3] {
        let n = u64::from(n);
        let choose_two = |k: u64| k * (k - 1) / 2;
        // In the mixed case, n/4 zones of each kind oppose each other,
        // and all n/2 zones are checked against n/2 occupied boxes.
        let mixed_zone_pairs = n * n / 16 + n * n / 4;
        match name {
            "one plane"
            | "long strips in three directions"
            | "stacked slabs"
            | "three-axis disjoint slabs" => [0; 3],
            "few huge, many tiny" => {
                // Each huge box after the first hits its predecessor. Only
                // the one at n/2 crosses the boundary between zone kinds.
                let hits = (n - 1) / 1_000;
                [hits, 1, hits]
            }
            "all identical" | "nested, largest last" | "three-axis shifted overlap" => [
                choose_two(n),
                n * n / 4,
                choose_two(n / 2) + mixed_zone_pairs,
            ],
            // Only pairs of two flat boxes miss. Each flat box contributes
            // one validation error, each overflowing box contributes two.
            "zero size and overflowing" => [
                choose_two(n) - choose_two(n / 2),
                3 * n * n / 16,
                mixed_zone_pairs,
            ]
            .map(|pairs| pairs + 3 * n / 2),
            // Independent pairwise enumeration: starts differ by < 64 on all axes.
            "three-axis fixed extent" if n == 2_000 => [164_095, 80_277, 143_617],
            "three-axis fixed extent" if n == 16_000 => [10_624_752, 5_299_791, 9_296_250],
            _ => panic!("missing expected totals for {name}, n={n}"),
        }
    }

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
        let mut cases = 0;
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
                    assert_eq!(b.fills.len() + b.zones.len(), n as usize);
                    let (work, total) = work_of(&b, &c);
                    assert_eq!(
                        total,
                        expected_totals(name, n)[zones],
                        "{name} / {use_name}, n={n}"
                    );
                    work
                };
                let (small, large) = (build(2_000), build(16_000));
                println!("{name} / {use_name}: {small} {large}");
                assert!(large < 16_000 * 500, "{name} / {use_name}: {large}");
                assert!(
                    large < small * 8 * 3,
                    "{name} / {use_name}: {small} -> {large}"
                );
                cases += 1;
            }
        }
        assert_eq!(cases, 30);
    }
}
