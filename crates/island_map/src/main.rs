//! 岛模型文件的小工具：导入场地、合并、看覆盖情况，以及把扫描总图转成默认岛。
use island_map::{
    BaseIsland, Date, Island, IslandMap, MAX_BLOCK_KEYS, ModelObjects, Surface, export_field,
    import_field, import_model, import_objects, import_survey, read_exclusions,
};
use std::{collections::BTreeMap, env, fs, process::ExitCode};

const USAGE: &str = "用法：
  pokoloom-island import-field <场地.json> <日期 YYYY-MM-DD> <输出.json> [--manual]
  pokoloom-island export-field <岛.json> <输出.json>
  pokoloom-island merge <原有.json> <新扫.json> <输出.json>
  pokoloom-island stats <岛.json>
  pokoloom-island import-default <总图.csv> <默认岛.json> [--exclude <排除区.csv>]... [--surface <说法>=<g|p|w|s|r|o>]... [--name <名称>]
  pokoloom-island import-model <网格.obj> <说明.json> <默认岛.json> <中心x,地面y,中心z> [名称] [物件对照.json] [--drain <液体名称>]...
  pokoloom-island diff <默认岛.json> <我的岛.json>";

/// 总图转默认岛，返回说明。出错时不写任何文件。
fn import_default(csv: &str, out: &str, options: &[&String]) -> Result<(), String> {
    let read = |path: &str| fs::read_to_string(path).map_err(|e| format!("读不了 {path}：{e}"));
    let (mut areas, mut words, mut name) = (Vec::new(), BTreeMap::new(), "默认岛".to_owned());
    for pair in options.chunks(2) {
        match pair {
            [flag, path] if *flag == "--exclude" => areas.extend(read_exclusions(&read(path)?)?),
            [flag, rule] if *flag == "--surface" => {
                let (word, letter) = rule.split_once('=').ok_or(USAGE)?;
                let mut letters = letter.chars();
                let surface = letters
                    .next()
                    .and_then(Surface::from_letter)
                    .filter(|_| letters.next().is_none())
                    .ok_or(USAGE)?;
                words.insert(word.trim().to_owned(), surface);
            }
            [flag, text] if *flag == "--name" => name.clone_from(text),
            _ => return Err(USAGE.into()),
        }
    }
    let (island, report) = import_survey(&read(csv)?, &name, &areas, &words)?;
    fs::write(out, island.to_json()).map_err(|e| format!("写不了 {out}：{e}"))?;
    for (state, count) in &report.states {
        println!("{state} {count} 格");
    }
    println!("写成已知高度 {} 格", report.known);
    if report.dropped_heights > 0 {
        println!(
            "{} 格不是“看清”却带着高度，高度没有采用",
            report.dropped_heights
        );
    }
    if report.no_surface > 0 {
        println!("{} 格看清了但没写地表，记作认不出", report.no_surface);
    }
    for (area, count) in areas.iter().zip(&report.excluded) {
        println!("排除区“{}”盖住 {count} 格", area.note);
        if *count == 0 {
            println!("  注意：一格也没盖住，核对一下坐标");
        }
    }
    if !report.extra_columns.is_empty() {
        println!("没有用到的列：{}", report.extra_columns.join("、"));
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    let read = |path: &String| fs::read_to_string(path).map_err(|e| format!("读不了 {path}：{e}"));
    let write = |path: &String, text: String| {
        fs::write(path, text).map_err(|e| format!("写不了 {path}：{e}"))
    };
    let args = args.iter().collect::<Vec<_>>();
    match args.as_slice() {
        [cmd, field, date, out, rest @ ..] if *cmd == "import-field" && rest.len() <= 1 => {
            let manual = match rest {
                [] => false,
                [flag] if *flag == "--manual" => true,
                _ => return Err(USAGE.into()),
            };
            let date = Date::parse(date).ok_or("日期要写成 YYYY-MM-DD")?;
            let map = import_field(&read(field)?, date, manual)?;
            write(out, map.to_json())
        }
        [cmd, island, out] if *cmd == "export-field" => write(
            out,
            export_field(&IslandMap::from_json(&read(island)?)?, 0)?,
        ),
        [cmd, old, new, out] if *cmd == "merge" => {
            let mut map = IslandMap::from_json(&read(old)?)?;
            let report = map.merge(&IslandMap::from_json(&read(new)?)?);
            println!(
                "新看清 {} 格，一致 {} 格，新矛盾 {} 格，与人工改正不符 {} 格，采用人工改正 {} 格",
                report.filled,
                report.confirmed,
                report.conflicts.len(),
                report.manual_disagreed.len(),
                report.manual_taken
            );
            for p in report.conflicts.iter().chain(&report.manual_disagreed) {
                println!("  待核对：东 {} 南 {}", p.east, p.south);
            }
            write(out, map.to_json())
        }
        [cmd, island] if *cmd == "stats" => {
            let map = IslandMap::from_json(&read(island)?)?;
            let c = map.coverage();
            println!(
                "看清 {} 格（其中人工改正 {}），扫过没看清 {} 格，矛盾 {} 格",
                c.clear, c.manual, c.unclear, c.conflict
            );
            if let Some((lo, hi)) = map.bounds() {
                println!(
                    "范围：东 {}..{}，南 {}..{}",
                    lo.east, hi.east, lo.south, hi.south
                );
            }
            Ok(())
        }
        [cmd, csv, out, options @ ..] if *cmd == "import-default" => {
            import_default(csv, out, options)
        }
        [cmd, obj, meta, out, center, rest @ ..] if *cmd == "import-model" => {
            let split = rest.iter().position(|a| *a == "--drain");
            let (rest, options) = rest.split_at(split.unwrap_or(rest.len()));
            let mut drained = Vec::new();
            for pair in options.chunks(2) {
                match pair {
                    [flag, liquid] if *flag == "--drain" => drained.push(liquid.as_str()),
                    _ => return Err(USAGE.into()),
                }
            }
            if rest.len() > 2 {
                return Err(USAGE.into());
            }
            let center = center
                .split(',')
                .map(|n| n.trim().parse::<i32>())
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .and_then(|c| <[i32; 3]>::try_from(c).ok())
                .ok_or(USAGE)?;
            let name = rest.first().map_or("默认岛", |n| n.as_str());
            let meta = read(meta)?;
            let (island, blocks, r) = import_model(&read(obj)?, &meta, name, center, &drained)?;
            let objects = match rest.get(1) {
                Some(table) => import_objects(&meta, &read(table)?, center, &island, &blocks)?,
                None => ModelObjects::default(),
            };
            write(out, blocks.to_json(&island, &objects))?;
            if !blocks.dropped.is_empty() {
                println!(
                    "方块有 {} 种，编辑器最多认 {MAX_BLOCK_KEYS} 种：留下露出最多的，下面 {} 种的格没有贴图，地形不受影响\n  {}",
                    blocks.keys.len() + blocks.dropped.len(),
                    blocks.dropped.len(),
                    blocks.dropped.join("\n  ")
                );
            }
            println!(
                "物件 {} 件，另有 {} 件从上面看不见，没有记",
                objects.placed.len(),
                objects.hidden
            );
            println!(
                "有高度 {} 格（水面 {}，其中有水底 {}；压在物件底下 {}），没读出 {} 格，岛外 {} 格",
                r.known, r.water, r.beds, r.under_objects, r.unread, r.outside
            );
            Ok(())
        }
        [cmd, base, mine] if *cmd == "diff" => {
            let island = Island::new(
                BaseIsland::from_json(&read(base)?)?,
                IslandMap::from_json(&read(mine)?)?,
            );
            let changed = island.differences();
            println!("与默认岛不同 {} 格", changed.len());
            for d in changed {
                println!(
                    "  东 {} 南 {}：{:?} → {:?}",
                    d.pos.east, d.pos.south, d.default, d.mine
                );
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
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
