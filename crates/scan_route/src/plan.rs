//! 分趟与补给。
use crate::route::{Footprint, Pattern, Rect, Shot, pattern};
use island_map::{IslandMap, Pos, Status};
use serde::Serialize;

/// 背包里能补能量的食物份数。认不准、读不清的按没有算，不要报进来。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Food {
    /// 任意料理，回满。
    pub meals: u32,
    /// 红萝卜，约回 75%。
    pub carrots: u32,
    /// 树果，约回 25%。
    pub berries: u32,
}

impl Food {
    pub const MEAL: f64 = 100.0;
    pub const CARROT: f64 = 75.0;
    pub const BERRY: f64 = 25.0;

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 一张照片看清的范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub footprint: Footprint,
    /// 相邻照片重叠的比例。
    pub overlap: f64,
    pub pattern: Pattern,
}

/// 用时与耗能的估算参数。速度和耗能是实测值，其余是假设，需要实机校准。
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pace {
    /// 格/秒。
    pub speed: f64,
    /// 每秒耗能，百分点；悬停与飞行相同。
    pub drain: f64,
    /// 翻山、升降让实际用时是平飞的几倍。
    pub terrain: f64,
    /// 停下拍一张几秒；边飞边拍填 0。
    pub settle: f64,
    /// 赶路时每隔几格停下拍一张认位置；0 表示不停。
    pub fix_every: f64,
    /// 任何时候都不低于这个能量，百分点。
    pub reserve: f64,
    /// 估算返回耗能时乘的余量。
    pub margin: f64,
    /// 原地吃一份东西几秒。
    pub eat: f64,
    /// 在宝可梦中心休息一次几秒。
    pub rest: f64,
    /// 调一次主机日期、起床出门几秒。
    pub date: f64,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            speed: 4.2,
            drain: 0.21,
            terrain: 2.0,
            settle: 1.2,
            fix_every: 20.0,
            reserve: 5.0,
            margin: 1.3,
            eat: 15.0,
            rest: 30.0,
            date: 90.0,
        }
    }
}

/// 可以用哪些不耗食物的补给办法。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Supply {
    /// 今天宝可梦中心还没休息过。
    pub center_free_today: bool,
    /// 玩家同意调主机日期。
    pub date_change: bool,
}

/// 三种方案。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Scheme {
    /// 食物充足：能量用尽就原地吃，一口气扫完，用时最短。
    EatInPlace,
    /// 只有一部分：近处靠宝可梦中心和调日期，食物留给离补给点远的地方。
    Mixed,
    /// 完全没有：每趟从补给点出发并返回，靠宝可梦中心和调日期补。
    SupplyOnly,
}

pub struct Request<'a> {
    /// 已知的岛模型，可以是空的。已经全部看清的地方不再去。
    pub map: &'a IslandMap,
    pub region: Rect,
    pub home: Pos,
    pub center: Pos,
    /// 现在在哪（家或宝可梦中心）和剩多少能量。
    pub start: Pos,
    pub energy: f64,
    pub view: View,
    pub food: Food,
    pub supply: Supply,
    pub pace: Pace,
}

/// 一趟里依次做的事。
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Step {
    /// 飞到这里拍一张。
    Shoot(Shot),
    /// 原地吃：料理、红萝卜、树果各几份。
    Eat {
        meals: u32,
        carrots: u32,
        berries: u32,
    },
}

/// 一趟怎么结束。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum End {
    /// 回宝可梦中心休息，回满。
    RestAtCenter,
    /// 回到补给点后把主机日期加一天，回满，人回到家里。
    ChangeDate,
    /// 回到补给点，等现实里的下一天再去宝可梦中心。
    WaitNextDay,
    /// 全部拍完，回到补给点。
    Finish,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Trip {
    pub from: Pos,
    /// 结束时回到哪里。
    pub to: Pos,
    pub steps: Vec<Step>,
    pub end: End,
    pub energy_start: f64,
    /// 回到 `to` 时预计还剩多少；全程的最低点不低于保留量。
    pub energy_end: f64,
    /// 这一趟的用时，含结束时的补给。
    pub seconds: f64,
}

impl Trip {
    pub fn shots(&self) -> impl Iterator<Item = Shot> + '_ {
        self.steps.iter().filter_map(|s| match s {
            Step::Shoot(shot) => Some(*shot),
            Step::Eat { .. } => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub scheme: Scheme,
    pub trips: Vec<Trip>,
    pub seconds: f64,
    /// 一共用掉多少能量，百分点；100 是一管。
    pub energy: f64,
    pub eaten: Food,
    pub center_rests: u32,
    pub date_changes: u32,
    /// 要等几次现实里的下一天（不调日期时才会有）。
    pub days_waited: u32,
    pub shots: usize,
    /// 满能量也够不着的拍照点；不为空时这个方案扫不完。
    pub unreachable: Vec<Shot>,
}

struct Walker<'a> {
    req: &'a Request<'a>,
    at: Pos,
    energy: f64,
    seconds: f64,
    used: f64,
}

impl Walker<'_> {
    fn seconds_to(&self, from: Pos, to: Pos) -> f64 {
        let p = &self.req.pace;
        let run = f64::from(to.east - from.east).hypot(f64::from(to.south - from.south));
        let stops = if p.fix_every > 0.0 {
            (run / p.fix_every).floor()
        } else {
            0.0
        };
        run / p.speed * p.terrain + stops * p.settle
    }

