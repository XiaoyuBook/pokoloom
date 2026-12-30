//! 拍照点的排布。
use island_map::Pos;
use serde::{Deserialize, Serialize};

/// 一块矩形区域，两角都算在内。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub east: (i32, i32),
    pub south: (i32, i32),
}

impl Rect {
    pub fn contains(&self, p: Pos) -> bool {
        (self.east.0..=self.east.1).contains(&p.east)
            && (self.south.0..=self.south.1).contains(&p.south)
    }

    pub fn cells(&self) -> impl Iterator<Item = Pos> + use<> {
        let (east, south) = (self.east, self.south);
        (south.0..=south.1).flat_map(move |s| (east.0..=east.1).map(move |e| Pos::new(e, s)))
    }

    pub fn area(&self) -> usize {
        ((self.east.1 - self.east.0 + 1).max(0) * (self.south.1 - self.south.0 + 1).max(0)) as usize
    }
}

/// 一张照片在平地上看清的范围，相对镜头所在的格。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Footprint {
    pub east: (i32, i32),
    pub south: (i32, i32),
}

impl Footprint {
    pub fn width(&self) -> i32 {
        self.east.1 - self.east.0 + 1
    }

    pub fn depth(&self) -> i32 {
        self.south.1 - self.south.0 + 1
    }

    /// 镜头在 `at` 时看清的范围。
    pub fn at(&self, at: Pos) -> Rect {
        Rect {
            east: (at.east + self.east.0, at.east + self.east.1),
            south: (at.south + self.south.0, at.south + self.south.1),
        }
    }
}

/// 一个拍照点。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub east: i32,
    pub south: i32,
}

impl Shot {
    pub fn pos(&self) -> Pos {
        Pos::new(self.east, self.south)
    }
}

/// 拍照点沿一条轴的位置：首尾刚好盖住区域，相邻两张至少重叠 `overlap`。
pub fn stations(region: (i32, i32), view: (i32, i32), overlap: f64) -> Vec<i32> {
    let size = view.1 - view.0 + 1;
    let step = ((f64::from(size) * (1.0 - overlap)).floor() as i32).clamp(1, size);
    let (first, last) = (
        region.0 - view.0,
        (region.1 - view.1).max(region.0 - view.0),
    );
    let mut at = (first..last).step_by(step as usize).collect::<Vec<_>>();
    at.push(last);
    at
}

/// 来回折线，从西北角开始。`columns` 为假时一行行自西向东、逐行向南；为真时一列列
/// 自北向南、逐列向东。沿照片较短的一边飞，相邻两张离得近，位置更不容易丢。
pub fn lawnmower(region: Rect, fp: Footprint, overlap: f64, columns: bool) -> Vec<Shot> {
    let east = stations(region.east, fp.east, overlap);
    let south = stations(region.south, fp.south, overlap);
    let (lines, along) = if columns {
        (&east, &south)
    } else {
        (&south, &east)
    };
    let mut shots = Vec::new();
    for (n, &line) in lines.iter().enumerate() {
        let mut steps = along.clone();
        if n % 2 == 1 {
            steps.reverse();
        }
        shots.extend(steps.into_iter().map(|at| {
            if columns {
                Shot {
                    east: line,
                    south: at,
                }
            } else {
                Shot {
                    east: at,
                    south: line,
                }
            }
        }));
    }
    shots
}

/// 把来回折线改成从出发点所在的那一条线开始：先一条条扫到一头，再回来扫另一头。
/// 这样每一条线都与已经扫过、位置可靠的上一条重叠。
pub fn outward(shots: Vec<Shot>, base: Pos) -> Vec<Shot> {
    let columns = shots.len() >= 2 && shots[0].east == shots[1].east;
    let line = |s: &Shot| if columns { s.east } else { s.south };
    let along = |s: &Shot| if columns { s.south } else { s.east };
    let home = if columns { base.east } else { base.south };
    let mut lines: Vec<Vec<Shot>> = Vec::new();
    for s in shots {
        match lines.last_mut() {
            Some(l) if line(&l[0]) == line(&s) => l.push(s),
            _ => lines.push(vec![s]),
        }
    }
    let split = lines
        .iter()
        .position(|l| line(&l[0]) >= home)
        .unwrap_or(lines.len());
    let before = lines.drain(..split).rev().collect::<Vec<_>>();
    let mut out: Vec<Shot> = Vec::new();
    for mut l in lines.into_iter().chain(before) {
        // 从离上一张近的那一头开始。
        if let (Some(last), Some(first), Some(end)) = (out.last(), l.first(), l.last())
            && (along(last) - along(end)).abs() < (along(last) - along(first)).abs()
        {
            l.reverse();
        }
        out.extend(l);
    }
    out
}

/// 拍照点的先后顺序。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Pattern {
    /// 来回折线，一行行东西向飞，从出发点那一行往两边扫。
    Rows,
    /// 来回折线，一列列南北向飞。
    Columns,
    /// 从出发点一圈圈往外绕，每一张都挨着已经拍过的。
    Spiral,
}

/// 按指定的顺序排出盖住整个区域的拍照点。
pub fn pattern(region: Rect, fp: Footprint, overlap: f64, base: Pos, how: Pattern) -> Vec<Shot> {
    match how {
        Pattern::Rows => outward(lawnmower(region, fp, overlap, false), base),
        Pattern::Columns => outward(lawnmower(region, fp, overlap, true), base),
        Pattern::Spiral => {
            let east = stations(region.east, fp.east, overlap);
            let south = stations(region.south, fp.south, overlap);
            let nearest = |at: &[i32], to: i32| {
                (0..at.len() as i32)
                    .min_by_key(|&i| (at[i as usize] - to).abs())
                    .expect("至少一个")
            };
            let (ce, cs) = (nearest(&east, base.east), nearest(&south, base.south));
            let (ne, ns) = (east.len() as i32, south.len() as i32);
            let mut shots = Vec::new();
            let mut put = |i: i32, j: i32| {
                if (0..ne).contains(&i) && (0..ns).contains(&j) {
                    shots.push(Shot {
                        east: east[i as usize],
                        south: south[j as usize],
                    });
                }
            };
            put(ce, cs);
            for ring in 1..=ne.max(ns) {
                // 从东北角下方出发，顺时针绕一圈。
                let (mut i, mut j) = (ce + ring, cs - ring);
                for (di, dj) in [(0, 1), (-1, 0), (0, -1), (1, 0)] {
                    for _ in 0..2 * ring {
                        i += di;
                        j += dj;
                        put(i, j);
                    }
                }
            }
            shots
        }
    }
}
