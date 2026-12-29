//! 记住上次的选择：能恢复、不多读、不因为记录或文件有问题而影响启动。

use pokoloom_desktop::asset_pack::AssetPack;
use pokoloom_desktop::recent::{Kind, Pending, Recent};
use pokoloom_desktop::workspace::Workspace;
use std::fs;
use std::path::{Path, PathBuf};

const CATALOG: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../tools/catalog/samples/catalog.sample.json"
);

const PLAN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../examples/blueprint_rotating_furniture.json"
);

struct Fixture {
    base: PathBuf,
}
impl Fixture {
    fn new(name: &str) -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("recent-{name}"));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("我的 素材")).unwrap();
        fs::write(base.join("我的 素材/pack.json"), "{}").unwrap();
        fs::copy(CATALOG, base.join("目录.json")).unwrap();
        fs::copy(PLAN, base.join("我的岛.json")).unwrap();
        Self { base }
    }
    fn data(&self) -> PathBuf {
        self.base.join("data/nested")
    }
    fn catalog(&self) -> PathBuf {
        self.base.join("目录.json")
    }
    fn plan(&self) -> PathBuf {
        self.base.join("我的岛.json")
    }
    fn pack(&self) -> PathBuf {
        self.base.join("我的 素材")
    }
    fn load(&self) -> Recent {
        Recent::load(Some(self.data()))
    }
    fn remember_all(&self) {
        let mut recent = self.load();
        recent.remember_catalog(&self.catalog());
        recent.remember_blueprint(&self.plan());
        recent.remember_pack(Some(&self.pack()));
    }
}

/// 桌面外壳恢复时的完整过程。
fn restore(recent: &mut Recent, workspace: &mut Workspace) -> Option<AssetPack> {
    let loaded = recent.begin().map(Pending::load)?;
    recent.finish(loaded, workspace)
}

fn catalog_of(workspace: &Workspace) -> Option<String> {
    workspace.view().catalog.map(|c| c.file_name)
}
fn plan_of(workspace: &Workspace) -> Option<String> {
    workspace.view().blueprint.map(|b| b.file_name)
}

/// 穷举三项各自是否记过、文件是否还在：在的恢复，不在的说明原因，互不影响。
#[test]
fn restores_what_is_still_there_and_explains_the_rest() {
    for bits in 0..64_u8 {
        let on = |bit: u8| bits & (1 << bit) != 0;
        let (has_catalog, has_plan, has_pack) = (on(0), on(1), on(2));
        let (catalog_gone, plan_gone, pack_gone) = (on(3), on(4), on(5));
        let files = Fixture::new("matrix");
        let mut recent = files.load();
        if has_catalog {
            recent.remember_catalog(&files.catalog());
        }
        if has_plan {
            recent.remember_blueprint(&files.plan());
        }
        if has_pack {
            recent.remember_pack(Some(&files.pack()));
        }
        if catalog_gone {
            fs::remove_file(files.catalog()).unwrap();
        }
        if plan_gone {
            fs::remove_file(files.plan()).unwrap();
        }
        if pack_gone {
            fs::remove_dir_all(files.pack()).unwrap();
        }

        let (mut recent, mut workspace) = (files.load(), Workspace::default());
        let pack = restore(&mut recent, &mut workspace);
        assert_eq!(pack.is_some(), has_pack && !pack_gone, "{bits:06b}");
        let opened = catalog_of(&workspace);
        assert_eq!(opened.is_some(), has_catalog && !catalog_gone, "{bits:06b}");
        let opened = plan_of(&workspace);
        assert_eq!(opened.is_some(), has_plan && !plan_gone, "{bits:06b}");

        let mut expected = Vec::new();
        if has_catalog && catalog_gone {
            expected.push((Kind::Catalog, "目录.json", "file_not_found"));
        }
        if has_plan && plan_gone {
            expected.push((Kind::Blueprint, "我的岛.json", "file_not_found"));
        }
        if has_pack && pack_gone {
            expected.push((Kind::Pack, "我的 素材", "pack_not_readable"));
        }
        let actual: Vec<_> = recent
            .problems()
            .iter()
            .map(|p| {
                let failure = &p.failure;
                (p.kind, failure.file_name.as_str(), failure.code.as_str())
            })
            .collect();
        assert_eq!(actual, expected, "{bits:06b}");
        // 交给界面的内容不带所在位置。
        let shown = serde_json::to_string(recent.problems()).unwrap();
        assert!(!shown.contains("recent-matrix"), "{shown}");
    }
}

