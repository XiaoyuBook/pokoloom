//! `go-build --progress` 的标准输出能不能直接交给别的程序读。只规划，不碰设备。
use serde_json::{Value, json};
use std::process::{Command, Output};

const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");

fn go_build(more: &[&str]) -> Output {
    let file = |name: &str| format!("{EXAMPLES}/{name}");
    Command::new(env!("CARGO_BIN_EXE_pokoloom-build"))
        .args(["go-build", "--at", "0,0", "--from", "-10,41", "--dry-run"])
        .args(["--field", &file("field_test_site.json")])
        .args(["--island", &file("island_field_test_site.json")])
        .args(["--blueprint", &file("blueprint_house_5x5x5.json")])
        .args(more)
        .output()
        .unwrap()
}

fn lines(out: &Output) -> Vec<Value> {
    let text = std::str::from_utf8(&out.stdout).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}：{l}")))
        .collect()
}

#[test]
fn every_line_is_json_and_the_last_one_tells_the_outcome() {
    let good = go_build(&["--progress"]);
    assert!(good.status.success());
    assert_eq!(
        lines(&good),
        [json!({"stage": "check"}), json!({"stage": "done"})]
    );
    assert!(String::from_utf8_lossy(&good.stderr).contains("落脚格"));

    let short = go_build(&["--progress", "--stock", "20"]);
    assert!(!short.status.success());
    let said = lines(&short);
    assert_eq!(said.len(), 2);
    assert_eq!(said[1]["stage"], "stopped");
    assert!(said[1]["why"].as_str().unwrap().contains("方块不够"));

    // 参数写错，也要读得到原因。
    let typo = lines(&go_build(&["--progress", "--typo", "1"]));
    assert_eq!(typo.len(), 1);
    assert!(typo[0]["why"].as_str().unwrap().contains("--typo"));
}

#[test]
fn without_the_switch_the_output_is_for_people() {
    let out = go_build(&[]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("落脚格") && !text.contains('{'), "{text}");
    assert!(out.stderr.is_empty());
}
