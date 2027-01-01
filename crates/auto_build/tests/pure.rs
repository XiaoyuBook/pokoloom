//! 桌面软件只调用 `placed` 与 `quote`。这两个入口以及它们用到的场地检查，源码里不得出现
//! 串口、采集、文件或进程：放好落位只是算一遍，不开任何设备。
const ENTRY: [(&str, &str); 3] = [
    ("placed.rs", include_str!("../src/placed.rs")),
    ("quote.rs", include_str!("../src/quote.rs")),
    ("field.rs", include_str!("../src/field.rs")),
];
/// 规划本体。`air` 只从 `sight` 借两个纯数据类型，不读画面。
const PLANNING: [(&str, &str); 2] = [
    ("air.rs", include_str!("../src/air.rs")),
    ("plan.rs", include_str!("../src/plan.rs")),
];
const DEVICES: [&str; 12] = [
    "input_port",
    "video_hub",
    "vision_ops",
    "serialport",
    "crate::run",
    "crate::rig",
    "crate::film",
    "crate::record",
    "crate::cli",
    "std::fs",
    "std::net",
    "std::process",
];

#[test]
fn planning_entry_points_never_reach_for_a_device() {
    for (name, source) in ENTRY.iter().chain(&PLANNING) {
        for word in DEVICES {
            assert!(!source.contains(word), "{name} 里出现了 {word}");
        }
    }
    for (name, source) in ENTRY {
        for word in ["sight", "Shot", "RawFrame"] {
            assert!(!source.contains(word), "{name} 里出现了 {word}");
        }
    }
    let air = PLANNING[0].1;
    let borrowed: Vec<&str> = air.lines().filter(|l| l.contains("sight::")).collect();
    assert_eq!(borrowed, ["use crate::sight::{Side, Vote};"]);
}