    /// 从 `from` 飞到 `to` 的耗能；`shoot` 时再加拍一张。
    fn cost(&self, from: Pos, to: Pos, shoot: bool) -> f64 {
        let p = &self.req.pace;
        (self.seconds_to(from, to) + if shoot { p.settle } else { 0.0 }) * p.drain
    }

    /// 回到最近的补给点要多少能量（含余量）和回到哪。
    fn way_back(&self, from: Pos, to: &[Pos]) -> (f64, Pos) {
        to.iter()
            .map(|&b| (self.cost(from, b, false) * self.req.pace.margin, b))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("至少一个补给点")
    }

    fn go(&mut self, to: Pos, shoot: bool) {
        let p = &self.req.pace;
        let seconds = self.seconds_to(self.at, to) + if shoot { p.settle } else { 0.0 };
        self.seconds += seconds;
        self.energy -= seconds * p.drain;
        self.used += seconds * p.drain;
        self.at = to;
    }
}

fn stock(food: &Food) -> f64 {
    f64::from(food.meals) * Food::MEAL
        + f64::from(food.carrots) * Food::CARROT
        + f64::from(food.berries) * Food::BERRY
}

/// 把食物吃到够用为止：先料理，再红萝卜，最后树果，减少开菜单的次数。
/// 会溢出一截的不吃，除非不吃就不够 `must`。
fn eat(energy: &mut f64, want: f64, must: f64, food: &mut Food) -> Food {
    let mut eaten = Food::default();
    type Pick = fn(&mut Food) -> &mut u32;
    let kinds: [(f64, Pick); 3] = [
        (Food::MEAL, |f| &mut f.meals),
        (Food::CARROT, |f| &mut f.carrots),
        (Food::BERRY, |f| &mut f.berries),
    ];
    for (gain, pick) in kinds {
        while *pick(food) > 0
            && *energy < want.min(100.0)
            && (*energy + gain <= 105.0 || *energy < must)
        {
            *pick(food) -= 1;
            *pick(&mut eaten) += 1;
            *energy = (*energy + gain).min(100.0);
        }
    }
    eaten
}

fn todo(req: &Request) -> Vec<Shot> {
    let v = &req.view;
    pattern(req.region, v.footprint, v.overlap, req.start, v.pattern)
        .into_iter()
        .filter(|s| {
            v.footprint
                .at(s.pos())
                .cells()
                .any(|p| req.region.contains(p) && req.map.get(p).status() != Status::Clear)
        })
        .collect()
}