#[test]
fn a_missing_folder_is_kept_until_the_user_chooses_again() {
    let files = Fixture::new("unplugged");
    files.remember_all();
    let away = files.base.join("away");
    fs::rename(files.pack(), &away).unwrap();
    let mut recent = files.load();
    assert!(restore(&mut recent, &mut Workspace::default()).is_none());
    assert_eq!(recent.problems().len(), 1);
    // 刷新界面会再问一次：说明还在，但不重复读取。
    assert!(restore(&mut recent, &mut Workspace::default()).is_none());
    assert_eq!(recent.problems().len(), 1);

    fs::rename(&away, files.pack()).unwrap();
    assert!(restore(&mut files.load(), &mut Workspace::default()).is_some());

    recent.remember_pack(None);
    assert!(recent.problems().is_empty());
    let mut workspace = Workspace::default();
    assert!(restore(&mut files.load(), &mut workspace).is_none());
    assert_eq!(catalog_of(&workspace).as_deref(), Some("目录.json"));
}

/// 穷举用户在恢复之前或读取期间选了哪几项、恢复是否成功：自己选的不会被盖住，
/// 也不再提示那一项的问题；没碰过的照常恢复。
#[test]
fn choices_made_meanwhile_win_over_the_restored_content() {
    for bits in 0..16_u8 {
        let on = |bit: u8| bits & (1 << bit) != 0;
        let (early, picks_catalog, drops_pack, gone) = (on(0), on(1), on(2), on(3));
        let files = Fixture::new("order");
        files.remember_all();
        if gone {
            fs::remove_file(files.catalog()).unwrap();
            fs::remove_dir_all(files.pack()).unwrap();
        }
        let other = files.base.join("另一份.json");
        fs::copy(CATALOG, &other).unwrap();
        let (mut recent, mut workspace) = (files.load(), Workspace::default());
        let choose = |recent: &mut Recent, workspace: &mut Workspace| {
            if picks_catalog {
                workspace.open_catalog(&other).unwrap();
                recent.remember_catalog(&other);
            }
            if drops_pack {
                recent.remember_pack(None);
            }
        };
        if early {
            choose(&mut recent, &mut workspace);
        }
        let loaded = recent.begin().unwrap().load();
        if !early {
            choose(&mut recent, &mut workspace);
        }
        let pack = recent.finish(loaded, &mut workspace);

        assert_eq!(pack.is_some(), !drops_pack && !gone, "{bits:04b}");
        let expected = match (picks_catalog, gone) {
            (true, _) => Some("另一份.json"),
            (false, false) => Some("目录.json"),
            (false, true) => None,
        };
        assert_eq!(catalog_of(&workspace).as_deref(), expected, "{bits:04b}");
        let told = |kind| recent.problems().iter().any(|p| p.kind == kind);
        assert_eq!(told(Kind::Catalog), gone && !picks_catalog, "{bits:04b}");
        assert_eq!(told(Kind::Pack), gone && !drops_pack, "{bits:04b}");
    }
}

/// 蓝图在恢复完成之前打开时，不会因为恢复晚到而丢掉。
#[test]
fn a_blueprint_opened_meanwhile_is_kept() {
    for remembered in [false, true] {
        let files = Fixture::new("blueprint");
        files.load().remember_catalog(&files.catalog());
        if remembered {
            files.remember_all();
        }
        let other = files.base.join("另一张.json");
        fs::copy(PLAN, &other).unwrap();
        let (mut recent, mut workspace) = (files.load(), Workspace::default());
        let loaded = recent.begin().unwrap().load();
        workspace.open_blueprint(&other).unwrap();
        recent.remember_blueprint(&other);
        recent.finish(loaded, &mut workspace);
        assert_eq!(plan_of(&workspace).as_deref(), Some("另一张.json"));
        assert_eq!(catalog_of(&workspace).as_deref(), Some("目录.json"));
        // 下次启动看到的是最后打开的那一张。
        let mut workspace = Workspace::default();
        restore(&mut files.load(), &mut workspace);
        assert_eq!(plan_of(&workspace).as_deref(), Some("另一张.json"));
    }
}

