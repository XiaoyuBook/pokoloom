//! 放好落位只是算一遍，不开任何设备。这一点由编译保证：桌面软件引用本 crate 时关掉 `device`
//! 特性，串口、采集、读画面的 crate 都成了可选依赖，纯计算的模块里一旦用到它们就编译不过。
//! 这里钉住这个安排本身没有被改掉。
const LIB: &str = include_str!("../src/lib.rs");
const MANIFEST: &str = include_str!("../Cargo.toml");
const DESKTOP: &str = include_str!("../../../apps/desktop/src-tauri/Cargo.toml");
/// 不开 `device` 也在的模块。
const PURE: [(&str, &str); 6] = [
    ("air", include_str!("../src/air.rs")),
    ("field", include_str!("../src/field.rs")),
    ("placed", include_str!("../src/placed.rs")),
    ("plan", include_str!("../src/plan.rs")),
    ("quote", include_str!("../src/quote.rs")),
    ("route", include_str!("../src/route.rs")),
];

#[test]
fn only_the_pure_modules_are_built_without_the_device_feature() {
    let mut open = Vec::new();
    let mut gated = false;
    for line in LIB.lines() {
        let module = line
            .strip_prefix("pub mod ")
            .or_else(|| line.strip_prefix("mod "));
        if let (Some(name), false) = (module, gated) {
            open.push(name.trim_end_matches(';'));
        }
        gated = line == "#[cfg(feature = \"device\")]";
    }
    assert_eq!(open, PURE.map(|(name, _)| name));
}

#[test]
fn every_device_crate_is_optional_and_the_desktop_leaves_them_out() {
    for name in ["input_port", "video_hub", "vision_ops", "jpeg-encoder"] {
        let line = MANIFEST
            .lines()
            .find(|l| l.starts_with(&format!("{name} = ")))
            .unwrap_or_else(|| panic!("{name}"));
        assert!(line.contains("optional = true"), "{line}");
        assert!(MANIFEST.contains(&format!("\"dep:{name}\"")), "{name}");
    }
    assert!(MANIFEST.contains("required-features = [\"device\"]"));
    let line = DESKTOP
        .lines()
        .find(|l| l.starts_with("auto_build = "))
        .unwrap();
    assert!(line.contains("default-features = false"), "{line}");
    assert!(!line.contains("features = [\"device\"]") && !line.contains("\"device\""));
}

/// 纯计算的模块自己也不读写文件、不起进程、不连网络。
#[test]
fn the_pure_modules_touch_nothing_outside_memory() {
    for (name, source) in PURE {
        // 模块末尾的单元测试可以用别的。
        let source = source.split("#[cfg(test)]").next().unwrap();
        for word in ["std::fs", "std::net", "std::process", "std::env", "File::"] {
            assert!(!source.contains(word), "{name}.rs 里出现了 {word}");
        }
    }
}

/// 说明文件的“组成”表要列出每一个公开模块，也不能再说桌面软件没有接入。
#[test]
fn the_readme_lists_every_public_module() {
    let readme = include_str!("../README.md");
    let modules: Vec<&str> = LIB
        .lines()
        .filter_map(|line| line.strip_prefix("pub mod "))
        .map(|name| name.trim_end_matches(';'))
        // 命令行入口不是一个可以单独引用的部件。
        .filter(|name| *name != "cli")
        .collect();
    assert!(modules.len() >= 11, "{modules:?}");
    for name in modules {
        assert!(
            readme.contains(&format!("| `{name}` |")),
            "组成表里没有 {name}"
        );
    }
    assert!(!readme.contains("尚未接入沙盘与桌面界面"));
    assert!(readme.contains("桌面软件只用其中的纯计算"));
}
