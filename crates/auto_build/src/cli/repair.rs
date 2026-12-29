use super::*;
use std::path::Path;

const HOUSE: &str = "../../examples/blueprint_house_5x5x5.json";
fn house() -> Structure {
    structure(&Args(vec!["--blueprint".into(), HOUSE.into()])).unwrap()
}
fn plans(s: &Structure, at: Column) -> (Route, Route) {
    (
        Route::Walk(World::new(Cells::new(), s.start(), 0), s.build().unwrap()),
        Route::Walk(
            World::new(s.cells().clone(), at, 5),
            s.demolish(at).unwrap(),
        ),
    )
}
fn prefix(path: &Path, build: &Route, binding: serde_json::Value, n: usize) -> Record {
    let key = |i| (1, i, i, "Unverified".into());
    let plan = build.describe("build").unwrap();
    let mut r = Record::start(
        Record::new_file(path).unwrap(),
        Header {
            binding,
            existing: Cells::new(),
            stock: vec![99],
            build: plan.clone(),
            fly: false,
        },
        key(1),
        vec![0; 96],
    )
    .unwrap();
    let mut count = 99;
    for step in &plan[..n] {
        let cells = step.cells.iter().copied().collect::<Vec<_>>();
        let i = 2 * step.index as u64 + 2;
        r.pending(&cells, false, key(i), &[count]).unwrap();
        count -= cells.len() as u32;
        r.confirm(key(i + 1), vec![count]).unwrap();
    }
    r
}
#[test]
fn repair_bound_origin() {
    let s = house();
    assert_eq!(s.end(), (3, 1));
    let (build, down) = plans(&s, s.end());
    let path = std::env::temp_dir().join(format!("poko-origin-{}.jsonl", std::process::id()));
    let out = path.with_extension("output");
    let bp: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(HOUSE).unwrap()).unwrap();
    let binding = json!({"blueprint":bp,"field":null,"origin":null,"cells":s.cells(),"start":s.start(),"fixed":[],"fly":false,"slot":3,"calibration":Memory::default()});
    let mut r = prefix(&path, &build, binding.clone(), build.len());
    let pic = (0..96u8).collect::<Vec<_>>();
    r.checkpoint(pic.clone(), &[12], false, true).unwrap();
    drop(r);
    let original = std::fs::read(&path).unwrap();
    let check = |cmd: &str, at: Option<Column>, idx: usize| {
        // 空区间只回放真实记录，不开设备；即使 --to-step 绕开 down 也必须检查起点。
        let mut a = Args(
            [
                "--confirm-real-device",
                "--allow-demolish",
                "--blueprint",
                HOUSE,
                "--record",
                path.to_str().unwrap(),
                "--confirm-site-reviewed",
                "--slot",
                "4",
                "--stock",
                "12",
                "--out",
                out.to_str().unwrap(),
                "--port",
                "invalid",
                "--memory",
                "missing",
            ]
            .map(String::from)
            .to_vec(),
        );
        if let Some((x, z)) = at {
            a.0.extend(["--at".into(), format!("{x},{z}")]);
        }
        a.0.extend([
            "--from-step".into(),
            idx.to_string(),
            "--to-step".into(),
            idx.to_string(),
        ]);
        let result = on_site(cmd, &a);
        assert!(!out.exists());
        result
    };
    check("demolish", None, 0).unwrap();
    for c in s.cells().iter().filter(|c| c.y == 4) {
        let pos = (c.x, c.z);
        if s.demolish(pos).is_err() {
            continue;
        }
        let result = check("demolish", Some(pos), 0);
        if pos == s.end() {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().contains("--at"));
        }
    }
    for cmd in ["cycle", "build"] {
        assert!(check(cmd, Some((2, 1)), 0).unwrap_err().contains("--at"));
    }
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let resume = || {
        Record::resume(
            &path,
            &binding,
            false,
            |_| build.describe("build"),
            |_| down.describe("demolish"),
        )
    };
    for pos in [s.end(), (2, 1)] {
        let mut r = resume().unwrap();
        r.relocate(&pic).unwrap();
        let plan = plans(&s, pos).1.describe("demolish").unwrap();
        r.add_remove(plan.clone(), s.cells().clone(), vec![12], true)
            .unwrap();
        for step in &plan[..4] {
            let i = 500 + step.index as u64 * 2;
            r.pending(
                &step.cells.iter().copied().collect::<Vec<_>>(),
                true,
                (1, i, i, "Unverified".into()),
                &[12],
            )
            .unwrap();
            r.confirm((1, i + 1, i + 1, "Unverified".into()), vec![12])
                .unwrap();
        }
        r.checkpoint(pic.clone(), &[12], false, true).unwrap();
        drop(r);
        assert_eq!(check("demolish", Some(s.end()), 4).is_ok(), pos == s.end());
        std::fs::write(&path, &original).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}
