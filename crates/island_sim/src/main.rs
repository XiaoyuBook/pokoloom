//! 在假岛上跑一次模拟扫描并输出统计。
use island_map::Date;
use island_sim::{Flight, Lens, Scanner, Stop, World, scan::audit};
use std::{collections::BTreeMap, env, fs, process::ExitCode};

const USAGE: &str = "用法：
  pokoloom-island-sim scan [选项]     在假岛上扫一遍，输出统计
  pokoloom-island-sim world [选项]    只生成假岛，写成岛模型文件（需要 --out）
  pokoloom-island-sim bench [--size N] [--seeds 1,2,3]  比较不同扫法，输出 Markdown 表

选项（都可省略）：
  --seed N            种子，默认 1
  --size N            岛的边长，格，默认 128
  --altitude X        镜头离地几层，默认 10
  --pitch X           俯角，度，90 为正下方，默认 90
  --overlap X         相邻照片重叠的比例，默认 0.3
  --passes N          补扫几轮，默认 2
  --moving            边飞边拍
  --drop-frames P     每张照片丢失的概率
  --drift X           额外的定位误差，格/格
  --energy-scale X    实际耗能是预计的几倍
  --disconnect-after N  写完第 N 张照片后断开一次
  --push N,东,南      拍第 N 张前被推开几格
  --rescues N         位置丢失后，允许人工带回出发点接着扫几次，默认 3
  --out 文件          把得到的岛模型写到这里";

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    if cmd == "help" || cmd == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    if cmd == "bench" {
        let (mut size, mut seeds) = (128, vec![1, 2, 3, 4]);
        for pair in rest.chunks(2) {
            match pair {
                [k, v] if k == "--size" => size = v.parse().map_err(|_| USAGE)?,
                [k, v] if k == "--seeds" => {
                    seeds = v
                        .split(',')
                        .map(str::parse)
                        .collect::<Result<_, _>>()
                        .map_err(|_| USAGE)?;
                }
                _ => return Err(USAGE.into()),
            }
        }
        if !(48..=1024).contains(&size) || seeds.is_empty() {
            return Err(USAGE.into());
        }
        println!("假岛 {size}×{size} 格，种子 {seeds:?}，各项为这几座岛的合计或平均。\n");
        print!("{}", island_sim::bench::compare(size, &seeds, 6).0);
        return Ok(());
    }
    let mut opts = BTreeMap::new();
    let mut it = rest.iter();
    while let Some(key) = it.next() {
        let value = if key == "--moving" {
            "1"
        } else {
            it.next().ok_or(USAGE)?.as_str()
        };
        opts.insert(key.as_str(), value);
    }
    let mut take = |key: &str, default: f64| -> Result<f64, String> {
        match opts.remove(key) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|_| format!("{key} 要是数字")),
        }
    };
    let seed = take("--seed", 1.0)? as u64;
    let size = take("--size", 128.0)? as i32;
    if !(48..=1024).contains(&size) {
        return Err("--size 要在 48 到 1024 之间".into());
    }
    let lens = Lens {
        altitude: take("--altitude", 10.0)?,
        pitch_deg: take("--pitch", 90.0)?,
        ..Lens::default()
    };
    let overlap = take("--overlap", 0.3)?;
    let passes = take("--passes", 2.0)? as usize;
    let flight = Flight {
        moving: take("--moving", 0.0)? > 0.0,
        ..Flight::default()
    };
    let world = World::generate(seed, size, size);
    let mut sc = Scanner::new(&world, lens, flight, seed ^ 0x5CA7);
    sc.faults.drop_frame = take("--drop-frames", 0.0)?;
    sc.faults.drift = take("--drift", 0.0)?;
    sc.faults.energy_scale = take("--energy-scale", 1.0)?;
    sc.rescues = take("--rescues", 3.0)? as usize;
    sc.faults.disconnect_after = opts
        .remove("--disconnect-after")
        .map(|v| v.parse().map_err(|_| USAGE))
        .transpose()?;
    if let Some(v) = opts.remove("--push") {
        let n = v
            .split(',')
            .map(str::parse::<i32>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| USAGE)?;
        let [at, east, south] = n[..] else {
            return Err(USAGE.into());
        };
        sc.faults.push = Some((at.max(0) as usize, east, south));
    }
    let out = opts.remove("--out");
    if let Some(key) = opts.keys().next() {
        return Err(format!("不认识的选项 {key}\n{USAGE}"));
    }
    let date = Date::new(2026, 1, 1).expect("固定日期");
    let save = |map: &island_map::IslandMap| match out {
        Some(path) => fs::write(path, map.to_json()).map_err(|e| format!("写不了 {path}：{e}")),
        None => Ok(()),
    };
    match cmd.as_str() {
        "world" => {
            if out.is_none() {
                return Err(USAGE.into());
            }
            save(&world.to_map(&format!("模拟岛（种子 {seed}）"), date))
        }
        "scan" => {
            let mut map = island_map::IslandMap::new(format!("模拟扫描（种子 {seed}）"));
            let stops = sc.scan(&mut map, world.rect(), overlap, world.center, date, passes);
            let a = audit(&world, &map, world.rect());
            let s = &sc.stats;
            let count = |what: Stop| stops.iter().filter(|x| **x == what).count();
            let pct = |n: usize| 100.0 * n as f64 / a.cells as f64;
            println!(
                "假岛 {size}×{size} 格，种子 {seed}；镜头离地 {} 层，俯角 {}°，重叠 {overlap}",
                sc.lens.altitude, sc.lens.pitch_deg
            );
            println!("结束原因：{:?}", stops.last().unwrap_or(&Stop::Done));
            println!(
                "趟数 {}（能量不足返回 {}，就地降落 {}，断开 {}，照片丢失返回 {}，位置丢失 {}）",
                s.trips,
                count(Stop::EnergyLow),
                count(Stop::LandedOut),
                count(Stop::Disconnected),
                count(Stop::Missed),
                count(Stop::Drifted)
            );
            println!(
                "照片 {} 张（其中认位置 {}，配准时挪位 {}，位置没完全确定 {}），丢失 {}，因位置不确定没写 {} 格次",
                s.frames, s.fixes, s.shifted, s.unanchored, s.dropped, s.withheld
            );
            println!(
                "用时 {:.1} 分钟，能量 {:.2} 管",
                s.seconds / 60.0,
                s.energy / 100.0
            );
            println!(
                "看清 {} 格（{:.1}%），未知 {}（{:.1}%），矛盾 {}（{:.2}%）",
                a.clear,
                pct(a.clear),
                a.unknown,
                pct(a.unknown),
                a.conflict,
                pct(a.conflict)
            );
            println!(
                "每分钟看清 {:.0} 格，每管能量看清 {:.0} 格",
                a.clear as f64 / (s.seconds / 60.0),
                a.clear as f64 / (s.energy / 100.0)
            );
            println!(
                "对照真实情况：看清的格里读错 {} 格；位置最多偏过 {:.1} 格，结束时偏 {:.1} 格",
                a.wrong,
                s.worst_drift,
                (sc.actual.0 - sc.believed.0).hypot(sc.actual.1 - sc.believed.1)
            );
            save(&map)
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
