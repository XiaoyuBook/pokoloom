//! 实测场地的记录，和“这一格上面看清了几层”。
//!
//! 全部规则从 `docs/island-schema.md` 的“净空的不变量”推出来，不另外逐例补：
//!
//! 1. **逐格、只认亲眼看过的。** 一条记录只对它量的时候实际看清的格（`ground` 里是数字的格）
//!    有发言权；它没看清的格，这条记录等于不存在。没有 `ground` 的旧记录不知道当时看清了哪些格，
//!    对任何格都没有发言权。
//! 2. **一格的净空是对它有发言权的记录里最新那条的说法。** 日期相同、或有没写日期的比不了时，
//!    取最少的。那条记录量净空时这一格的地面与现在不同，这一格就不作数。
//! 3. **合并与顺序无关、幂等。**
//! 4. **合并不丢有发言权的信息。** 能丢的只有每一格都被更新的记录盖过的旧说法。
//! 5. **大小有界。** 宽、深都不超过 [`MAX_SITE_SIDE`]。
use crate::{
    cell::Date,
    map::{IslandMap, LIMIT, Pos, Site},
};

/// 场地记录的宽、深最多多少格，与导入场地文件时的上限相同。
pub const MAX_SITE_SIDE: i32 = 4096;

/// 一格上面看清了几层。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Above {
    /// 没有一条记录亲眼看过这一格，或者这一格现在没有可用的地面读数。
    Unmeasured,
    /// 说了算的记录量净空时，这里的地面与现在不同：那时量的不再作数。
    Stale { then: i16, now: i16 },
    /// 看清了这么多层。说了算的记录不止一条、说法又不一样时 `doubt` 为真，取的是最少的。
    Clear { layers: i32, doubt: bool },
}

/// 一块场地现在还作数的净空。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Clearance {
    /// 这块场地范围里，净空作数的各格中最少的层数。
    pub layers: i32,
    /// 有的格几条记录说法不一、又分不出该信哪条时，这里说明为什么按最少的算。
    pub doubt: Option<String>,
}

impl Site {
    /// 大小和坐标在界内，`ground` 与大小对得上。读文件、合并都先查这个。
    pub fn fits(&self) -> bool {
        let side = |n: i32| (1..=MAX_SITE_SIDE).contains(&n);
        let near = |v: i32| (-LIMIT..=LIMIT).contains(&v);
        let shaped = |rows: &Vec<String>| {
            rows.len() == self.depth as usize
                && rows.iter().all(|row| {
                    row.len() == self.width as usize
                        && row.bytes().all(|c| c.is_ascii_digit() || c == b'?')
                })
        };
        side(self.width)
            && side(self.depth)
            && self.clear_layers >= 0
            && [
                self.anchor_east,
                self.anchor_south,
                self.origin_x,
                self.origin_z,
            ]
            .into_iter()
            .all(near)
            && self.ground.as_ref().is_none_or(shaped)
    }

    /// 旧格式：没有记下量净空时各格的地面，对任何格都没有发言权。
    pub fn is_legacy(&self) -> bool {
        self.ground.is_none()
    }

    /// 岛上占的范围：最西、最东、最北、最南。
    pub(crate) fn reach(&self) -> [i64; 4] {
        let east = i64::from(self.anchor_east) - i64::from(self.origin_x);
        let north = i64::from(self.anchor_south) + i64::from(self.origin_z);
        [
            east - i64::from(self.width) + 1,
            east,
            north,
            north + i64::from(self.depth) - 1,
        ]
    }

    /// 这一格在不在记录的范围里。在范围里不等于有发言权，见 [`Site::saw`]。
    pub fn covers(&self, p: Pos) -> bool {
        let [west, east, north, south] = self.reach();
        (west..=east).contains(&i64::from(p.east)) && (north..=south).contains(&i64::from(p.south))
    }

    /// 量的时候看清了这一格的话，给出当时的地面高度。给得出，这条记录对这一格才有发言权。
    pub fn saw(&self, p: Pos) -> Option<i16> {
        let [_, east, north, _] = self.reach();
        let (column, z) = (east - i64::from(p.east), i64::from(p.south) - north);
        let row = i64::from(self.depth) - 1 - z;
        let digit = *self
            .ground
            .as_ref()?
            .get(usize::try_from(row).ok()?)?
            .as_bytes()
            .get(usize::try_from(column).ok()?)?;
        digit.is_ascii_digit().then(|| i16::from(digit - b'0'))
    }

    /// 范围里的各格，从北到南、从西到东。调用前须已确认 [`Site::fits`]。
    pub fn cells(&self) -> impl Iterator<Item = Pos> + use<> {
        let [west, east, north, south] = self.reach();
        (north..=south).flat_map(move |s| (west..=east).map(move |e| Pos::new(e as i32, s as i32)))
    }
}

/// 对这一格说了算的记录，和它们量净空时这里的地面：有发言权的记录里，写了日期的只留最新的
/// 那一天，没写日期的比不了、全都留下。
fn governing<'a>(sites: impl Iterator<Item = &'a Site>, p: Pos) -> Vec<(&'a Site, i16)> {
    let voiced: Vec<(&Site, i16)> = sites.filter_map(|s| Some((s, s.saw(p)?))).collect();
    let newest: Option<Date> = voiced.iter().filter_map(|(s, _)| s.measured).max();
    voiced
        .into_iter()
        .filter(|(s, _)| s.measured.is_none() || s.measured == newest)
        .collect()
}

/// 旧格式的记录为什么不能用，怎么办。
pub(crate) fn legacy_reason(site: &Site) -> String {
    format!(
        "场地记录「{}」是旧格式，没有记下量净空时看清了哪些格，不能用来证明上面是空的；\
         请重新导入这块场地的场地文件（pokoloom-island import-field）再并进来",
        site.name
    )
}