/// 恢复期间用户已经换了目录，或开始了新规划：上次的蓝图不能盖掉正在做的内容，也不再提示它的问题。
/// 记着的文件不变，下次启动照常恢复。
#[test]
fn the_last_plan_never_replaces_what_the_user_is_doing() {
    type Meanwhile = fn(&Fixture, &mut Recent, &mut Workspace);
    let busy: [Meanwhile; 2] = [
        |files, recent, workspace| {
            workspace.open_catalog(&files.catalog()).unwrap();
            recent.remember_catalog(&files.catalog());
        },
        |_, recent, workspace| {
            workspace.close_blueprint();
            recent.start_blueprint();
        },
    ];
    for work in busy {
        for (early, gone) in [(true, false), (false, false), (true, true), (false, true)] {
            let files = Fixture::new("busy");
            files.remember_all();
            let away = files.base.join("away.json");
            if gone {
                fs::rename(files.plan(), &away).unwrap();
            }
            let (mut recent, mut workspace) = (files.load(), Workspace::default());
            if early {
                work(&files, &mut recent, &mut workspace);
            }
            let loaded = recent.begin().unwrap().load();
            if !early {
                work(&files, &mut recent, &mut workspace);
            }
            recent.finish(loaded, &mut workspace);
            assert_eq!(plan_of(&workspace), None);
            assert!(recent.problems().is_empty());

            if gone {
                fs::rename(&away, files.plan()).unwrap();
            }
            let mut workspace = Workspace::default();
            restore(&mut files.load(), &mut workspace);
            assert_eq!(plan_of(&workspace).as_deref(), Some("我的岛.json"));
        }
    }
}

/// 旧版本留下的记录里没有蓝图。
#[test]
fn records_from_older_versions_still_work() {
    let files = Fixture::new("older");
    fs::create_dir_all(files.data()).unwrap();
    let old = serde_json::json!({ "catalog": files.catalog(), "asset_pack": files.pack() });
    fs::write(files.data().join("recent.json"), old.to_string()).unwrap();
    let mut workspace = Workspace::default();
    assert!(restore(&mut files.load(), &mut workspace).is_some());
    assert_eq!(catalog_of(&workspace).as_deref(), Some("目录.json"));
    assert_eq!(plan_of(&workspace), None);
}

#[test]
fn damaged_records_do_not_stop_the_start() {
    let files = Fixture::new("damaged");
    fs::create_dir_all(files.data()).unwrap();
    let relative =
        r#"{"catalog":"目录.json","blueprint":"我的岛.json","asset_pack":"../我的 素材"}"#;
    let huge = format!("{relative}{}", " ".repeat(300 * 1024));
    let cases: [&[u8]; 6] = [
        b"",
        b"{",
        b"[1]",
        &[0xff, 0xfe],
        relative.as_bytes(),
        huge.as_bytes(),
    ];
    for bytes in cases {
        fs::write(files.data().join("recent.json"), bytes).unwrap();
        let (mut recent, mut workspace) = (files.load(), Workspace::default());
        assert!(restore(&mut recent, &mut workspace).is_none());
        assert!(recent.problems().is_empty());
        assert!(catalog_of(&workspace).is_none() && plan_of(&workspace).is_none());
    }
    // 之后照常可以记住。
    files.remember_all();
    assert!(restore(&mut files.load(), &mut Workspace::default()).is_some());
}

#[test]
fn a_place_that_cannot_be_written_only_loses_the_record() {
    let files = Fixture::new("readonly");
    fs::write(files.base.join("data"), "占住了文件夹的名字").unwrap();
    files.remember_all();
    let mut workspace = Workspace::default();
    assert!(restore(&mut files.load(), &mut workspace).is_none());
    assert!(restore(&mut Recent::load(None), &mut Workspace::default()).is_none());
}
