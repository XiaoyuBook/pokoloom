//! 反例都在设备预检前拒绝，不传真实端口。
use std::process::Command;
fn reject(args: &[&str], why: &str) {
    let o = Command::new(env!("CARGO_BIN_EXE_pokoloom-build"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains(why), "{err}");
}
#[test]
fn no_bypass() {
    reject(&["cycle"], "--confirm-real-device");
    reject(&["cycle", "--confirm-real-device"], "--allow-demolish");
    reject(&["build", "--port", "--confirm-real-device"], "缺值");
    for n in ["0", "11"] {
        reject(&["probe", "--slot", n], "--slot");
    }
    for cmd in ["cycle", "fly-cycle"] {
        let base = [
            cmd,
            "--confirm-real-device",
            "--allow-demolish",
            "--blueprint",
            "../../examples/blueprint_house_5x5x5.json",
            "--stock",
            "99,50",
            "--slot",
            "3",
            "--port",
            "invalid",
            "--out",
            "captures/test",
            "--memory",
            "missing",
            "--land",
        ];
        reject(&[&base[..], &["--to-step", "999999"]].concat(), "--to-step");
        reject(
            &[&base[..], &["--from-step", "2", "--to-step", "1"]].concat(),
            "--from-step",
        );
    }
}

#[test]
fn have_never_grants_ownership() {
    let path = std::env::temp_dir().join(format!("poko-have-{}.json", std::process::id()));
    let file = path.to_str().unwrap();
    let c = serde_json::json!({"x":0,"y":0,"z":0});
    let other = serde_json::json!({"x":99,"y":0,"z":0});
    let mut many = vec![];
    for x in 0..90 {
        many.push(serde_json::json!({"x":x,"y":0,"z":0}));
    }
    let base = [
        "fly-demolish",
        "--confirm-real-device",
        "--allow-demolish",
        "--blueprint",
        "../../examples/blueprint_house_5x5x5.json",
        "--have",
        file,
    ];
    for (cells, reason) in [
        (vec![], "为空"),
        (vec![other], "越出"),
        (many, "越出"),
        (vec![c.clone(), c.clone()], "重复"),
        (vec![c], "--record"),
    ] {
        let f = std::fs::File::create_new(&path).unwrap();
        serde_json::to_writer(f, &cells).unwrap();
        reject(&base, reason);
        std::fs::remove_file(&path).unwrap();
    }
}

/// 控制板前缀写错，要在读标定、建记录目录和开任何设备之前拒绝。
#[test]
fn unknown_board_is_rejected_before_anything_is_created() {
    let out = std::env::temp_dir().join(format!("poko-board-{}", std::process::id()));
    let dir = out.to_str().unwrap();
    for port in ["other:x", "EasyCon:x", "easycon:"] {
        reject(
            &[
                "build",
                "--confirm-real-device",
                "--blueprint",
                "../../examples/blueprint_house_5x5x5.json",
                "--stock",
                "99,50",
                "--slot",
                "3",
                "--port",
                port,
                "--out",
                dir,
                "--memory",
                "missing",
            ],
            "控制板",
        );
        assert!(!out.exists());
    }
}