impl IslandMap {
    /// 这一格上面看清了几层。规则见本模块开头的不变量 1、2。
    pub fn above(&self, p: Pos) -> Above {
        self.above_among(self.sites.iter(), p)
    }

    fn above_among<'a>(&self, sites: impl Iterator<Item = &'a Site>, p: Pos) -> Above {
        let Some(now) = self.get(p).reading().map(|r| r.height) else {
            return Above::Unmeasured;
        };
        let say = governing(sites, p);
        let Some(layers) = say.iter().map(|(s, _)| s.clear_layers).min() else {
            return Above::Unmeasured;
        };
        // 几条说了算的记录记的旧地面不一样时，报最低的那个：结论不能随记录的先后变。
        let changed = say
            .iter()
            .map(|(_, then)| *then)
            .filter(|then| *then != now);
        if let Some(then) = changed.min() {
            return Above::Stale { then, now };
        }
        let doubt = say.iter().any(|(s, _)| s.clear_layers != layers);
        Above::Clear { layers, doubt }
    }

    /// 范围盖着这一格的旧格式记录。只为把话说清楚：它不能证明净空。
    pub fn legacy_over(&self, p: Pos) -> Option<&Site> {
        self.sites.iter().find(|s| s.is_legacy() && s.covers(p))
    }

    /// 第 `index` 条场地记录的范围里现在还作数的净空：净空作数的各格中最少的。
    ///
    /// 旧格式的记录不能证明净空，报错并说明怎么办。范围里没有一格作数时也报错；若是因为地面
    /// 在量净空之后变了，说出是哪一格。
    pub fn clearance(&self, index: usize) -> Result<Clearance, String> {
        let site = self.sites.get(index).ok_or("没有这个场地")?;
        if site.is_legacy() {
            return Err(legacy_reason(site));
        }
        if !site.fits() {
            return Err(format!("场地记录「{}」的大小不对", site.name));
        }
        // 只有范围与它相交、自己有发言权的记录才可能影响这里。
        let [west, east, north, south] = site.reach();
        let near: Vec<&Site> = self
            .sites
            .iter()
            .filter(|t| !t.is_legacy())
            .filter(|t| {
                let [w, e, n, s] = t.reach();
                w <= east && e >= west && n <= south && s >= north
            })
            .collect();
        let (mut least, mut doubt, mut stale) = (None::<i32>, None, None);
        for p in site.cells() {
            match self.above_among(near.iter().copied(), p) {
                Above::Unmeasured => {}
                Above::Stale { then, now } => {
                    stale.get_or_insert((p, then, now));
                }
                Above::Clear {
                    layers,
                    doubt: unsure,
                } => {
                    least = Some(least.map_or(layers, |n| n.min(layers)));
                    if unsure && doubt.is_none() {
                        let said: Vec<String> = governing(near.iter().copied(), p)
                            .iter()
                            .map(|(s, _)| s.clear_layers.to_string())
                            .collect();
                        doubt = Some(format!(
                            "「{}」这块地有几条场地记录，对东 {} 南 {} 看清的层数说法不一（{} 层），\
                             日期相同或没写日期，分不出新旧，只能按最少的 {layers} 层算；请重新量一次",
                            site.name,
                            p.east,
                            p.south,
                            said.join("、"),
                        ));
                    }
                }
            }
        }
        match (least, stale) {
            (Some(layers), _) => Ok(Clearance { layers, doubt }),
            (None, Some((p, then, now))) => Err(format!(
                "「{}」里东 {} 南 {} 的地面在量净空之后变了（量的时候高 {then}，现在高 {now}），\
                 上面看清了几层不再作数，请重新量这块场地",
                site.name, p.east, p.south
            )),
            (None, None) => Err(format!(
                "「{}」的范围里现在没有一格可用：不是地面没有量过，就是上面看清几层没有量过",
                site.name
            )),
        }
    }

    /// 把 `more` 并进场地记录，再整理成与先后顺序无关的样子。返回因大小不对没有收下的条数。
    ///
    /// 整理只丢三样，都不改变任何一格的结论（不变量 3、4）：
    /// 一模一样的重复记录；同一范围已经有新格式记录的旧格式记录；每一个它有发言权的格都被
    /// 日期更新的记录盖过的记录。没写日期的记录比不了新旧，不会被盖过。
    pub(crate) fn settle_sites(&mut self, more: &[Site]) -> usize {
        let before = self.sites.len() + more.len();
        let mut all: Vec<Site> = Vec::with_capacity(before);
        for site in self.sites.drain(..).chain(more.iter().cloned()) {
            if site.fits() && !all.contains(&site) {
                all.push(site);
            }
        }
        let refused = more.iter().filter(|s| !s.fits()).count();
        let kept: Vec<bool> = all
            .iter()
            .map(|a| {
                if a.is_legacy() {
                    return !all.iter().any(|b| !b.is_legacy() && b.reach() == a.reach());
                }
                let Some(date) = a.measured else {
                    return true;
                };
                // 还有哪一格，没有更新的记录看过。
                a.cells().any(|p| {
                    a.saw(p).is_some()
                        && !all
                            .iter()
                            .any(|b| b.measured.is_some_and(|d| d > date) && b.saw(p).is_some())
                })
            })
            .collect();
        let mut keep = kept.into_iter();
        all.retain(|_| keep.next().unwrap_or(true));
        all.sort_by_cached_key(|s| {
            (
                s.reach(),
                s.measured,
                serde_json::to_string(s).unwrap_or_default(),
            )
        });
        self.sites = all;
        refused
    }
}