/// 按指定方案排出分趟的路线。
pub fn plan(req: &Request, scheme: Scheme) -> Plan {
    let pace = &req.pace;
    let bases = [req.home, req.center];
    let shots = todo(req);
    let mut food = if scheme == Scheme::SupplyOnly {
        Food::default()
    } else {
        req.food
    };
    let mut walker = Walker {
        req,
        at: req.start,
        energy: req.energy.clamp(0.0, 100.0),
        seconds: 0.0,
        used: 0.0,
    };
    // 从第 i 张起把剩下的都拍完要多少能量，用来判断“吃到够用为止”。
    let mut rest = vec![0.0; shots.len() + 1];
    for i in (0..shots.len().saturating_sub(1)).rev() {
        rest[i] = rest[i + 1] + walker.cost(shots[i].pos(), shots[i + 1].pos(), true);
    }
    // 只有一部分食物时，留给离补给点远的拍照点：从最远的往近处数，数到食物够用的那么远为止。
    let eat_beyond = match scheme {
        Scheme::EatInPlace => 0.0,
        Scheme::SupplyOnly => f64::INFINITY,
        Scheme::Mixed => {
            let mut far = shots
                .iter()
                .map(|s| walker.way_back(s.pos(), &bases).0)
                .collect::<Vec<_>>();
            far.sort_by(|a, b| b.total_cmp(a));
            let step = if shots.len() > 1 {
                rest[0] / (shots.len() - 1) as f64
            } else {
                pace.settle * pace.drain
            };
            let n = ((stock(&req.food) / step.max(1e-9)) as usize).min(far.len());
            if n == 0 { f64::INFINITY } else { far[n - 1] }
        }
    };
    let mut out = Plan {
        scheme,
        trips: Vec::new(),
        seconds: 0.0,
        energy: 0.0,
        eaten: Food::default(),
        center_rests: 0,
        date_changes: 0,
        days_waited: 0,
        shots: shots.len(),
        unreachable: Vec::new(),
    };
    let mut center_free = req.supply.center_free_today;
    let mut next = 0;
    while next < shots.len() {
        let mut trip = Trip {
            from: walker.at,
            to: walker.at,
            steps: Vec::new(),
            end: End::Finish,
            energy_start: walker.energy,
            energy_end: 0.0,
            seconds: 0.0,
        };
        let began = (walker.seconds, next, walker.energy);
        // 这一趟回哪里：中心今天还能休息、或者不能调日期，就回中心；否则回近的那个。
        let to_center = scheme != Scheme::EatInPlace && (center_free || !req.supply.date_change);
        let homes: &[Pos] = if to_center { &bases[1..] } else { &bases };
        let bite = |walker: &mut Walker,
                    food: &mut Food,
                    out: &mut Plan,
                    trip: &mut Trip,
                    want: f64,
                    must: f64| {
            let got = eat(&mut walker.energy, want, must, food);
            let n = got.meals + got.carrots + got.berries;
            if n > 0 {
                walker.seconds += f64::from(n) * pace.eat;
                out.eaten.meals += got.meals;
                out.eaten.carrots += got.carrots;
                out.eaten.berries += got.berries;
                trip.steps.push(Step::Eat {
                    meals: got.meals,
                    carrots: got.carrots,
                    berries: got.berries,
                });
            }
        };
        while next < shots.len() {
            let target = shots[next].pos();
            let step = walker.cost(walker.at, target, true);
            let back = walker.way_back(target, homes).0;
            // 拍完这一张还回得去：要么能量够，要么包里的食物够补上差的那一截。
            let may_eat = walker.way_back(walker.at, &bases).0 >= eat_beyond && stock(&food) > 0.0;
            let short = step + back + pace.reserve - walker.energy;
            if short > 0.0 && !may_eat {
                break;
            }
            if walker.energy < step + pace.reserve {
                // 真的走不动了才吃，吃到够把剩下的拍完并回去为止。
                bite(
                    &mut walker,
                    &mut food,
                    &mut out,
                    &mut trip,
                    step + rest[next] + back + pace.reserve,
                    step + pace.reserve,
                );
                if walker.energy < step + pace.reserve {
                    break;
                }
            }
            if step + back + pace.reserve - walker.energy > stock(&food) {
                break;
            }
            walker.go(target, true);
            trip.steps.push(Step::Shoot(shots[next]));
            next += 1;
        }
        let done = next == shots.len();
        if next == began.1 && began.2 >= 100.0 - 1e-9 {
            // 满能量从补给点出发也拍不到下一张：这个方案到不了那里。
            out.unreachable.extend(&shots[next..]);
            break;
        }
        // 一张都没拍成（出发时能量就不够）：不飞了，就在原地补。
        let (back, to) = if next == began.1 {
            (0.0, walker.at)
        } else {
            walker.way_back(walker.at, homes)
        };
        if walker.energy < back + pace.reserve {
            bite(
                &mut walker,
                &mut food,
                &mut out,
                &mut trip,
                back + pace.reserve,
                back + pace.reserve,
            );
        }
        walker.go(to, false);
        trip.to = to;
        trip.energy_end = walker.energy;
        trip.end = if done {
            End::Finish
        } else if center_free && to == req.center {
            center_free = false;
            out.center_rests += 1;
            walker.seconds += pace.rest;
            walker.energy = 100.0;
            End::RestAtCenter
        } else if req.supply.date_change {
            // 新的一天：人回到家里，中心又可以休息一次。
            center_free = true;
            out.date_changes += 1;
            walker.seconds += pace.date;
            walker.energy = 100.0;
            walker.at = req.home;
            End::ChangeDate
        } else {
            // 在中心等现实里的下一天，再休息。
            out.days_waited += 1;
            out.center_rests += 1;
            walker.seconds += pace.rest;
            walker.energy = 100.0;
            walker.at = req.center;
            End::WaitNextDay
        };
        trip.seconds = walker.seconds - began.0;
        out.trips.push(trip);
    }
    out.seconds = walker.seconds;
    out.energy = walker.used;
    out
}

/// 按食物多少选方案：够原地吃完全程的用“原地吃”，一点没有的用“只靠补给点”，其余混用。
pub fn pick(req: &Request) -> Scheme {
    if req.food.is_empty() {
        return Scheme::SupplyOnly;
    }
    let all = plan(req, Scheme::EatInPlace);
    let on_food_alone =
        all.unreachable.is_empty() && all.center_rests + all.date_changes + all.days_waited == 0;
    if on_food_alone {
        Scheme::EatInPlace
    } else {
        Scheme::Mixed
    }
}

/// 推荐的方案排第一，后面是其余可选的方案，供玩家确认或改选。
pub fn plan_all(req: &Request) -> Vec<Plan> {
    let first = pick(req);
    let mut schemes = vec![first];
    for s in [Scheme::EatInPlace, Scheme::Mixed, Scheme::SupplyOnly] {
        if s != first && (s == Scheme::SupplyOnly || !req.food.is_empty()) {
            schemes.push(s);
        }
    }
    schemes.into_iter().map(|s| plan(req, s)).collect()
}
