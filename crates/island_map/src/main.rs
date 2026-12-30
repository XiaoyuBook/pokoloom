//! 岛模型文件的小工具：导入场地、合并、看覆盖情况。
use island_map::{Date, IslandMap, export_field, import_field};
use std::{env, fs, process::ExitCode};

const USAGE: &str = "用法：
  pokoloom-island import-field <场地.json> <日期 YYYY-MM-DD> <输出.json> [--manual]
  pokoloom-island export-field <岛.json> <输出.json>
  pokoloom-island merge <原有.json> <新扫.json> <输出.json>
  pokoloom-island stats <岛.json>";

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
