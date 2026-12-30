//! 按岛模型、能量和背包里的食物排出扫描路线，列出三种方案。
use island_map::{IslandMap, Pos};
use scan_route::{
    End, Food, Footprint, Pace, Pattern, Plan, Rect, Request, Scheme, Supply, View, plan_all,
};
use std::{collections::BTreeMap, env, fs, process::ExitCode};

const USAGE: &str = "用法：pokoloom-scan-plan --region 西,北,东,南 --home 东,南 [选项]

坐标以宝可梦中心地面为原点，向东、向南为正。
  --map 文件          已有的岛模型；已经看清的地方不再去
  --start home|center 现在在哪，默认 center
  --energy X          现在的能量，百分点，默认 100
  --view 宽,深        一张照片看清的范围，格，默认 15,9
  --overlap X         相邻照片重叠的比例，默认 0.3
  --meals N --carrots N --berries N   背包里的料理、红萝卜、树果份数，默认 0
  --center-used       今天已经在宝可梦中心休息过
  --no-date           不同意调主机日期
  --json              把各方案写成 JSON";

fn pair(text: &str) -> Option<(i32, i32)> {
    let (a, b) = text.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn run(args: &[String]) -> Result<(), String> {
    let mut opts = BTreeMap::new();
    let mut it = args.iter();
    while let Some(key) = it.next() {
        let flag = matches!(key.as_str(), "--center-used" | "--no-date" | "--json");
        opts.insert(
            key.as_str(),
            if flag {
                "1"
            } else {
                it.next().ok_or(USAGE)?.as_str()
            },
        );
    }
    let mut take = |key: &str| opts.remove(key);
    let number = |v: Option<&str>, default: f64| match v {
        None => Ok(default),
        Some(v) => v.parse::<f64>().map_err(|_| USAGE.to_owned()),
    };
    let region = take("--region")
        .ok_or(USAGE)?
        .split(',')
        .map(|v| v.trim().parse::<i32>())
        .collect::<Result<Vec<_>, _>>();
    let [west, north, east, south] = region.map_err(|_| USAGE)?[..] else {
        return Err(USAGE.into());
    };
    if west > east || north > south {
        return Err("--region 要先写西、北，再写东、南".into());
    }
    let home = pair(take("--home").ok_or(USAGE)?).ok_or(USAGE)?;
    let home = Pos::new(home.0, home.1);
    let center = Pos::new(0, 0);
    let map = match take("--map") {
        Some(path) => IslandMap::from_json(
            &fs::read_to_string(path).map_err(|e| format!("读不了 {path}：{e}"))?,
        )?,
        None => IslandMap::new("空"),
    };
    let start = match take("--start") {
        None | Some("center") => center,
        Some("home") => home,
        _ => return Err(USAGE.into()),
    };
    let (w, d) = take("--view")
        .map_or(Some((15, 9)), pair)
        .filter(|v| v.0 >= 1 && v.1 >= 1)
        .ok_or(USAGE)?;
    let count = |v: Option<&str>| number(v, 0.0).map(|n| n.max(0.0) as u32);
    let req = Request {
        map: &map,
        region: Rect {
            east: (west, east),
            south: (north, south),
        },
        home,
        center,
        start,
        energy: number(take("--energy"), 100.0)?,
        view: View {
            footprint: Footprint {
                east: (-(w / 2), w - 1 - w / 2),
                south: (-(d / 2), d - 1 - d / 2),
            },
            overlap: number(take("--overlap"), 0.3)?.clamp(0.0, 0.9),
            pattern: Pattern::Spiral,
        },
        food: Food {
            meals: count(take("--meals"))?,
            carrots: count(take("--carrots"))?,
            berries: count(take("--berries"))?,
        },
        supply: Supply {
            center_free_today: take("--center-used").is_none(),
            date_change: take("--no-date").is_none(),
        },
        pace: Pace::default(),
    };
    let json = take("--json").is_some();
    if let Some(key) = opts.keys().next() {
        return Err(format!("不认识的选项 {key}\n{USAGE}"));
    }
    let plans = plan_all(&req);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&plans).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    for (i, p) in plans.iter().enumerate() {
        println!(
            "{}{}",
            if i == 0 { "推荐：" } else { "可选：" },
            describe(p)
        );
    }
    println!("\n推荐方案各趟：");
    for (i, t) in plans[0].trips.iter().enumerate() {
        let end = match t.end {
            End::RestAtCenter => "回宝可梦中心休息",
            End::ChangeDate => "回到补给点后调日期，人回到家",
            End::WaitNextDay => "回宝可梦中心，等现实里的下一天再休息",
            End::Finish => "扫完，回到补给点",
        };
        println!(
            "  第 {} 趟：从（东 {}，南 {}）出发，拍 {} 张，{:.1} 分钟，回到时能量 {:.0}%，{end}",
            i + 1,
            t.from.east,
            t.from.south,
            t.shots().count(),
            t.seconds / 60.0,
            t.energy_end
        );
    }
    println!("\n用时和能量是按假设的参数估的，需要实机校准；见 docs/scan-route.md。");
    Ok(())
}

fn describe(p: &Plan) -> String {
    let name = match p.scheme {
        Scheme::EatInPlace => "原地吃（食物充足）",
        Scheme::Mixed => "混用（食物留给远处）",
        Scheme::SupplyOnly => "只靠宝可梦中心和调日期（不吃东西）",
    };
    let mut text = format!(
        "{name}：{} 趟，拍 {} 张，约 {:.0} 分钟，{:.1} 管能量；吃料理 {}、红萝卜 {}、树果 {}；中心休息 {} 次，调日期 {} 次",
        p.trips.len(),
        p.shots,
        p.seconds / 60.0,
        p.energy / 100.0,
        p.eaten.meals,
        p.eaten.carrots,
        p.eaten.berries,
        p.center_rests,
        p.date_changes
    );
    if p.days_waited > 0 {
        text += &format!("，要等 {} 个现实里的第二天", p.days_waited);
    }
    if !p.unreachable.is_empty() {
        text += &format!(
            "；有 {} 个拍照点满能量也够不着，这个方案扫不完",
            p.unreachable.len()
        );
    }
    text
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
