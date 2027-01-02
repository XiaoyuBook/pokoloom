//! 弹框、关闭握手、门禁、重新载入和退出的先后顺序。窗口和对话框是假的，手柄走真实链路，见 `rig`。

mod rig;

use input_port::policy::PlaceTap;
use input_port::port::Error as PortError;
use input_port::sim::{Injection, SimLink};
use pokoloom_desktop::capture::{self, Capture};
use pokoloom_desktop::gamepad::{
    DeviceKind, EndCause, Mode, Phase, Refused, Release, ReleaseReport, Unreleased,
};
use pokoloom_desktop::pad::Grab;
use pokoloom_desktop::shell::{Closing, Dialogs, Shell, Warning, close_warnings};
use rig::*;
use serde_json::Value;
use std::collections::BTreeSet;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io, thread};
use video_hub::synthetic::{Fault, SyntheticSource};
use video_hub::{CaptureCancellation, CaptureSource, RawFrame, VideoError};

on_each_board! {
    every_dialog_waits_for_a_confirmed_release
    closing_warns_exactly_when_a_release_is_unconfirmed
    closing_while_connecting_asks_at_once
    closing_hands_the_keyboard_and_mouse_back_before_asking
    closing_releases_the_capture_device_after_the_buttons
    leaving_without_a_window_releases_first
    the_stop_and_disconnect_buttons_are_not_swapped
    closing_while_capture_releases_blocks_reopen_and_recovers_on_failed_destroy
    aborted_close_warning_uses_non_exit_button_dedups_and_reopens_close_guard
    automation_cannot_start_while_modal_dialog_holds_block
    closing_during_manual_release_all_keeps_manual_connection_on_return
    a_stuck_restore_never_delays_a_stop_or_closing
}

const CATALOG: &str = "tools/catalog/samples/catalog.sample.json";
const BLUEPRINT: &str = "examples/blueprint_m1_ground_10x10.json";

/// 只提供彩条的采集后端，不接触本机设备。
struct Bars;
impl capture::Backend for Bars {
    fn list(&self) -> Vec<capture::Listing> {
        vec![capture::Listing {
            kind: capture::SourceKind::TestPattern,
            found: Ok(vec![(String::new(), capture::Target::TestPattern)]),
        }]
    }
    fn open(&self, _: &capture::Target) -> Result<Box<dyn CaptureSource>, VideoError> {
        SyntheticSource::color_bars("test", 1, 320, 180, 60, Fault::None).map(|s| Box::new(s) as _)
    }
}
fn bars() -> Capture {
    Capture::new(Bars, |_| {})
}
fn shell_with<B: Board>(rig: &Rig<B>, capture: &Capture) -> Shell {
    Shell::new(rig.gamepad.clone(), rig.pad.clone(), capture.clone())
}
fn shell_with_timeout<B: Board>(rig: &Rig<B>, capture: &Capture, timeout: Duration) -> Shell {
    Shell::with_close_check_timeout(
        rig.gamepad.clone(),
        rig.pad.clone(),
        capture.clone(),
        timeout,
    )
}
/// 可阻塞释放的模拟采集后端，用来在「手柄已停止、采集尚未释放」窗口内注入并发操作。
struct SlowReleaseSource {
    inner: SyntheticSource,
    hold_release: Arc<AtomicBool>,
    releasing: Arc<AtomicBool>,
}
impl CaptureSource for SlowReleaseSource {
    fn cancellation(&self) -> Option<CaptureCancellation> {
        self.inner.cancellation()
    }
    fn next_frame(&mut self, timeout_ms: u64) -> Result<Arc<RawFrame>, VideoError> {
        self.inner.next_frame(timeout_ms)
    }
    fn stop(&mut self, timeout_ms: u64) -> Result<(), VideoError> {
        self.releasing.store(true, Ordering::SeqCst);
        while self.hold_release.load(Ordering::SeqCst) {
            thread::sleep(ms(2));
        }
        self.inner.stop(timeout_ms)
    }
}
#[derive(Clone, Default)]
struct SlowReleaseBackend {
    opens: Arc<AtomicUsize>,
    hold_release: Arc<AtomicBool>,
    releasing: Arc<AtomicBool>,
}
impl capture::Backend for SlowReleaseBackend {
    fn list(&self) -> Vec<capture::Listing> {
        vec![capture::Listing {
            kind: capture::SourceKind::TestPattern,
            found: Ok(vec![(String::new(), capture::Target::TestPattern)]),
        }]
    }
    fn open(&self, _: &capture::Target) -> Result<Box<dyn CaptureSource>, VideoError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let inner = SyntheticSource::color_bars("test", 1, 320, 180, 60, Fault::None)?;
        Ok(Box::new(SlowReleaseSource {
            inner,
            hold_release: self.hold_release.clone(),
            releasing: self.releasing.clone(),
        }))
    }
}

/// 正在采集画面。
fn watching() -> Capture {
    let capture = bars();
    let source = capture.sources()[0].items[0].id;
    capture.start(source).unwrap();
    let start = Instant::now();
    while capture.state().phase != capture::Phase::Live {
        assert!(start.elapsed() < ms(5000));
        thread::sleep(ms(1));
    }
    capture
}

/// 连上设备，按住两个键。
fn holding<B: Board>(rig: &Rig<B>) {
    let epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(epoch, &["a", "zl"]), Ok(()));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a", "zl"]);
}
fn wait<B: Board>(rig: &Rig<B>, what: &str, holds: impl Fn() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < PATIENCE, "没有等到：{what}");
        rig.step();
    }
}

/// 弹出时核对输入已经松开，然后替用户选好。
struct FakeDialogs<'a, B> {
    rig: &'a Rig<B>,
    picked: Option<PathBuf>,
    shown: AtomicBool,
}
impl<'a, B: Board> FakeDialogs<'a, B> {
    fn new(rig: &'a Rig<B>, picked: Option<PathBuf>) -> Self {
        Self {
            rig,
            picked,
            shown: AtomicBool::new(false),
        }
    }
    fn show(&self) -> Result<Option<PathBuf>, String> {
        self.shown.store(true, Ordering::SeqCst);
        let view = self.rig.gamepad.state();
        assert!(view.operating, "弹出期间不接受输入");
        if view.connection == Phase::Connected {
            assert!(self.rig.link().is_centered(), "弹出之前开发板已归中");
        }
        Ok(self.picked.clone())
    }
}
impl<B: Board> Dialogs for FakeDialogs<'_, B> {
    fn pick_json(&self, _: &str) -> Result<Option<PathBuf>, String> {
        self.show()
    }
    fn save_json(&self, _: &str, _: &str) -> Result<Option<PathBuf>, String> {
        self.show()
    }
    fn pick_folder(&self, _: &str) -> Result<Option<PathBuf>, String> {
        self.show()
    }
}

/// 每一种对话框都先松键再弹出，没能确认松键就不弹出。
fn every_dialog_waits_for_a_confirmed_release<B: Board>() {
    type Show<B> = fn(&Shell, &FakeDialogs<B>) -> Result<Value, String>;
    let text = fs::read_to_string(repo(BLUEPRINT)).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cases: [(Show<B>, PathBuf, &str); 7] = [
        (
            |shell, d| shell.open_building(d).map(json),
            repo("examples/blueprint_house_5x5x5.json"),
            "picked",
        ),
        (
            |shell, d| {
                let placed =
                    fs::read_to_string(repo("examples/placement_house_on_test_site.json")).unwrap();
                shell.save_placement(d, &placed).map(json)
            },
            folder.path().join("placement.json"),
            "saved",
        ),
        (
            |shell, d| shell.add_island_scan(d).map(json),
            repo("crates/island_map/tests/data/base.json"),
            "failed",
        ),
        (
            |shell, d| shell.open_catalog(d).map(json),
            repo(CATALOG),
            "opened",
        ),
        (
            |shell, d| shell.open_blueprint(d).map(json),
            repo(BLUEPRINT),
            "opened",
        ),
        (
            |shell, d| {
                let text = fs::read_to_string(repo(BLUEPRINT)).unwrap();
                shell.save_blueprint(d, &text).map(json)
            },
            folder.path().join("saved.json"),
            "saved",
        ),
        (
            |shell, d| shell.open_asset_pack(d).map(json),
            folder.path().to_owned(),
            "",
        ),
    ];
    let check = |(show, path, done): (Show<B>, PathBuf, &str)| {
        let rig = Rig::<B>::new();
        let shell = shell_with(&rig, &bars());
        let cancelled = FakeDialogs::new(&rig, None);
        let opened = FakeDialogs::new(&rig, Some(path));
        shell.workspace().open_catalog(&repo(CATALOG)).unwrap();
        shell.workspace().open_blueprint(&repo(BLUEPRINT)).unwrap();

        // 没有连接时照常使用。
        let result = show(&shell, &cancelled).unwrap();
        assert!(result.is_null() || result["status"] == "cancelled");
        for dialogs in [&cancelled, &opened] {
            holding(&rig);
            dialogs.shown.store(false, Ordering::SeqCst);
            let result = rig.during(|| show(&shell, dialogs)).unwrap();
            assert!(dialogs.shown.load(Ordering::SeqCst));
            if dialogs.picked.is_some() && !done.is_empty() {
                assert_eq!(result["status"], done);
            }
            let view = rig.gamepad.state();
            assert!(!view.operating, "关掉之后可以继续操作");
            assert_eq!(view.connection, Phase::Connected);
            rig.end(EndCause::Disconnect);
        }
        holding(&rig);
        opened.shown.store(false, Ordering::SeqCst);
        let result = rig.while_stuck(|| show(&shell, &opened));
        assert!(!opened.shown.load(Ordering::SeqCst), "没有松键就弹出了");
        let code = match &result {
            Ok(value) => value["failure"]["code"].as_str().unwrap(),
            Err(code) => code,
        };
        assert_eq!(code, "input_not_released");
    };
    thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| check(case));
        }
    });
    assert_eq!(
        fs::read_to_string(folder.path().join("saved.json")).unwrap(),
        text
    );
    assert_eq!(
        fs::read_to_string(folder.path().join("placement.json")).unwrap(),
        fs::read_to_string(repo("examples/placement_house_on_test_site.json")).unwrap()
    );
}
fn json(outcome: impl serde::Serialize) -> Value {
    serde_json::to_value(outcome).unwrap()
}

/// P0/A1：自动施工占用端口期间，任何系统文件框都必须以 `device_occupied` 拒绝弹出。
#[test]
fn automation_occupation_blocks_all_system_dialogs() {
    let rig = Rig::<SimLink>::with_automation();
    let shell = shell_with(&rig, &bars());
    shell.workspace().open_catalog(&repo(CATALOG)).unwrap();
    shell.workspace().open_blueprint(&repo(BLUEPRINT)).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let text = fs::read_to_string(repo(BLUEPRINT)).unwrap();
    let _page = rig.connect(Mode::Pointer);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();

    let dialogs = FakeDialogs::new(&rig, Some(folder.path().join("saved.json")));
    let catalog = json(shell.open_catalog(&dialogs).unwrap());
    assert_eq!(catalog["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let opened = json(shell.open_blueprint(&dialogs).unwrap());
    assert_eq!(opened["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let saved = json(shell.save_blueprint(&dialogs, &text).unwrap());
    assert_eq!(saved["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let pack = shell.open_asset_pack(&dialogs);
    assert_eq!(pack, Err("device_occupied".into()));
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let building = json(shell.open_building(&dialogs).unwrap());
    assert_eq!(building["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let placed = fs::read_to_string(repo("examples/placement_house_on_test_site.json")).unwrap();
    let saved = json(shell.save_placement(&dialogs, &placed).unwrap());
    assert_eq!(saved["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));
    assert!(!folder.path().join("saved.json").exists());
}

/// 换了素材包之后，旧编号读不到新文件夹。
#[test]
fn an_old_pack_id_never_reaches_the_new_folder() {
    let rig = Rig::<SimLink>::new();
    let shell = shell_with(&rig, &bars());
    let folder = tempfile::tempdir().unwrap();
    let dialogs = FakeDialogs::new(&rig, Some(folder.path().to_owned()));
    let first = shell.open_asset_pack(&dialogs).unwrap().unwrap();
    assert!(shell.asset_pack(first).is_some());
    shell.keep_asset_pack(first).unwrap();
    let second = shell.open_asset_pack(&dialogs).unwrap().unwrap();
    shell.keep_asset_pack(second).unwrap();
    assert!(shell.asset_pack(first).is_none());
    assert!(shell.asset_pack(second).is_some());
    let missing = FakeDialogs::new(&rig, Some(folder.path().join("missing")));
    let refused = shell.open_asset_pack(&missing);
    assert_eq!(refused, Err("pack_not_readable".into()));
    assert!(shell.asset_pack(second).is_some(), "没选成时原来的还在用");
}

/// 本机的一套素材：目录、两个素材包，以及记录所在的文件夹。
struct Files(tempfile::TempDir);
impl Files {
    fn new() -> Self {
        let files = Self(tempfile::tempdir().unwrap());
        for name in ["甲", "乙", "没有清单"] {
            fs::create_dir(files.at(name)).unwrap();
        }
        fs::write(files.at("甲/pack.json"), "甲").unwrap();
        fs::write(files.at("乙/pack.json"), "乙").unwrap();
        for name in ["目录.json", "另一份.json"] {
            fs::copy(repo(CATALOG), files.at(name)).unwrap();
        }
        files
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }
    /// 重新启动软件。
    fn start<B: Board>(&self, rig: &Rig<B>) -> Shell {
        let shell = shell_with(rig, &bars());
        shell.remember_in(Some(self.at("data")));
        shell
    }
}
/// 每次都选同一个位置。没有连接设备时使用。
struct Picks(PathBuf);
impl Dialogs for Picks {
    fn pick_json(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.0.clone()))
    }
    fn save_json(&self, _: &str, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn pick_folder(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.0.clone()))
    }
}
fn offer(shell: &Shell, folder: PathBuf) -> u32 {
    shell.open_asset_pack(&Picks(folder)).unwrap().unwrap()
}
fn manifest(shell: &Shell, id: u32) -> Result<Vec<u8>, &'static str> {
    shell.asset_pack(id).ok_or("gone")?.read("pack.json")
}
fn catalog(shell: &Shell) -> Option<String> {
    shell.workspace().view().catalog.map(|c| c.file_name)
}

/// 界面没有认可的文件夹不会换掉原来的，也不会被记住；认可的才会。
#[test]
fn a_pack_is_replaced_and_remembered_only_after_it_is_kept() {
    let (rig, files) = (Rig::<SimLink>::new(), Files::new());
    let shell = files.start(&rig);
    assert_eq!(shell.restore_recent().pack, None);
    let first = offer(&shell, files.at("甲"));
    assert_eq!(shell.restore_recent().pack, None, "核对之前还没有换上");
    shell.keep_asset_pack(first).unwrap();

    // 没有清单，或清单不被界面认可：都不会调用 keep。
    let bare = offer(&shell, files.at("没有清单"));
    assert_eq!(manifest(&shell, bare), Err("file_not_found"));
    let invalid = offer(&shell, files.at("乙"));
    assert_eq!(manifest(&shell, invalid).unwrap(), "乙".as_bytes());
    assert_eq!(shell.restore_recent().pack, Some(first));
    assert_eq!(manifest(&shell, first).unwrap(), "甲".as_bytes());
    assert_eq!(shell.keep_asset_pack(bare), Err("pack_not_readable"));

    let restarted = files.start(&rig);
    let pack = restarted.restore_recent().pack.unwrap();
    assert_eq!(manifest(&restarted, pack).unwrap(), "甲".as_bytes());
}

/// 保存到选好的位置。没有连接设备时使用。
struct Saves(PathBuf);
impl Dialogs for Saves {
    fn pick_json(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn save_json(&self, _: &str, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.0.clone()))
    }
    fn pick_folder(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
}
fn plan(shell: &Shell) -> Option<String> {
    shell.workspace().view().blueprint.map(|b| b.file_name)
}

/// 打开软件，看到的就是上次的岛：最后打开或保存的那张蓝图，连同它的目录。
#[test]
fn the_last_catalog_and_plan_come_back_after_a_restart() {
    let (rig, files) = (Rig::<SimLink>::new(), Files::new());
    let shell = files.start(&rig);
    let opened = shell.open_catalog(&Picks(files.at("目录.json"))).unwrap();
    assert_eq!(json(opened)["status"], "opened");
    // 打不开的不会取代记住的那一份。
    let failed = shell.open_catalog(&Picks(repo(BLUEPRINT))).unwrap();
    assert_eq!(json(failed)["status"], "failed");
    let restored = files.start(&rig).restore_recent();
    assert!(restored.catalog && !restored.blueprint && restored.problems.is_empty());

    fs::copy(repo(BLUEPRINT), files.at("我的岛.json")).unwrap();
    shell
        .open_blueprint(&Picks(files.at("我的岛.json")))
        .unwrap();
    let failed = shell.open_blueprint(&Picks(files.at("没有.json"))).unwrap();
    assert_eq!(json(failed)["status"], "failed");
    let last = |expected: &str| {
        let restarted = files.start(&rig);
        let restored = restarted.restore_recent();
        assert!(restored.catalog && restored.blueprint);
        assert!(restored.problems.is_empty());
        assert_eq!(catalog(&restarted).as_deref(), Some("目录.json"));
        assert_eq!(plan(&restarted).as_deref(), Some(expected));
    };
    last("我的岛.json");

    let text = fs::read_to_string(files.at("我的岛.json")).unwrap();
    let cancelled = shell.save_blueprint(&Picks(files.at("没存")), &text);
    assert_eq!(json(cancelled.unwrap())["status"], "cancelled");
    last("我的岛.json");
    let saved = shell.save_blueprint(&Saves(files.at("新家.json")), &text);
    assert_eq!(json(saved.unwrap())["status"], "saved");
    last("新家.json");

    // 新建的还没有文件，没保存就退出时，下次仍回到上次保存的岛。
    let snapshot = shell.close_blueprint();
    assert!(snapshot.workspace.blueprint.is_none());
    last("新家.json");
}

/// 停用后旧编号都读不到，之后的编号也不会与它们相同；下次启动不再读取。
#[test]
fn closing_a_pack_forgets_it_and_never_reuses_its_id() {
    let (rig, files) = (Rig::<SimLink>::new(), Files::new());
    let shell = files.start(&rig);
    let used = offer(&shell, files.at("甲"));
    shell.keep_asset_pack(used).unwrap();
    let offered = offer(&shell, files.at("乙"));
    shell.close_asset_pack();
    for id in [used, offered] {
        assert!(shell.asset_pack(id).is_none());
        assert!(shell.keep_asset_pack(id).is_err());
    }
    assert_eq!(shell.restore_recent().pack, None);
    assert_eq!(files.start(&rig).restore_recent().pack, None);
    let next = offer(&shell, files.at("甲"));
    assert!(next > used.max(offered));
}

/// 互相等死时按失败报告，不让整个测试一直卡住。
fn or_deadlocked(work: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        work();
        let _ = done.send(());
    });
    match finished.recv_timeout(ms(60_000)) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("互相等死"),
        _ => worker.join().unwrap_or_else(|e| resume_unwind(e)),
    }
}

/// 恢复读到一半时，用户打开目录、换包或停用：读完之后仍以用户选的为准。
#[test]
fn choices_made_during_a_slow_restore_win() {
    or_deadlocked(choose_during_a_slow_restore);
}
fn choose_during_a_slow_restore() {
    let rig = Rig::<SimLink>::new();
    for (opens, pack) in [
        (false, None),
        (true, None),
        (false, Some(true)),
        (true, Some(true)),
        (true, Some(false)),
    ] {
        let files = Files::new();
        let before = files.start(&rig);
        before.open_catalog(&Picks(files.at("目录.json"))).unwrap();
        before
            .keep_asset_pack(offer(&before, files.at("甲")))
            .unwrap();

        let shell = files.start(&rig);
        let mut chosen = None;
        let restored = shell.restore_with(|pending| {
            let loaded = pending.load();
            if opens {
                shell.open_catalog(&Picks(files.at("另一份.json"))).unwrap();
            }
            match pack {
                Some(true) => {
                    let id = offer(&shell, files.at("乙"));
                    shell.keep_asset_pack(id).unwrap();
                    chosen = Some(id);
                }
                Some(false) => shell.close_asset_pack(),
                None => {}
            }
            loaded
        });
        let expected = if opens {
            "另一份.json"
        } else {
            "目录.json"
        };
        assert_eq!(catalog(&shell).as_deref(), Some(expected));
        match pack {
            Some(true) => {
                assert_eq!(restored.pack, chosen);
                let now = manifest(&shell, chosen.unwrap()).unwrap();
                assert_eq!(now, "乙".as_bytes());
            }
            Some(false) => assert_eq!(restored.pack, None),
            None => {
                let now = manifest(&shell, restored.pack.unwrap()).unwrap();
                assert_eq!(now, "甲".as_bytes());
            }
        }
    }
}

/// 全部文件操作同时反复进行也不会互相等死。取锁顺序不一致时，这里会等不到结果。
#[test]
fn file_operations_never_deadlock() {
    let (rig, files) = (Rig::<SimLink>::new(), Files::new());
    let shell = files.start(&rig);
    type Work = fn(&Shell, &Files);
    let works: [Work; 7] = [
        |shell, files| drop(shell.open_catalog(&Picks(files.at("目录.json")))),
        |shell, _| drop(shell.open_blueprint(&Picks(repo(BLUEPRINT)))),
        |shell, _| drop(shell.close_blueprint()),
        |shell, files| {
            if let Ok(Some(id)) = shell.open_asset_pack(&Picks(files.at("甲"))) {
                let _ = shell.keep_asset_pack(id);
            }
        },
        |shell, _| shell.close_asset_pack(),
        |shell, _| drop(shell.restore_recent()),
        |shell, _| drop(shell.asset_pack(1)),
    ];
    or_deadlocked(move || {
        thread::scope(|scope| {
            for work in works {
                let (shell, files) = (&shell, &files);
                scope.spawn(move || (0..150).for_each(|_| work(shell, files)));
            }
        });
    });
}

/// 读到一半时界面刷新：第二次询问等到这一次读完，得到同样的结果，不会误报没有内容。
#[test]
fn asking_again_during_a_restore_waits_for_its_result() {
    or_deadlocked(|| {
        let (rig, files) = (Rig::<SimLink>::new(), Files::new());
        let before = files.start(&rig);
        let used = offer(&before, files.at("甲"));
        before.keep_asset_pack(used).unwrap();

        let shell = files.start(&rig);
        let (done, again) = mpsc::channel();
        thread::scope(|scope| {
            let first = shell.restore_with(|pending| {
                scope.spawn(|| done.send(shell.restore_recent()).unwrap());
                let early = again.recv_timeout(ms(300));
                assert!(early.is_err(), "还没读完就有了结果");
                pending.load()
            });
            assert!(first.pack.is_some());
            assert_eq!(again.recv().unwrap(), first);
        });
    });
}

/// 上次的位置一直没有响应时，急停、松键、弹框、手动选择和关窗都照常完成。
fn a_stuck_restore_never_delays_a_stop_or_closing<B: Board>() {
    or_deadlocked(stop_and_close_during_a_stuck_restore::<B>);
}
fn stop_and_close_during_a_stuck_restore<B: Board>() {
    let (rig, files) = (Rig::<B>::new(), Files::new());
    let shell = Arc::new(files.start(&rig));
    let (reached, stuck) = mpsc::channel();
    let (release, blocked) = mpsc::channel::<()>();
    let restoring = {
        let shell = shell.clone();
        thread::spawn(move || {
            shell.restore_with(|pending| {
                reached.send(()).unwrap();
                blocked.recv().unwrap();
                pending.load()
            })
        })
    };
    stuck.recv_timeout(PATIENCE).unwrap();

    holding(&rig);
    let dialogs = FakeDialogs::new(&rig, Some(files.at("目录.json")));
    let opened = rig.during(|| shell.open_catalog(&dialogs)).unwrap();
    assert_eq!(json(opened)["status"], "opened");
    let dialogs = FakeDialogs::new(&rig, Some(files.at("甲")));
    let id = rig.during(|| shell.open_asset_pack(&dialogs)).unwrap();
    shell.keep_asset_pack(id.unwrap()).unwrap();
    rig.end(EndCause::Disconnect);

    holding(&rig);
    assert_eq!(rig.end(EndCause::EmergencyStop), Some(B::BEST));
    // 固件处理完松键，要到下一次上报才看得见。
    rig.advance(LAG);
    assert!(rig.is_neutral());

    // 重新连上，按着键直接关窗。
    holding(&rig);
    shell.page_started();
    rig.advance(LAG);
    assert!(rig.is_neutral());
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("不保存并退出"));
    let start = Instant::now();
    shell.close_requested(window.clone());
    assert!(start.elapsed() < ms(500), "关闭请求不能卡住窗口");
    wait(&rig, "关闭", || window.seen("destroy"));
    assert!(!restoring.is_finished(), "恢复仍然卡着");

    release.send(()).unwrap();
    assert_eq!(restoring.join().unwrap().pack, id);
}

type AskObserver = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct FakeWindow {
    log: Arc<Mutex<Vec<&'static str>>>,
    descriptions: Arc<Mutex<Vec<String>>>,
    tokens: Arc<Mutex<Vec<u64>>>,
    answer: Option<&'static str>,
    /// 询问提示停在屏幕上，供测试在 `Asking` 期间注入并发操作。
    hold_ask: Arc<AtomicBool>,
    /// 依次弹出的提醒的标题。
    warned: Arc<Mutex<Vec<&'static str>>>,
    /// 依次弹出的提醒按钮文字。
    warn_buttons: Arc<Mutex<Vec<&'static str>>>,
    /// 依次弹出的提醒正文。
    warn_texts: Arc<Mutex<Vec<String>>>,
    /// 断电提醒停在屏幕上，等用户回答。
    unanswered: Arc<AtomicBool>,
    closes: Arc<AtomicBool>,
    /// 弹出询问框瞬间触发的观测回调。
    on_ask: Option<AskObserver>,
    /// 可选：收到 `pokoloom://close-check` 时自动回调 `confirm_close_state`。
    auto_confirm: Option<(Arc<Shell>, u64, u64, bool)>,
}
impl FakeWindow {
    fn new(answer: Option<&'static str>) -> Self {
        Self {
            log: Arc::default(),
            descriptions: Arc::default(),
            tokens: Arc::default(),
            answer,
            hold_ask: Arc::default(),
            warned: Arc::default(),
            warn_buttons: Arc::default(),
            warn_texts: Arc::default(),
            unanswered: Arc::default(),
            closes: Arc::new(AtomicBool::new(true)),
            on_ask: None,
            auto_confirm: None,
        }
    }
    fn responding(
        shell: &Arc<Shell>,
        epoch: u64,
        revision: u64,
        unsaved: bool,
        answer: Option<&'static str>,
    ) -> Self {
        let mut win = Self::new(answer);
        win.auto_confirm = Some((shell.clone(), epoch, revision, unsaved));
        win
    }
    fn seen(&self, what: &str) -> bool {
        self.log.lock().unwrap().contains(&what)
    }
    fn push(&self, what: &'static str) {
        self.log.lock().unwrap().push(what);
    }
}
impl Closing for FakeWindow {
    fn emit_close_check(&self, token: u64) {
        self.tokens.lock().unwrap().push(token);
        if let Some((shell, epoch, revision, unsaved)) = &self.auto_confirm {
            shell.confirm_close_state(token, *epoch, *revision, *unsaved);
        }
    }
    fn ask_discard(&self, description: &str) -> Option<String> {
        if let Some(observer) = &self.on_ask {
            observer();
        }
        self.descriptions
            .lock()
            .unwrap()
            .push(description.to_owned());
        self.push("ask");
        while self.hold_ask.load(Ordering::SeqCst) {
            thread::sleep(ms(1));
        }
        self.answer.map(str::to_owned)
    }
    fn warn_not_released(&self, warning: &Warning) {
        self.warned.lock().unwrap().push(warning.title);
        self.warn_buttons.lock().unwrap().push(warning.button);
        self.warn_texts.lock().unwrap().push(warning.text.clone());
        self.push("warn");
        while self.unanswered.load(Ordering::SeqCst) {
            thread::sleep(ms(1));
        }
    }
    fn destroy(&self) -> bool {
        self.push("destroy");
        self.closes.load(Ordering::SeqCst)
    }
}

/// 按键可能还按着时，文案必须说明是哪一台、让人断电，断线后不会自己松键的设备说得更重。
/// 只有固件回报过松键才不提醒，任何说法都不能是「已确认松开」。多台时最要紧的在前。
#[test]
fn close_warnings_name_the_device_and_never_claim_a_release() {
    let left = |port: &str, device, result, holds_on_link_loss| Unreleased {
        port: port.into(),
        report: ReleaseReport {
            generation: 1,
            device,
            cause: EndCause::Disconnect,
            result,
            holds_on_link_loss,
        },
    };
    use DeviceKind::{Easycon, Twinjoy};
    let warnings = close_warnings(vec![
        left("COM1", Twinjoy, Release::FirmwareProcessed, false),
        left("COM2", Twinjoy, Release::HostWritten, false),
        left("COM3", Easycon, Release::HostWritten, true),
        left("COM4", Twinjoy, Release::Unconfirmed, false),
        left("COM5", Easycon, Release::Unconfirmed, true),
    ]);
    let named: Vec<_> = warnings
        .iter()
        .map(|warning| warning.text.split_once('：').unwrap().0)
        .collect();
    assert_eq!(
        named,
        [
            "COM5 上的伊机控开发板",
            "COM4 上的 TwinJoy",
            "COM3 上的伊机控开发板",
            "COM2 上的 TwinJoy"
        ]
    );
    for (warning, holds) in warnings.iter().zip([true, false, true, false]) {
        let Warning {
            title,
            text,
            button,
        } = warning;
        let all = format!("{title}{text}{button}");
        assert!(!all.contains("已确认"), "{all}");
        assert!(all.contains("电"), "{all}");
        assert_eq!(all.contains("不会自己松键"), holds, "{all}");
    }
    assert_eq!(warnings[0].title, "按键很可能还按着");
    assert!(warnings[0].text.contains("立即拔掉"));
}

/// 有开发板没有回报过松键、之后也没有重新连上过，关窗前必定提醒；
/// 不论有没有未保存的改动、先前是否点过「返回」、重复点了几次关闭。其他情况不提醒。
fn closing_warns_exactly_when_a_release_is_unconfirmed<B: Board>() {
    type Scene<B> = (&'static str, fn(&Rig<B>), bool);
    fn unplug<B: Board>(rig: &Rig<B>) {
        holding(rig);
        rig.link().unplug();
        rig.until("断线", |view| view.connection == Phase::Disconnected);
    }
    let scenes: [Scene<B>; 12] = [
        ("从没连接过", |_| {}, false),
        (
            "从没打开过端口就急停",
            |rig| {
                *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
                rig.gamepad
                    .connect(B::KIND, "COM3".into(), Mode::Gamepad)
                    .unwrap();
                rig.end(EndCause::EmergencyStop);
            },
            false,
        ),
        (
            "断线后改连模拟设备",
            |rig| {
                unplug(rig);
                rig.connect_to(B::SIMULATED, "", Mode::Gamepad);
            },
            true,
        ),
        (
            "断线后改连别的端口",
            |rig| {
                unplug(rig);
                rig.connect_to(B::KIND, "COM12", Mode::Gamepad);
            },
            true,
        ),
        ("正按着键", holding, false),
        (
            "写入卡住",
            |rig| {
                holding(rig);
                rig.link().block(ms(60_000));
            },
            true,
        ),
        ("已经断线", unplug, true),
        (
            "急停没有确认",
            |rig| {
                holding(rig);
                rig.stop_unanswered();
                rig.until("停用", |view| view.connection == Phase::Stopped);
            },
            true,
        ),
        (
            "急停已确认",
            |rig| {
                holding(rig);
                let result = rig.end(EndCause::EmergencyStop);
                assert_eq!(result, Some(B::BEST));
            },
            false,
        ),
        (
            "断线后没能重新连上",
            |rig| {
                unplug(rig);
                *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
                rig.gamepad
                    .connect(B::KIND, "COM3".into(), Mode::Gamepad)
                    .unwrap();
                rig.until("失败", |view| view.connection == Phase::Disconnected);
            },
            true,
        ),
        (
            "断线后又连上了",
            |rig| {
                unplug(rig);
                holding(rig);
            },
            false,
        ),
        (
            "断线后正在重新连接",
            |rig| {
                unplug(rig);
                rig.bench.hold.store(true, Ordering::SeqCst);
                rig.gamepad
                    .connect(B::KIND, "COM3".into(), Mode::Gamepad)
                    .unwrap();
            },
            true,
        ),
    ];
    for (name, arrange, unconfirmed) in scenes {
        // 伊机控的固件从不回报，连接过就都要提醒，只是轻重不同。
        let title = match (name, unconfirmed, B::HOLDS) {
            ("从没连接过" | "从没打开过端口就急停", ..) | (_, false, false) => None,
            // 伊机控会接着写归中，这次写得出去。
            ("写入卡住", _, true) => Some("请看一眼游戏画面"),
            (_, true, false) => Some("无法确认是否松键"),
            (_, false, true) => Some("请看一眼游戏画面"),
            (_, true, true) => Some("按键很可能还按着"),
        };
        let warns = title.is_some();
        for (unsaved, go_back) in [(false, false), (true, false), (true, true)] {
            let rig = Rig::<B>::new();
            let shell = Arc::new(shell_with(&rig, &bars()));
            arrange(&rig);
            let epoch = shell.begin_close_session();
            shell.set_unsaved(epoch, 1, unsaved);
            if go_back {
                let window = FakeWindow::responding(&shell, epoch, 2, unsaved, Some("返回"));
                shell.close_requested(window.clone());
                wait(&rig, "提示", || window.seen("ask"));
                // 等这一轮结束，才能再次关闭。
                wait(&rig, "恢复操作", || !rig.gamepad.state().operating);
                assert_eq!(*window.log.lock().unwrap(), ["ask"], "{name}");
            }
            let window = FakeWindow::responding(&shell, epoch, 3, unsaved, Some("不保存并退出"));
            window.unanswered.store(true, Ordering::SeqCst);
            let start = Instant::now();
            for _ in 0..3 {
                shell.close_requested(window.clone());
            }
            assert!(start.elapsed() < ms(500), "关闭请求不能卡住窗口");
            if warns {
                wait(&rig, "断电提醒", || window.seen("warn"));
                // 提醒还在屏幕上时再点关闭，也不能绕过它。
                shell.close_requested(window.clone());
                for _ in 0..20 {
                    rig.step();
                }
                assert!(!window.seen("destroy"), "{name}");
            }
            window.unanswered.store(false, Ordering::SeqCst);
            wait(&rig, "关闭", || window.seen("destroy"));
            // 伊机控换过端口，正常断开的那一台也要看一眼。
            let twice = name == "断线后改连别的端口" && B::HOLDS;
            let expected: Vec<_> = [
                (unsaved, "ask"),
                (warns, "warn"),
                (twice, "warn"),
                (true, "destroy"),
            ]
            .into_iter()
            .filter_map(|(shown, what)| shown.then_some(what))
            .collect();
            assert_eq!(*window.log.lock().unwrap(), expected, "{name}");
            let warned = window.warned.lock().unwrap();
            assert_eq!(warned.first().copied(), title, "{name}");
            rig.bench.hold.store(false, Ordering::SeqCst);
        }
    }
}

/// 评论 4 反例 1 & 2：刷新后编辑再关窗仍提示未保存；旧会话迟到的「已保存」不覆盖新会话。
#[test]
fn refresh_and_stale_epoch_preserve_unsaved_close_protection() {
    let rig = Rig::<SimLink>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let old = shell.begin_close_session();
    shell.set_unsaved(old, 10, true);
    // 刷新页面换新代际，序号重新从 1 开始并编辑。
    let current = shell.begin_close_session();
    assert_ne!(current, old);
    shell.set_unsaved(current, 1, false);
    shell.set_unsaved(current, 2, true);
    // 旧会话迟到的「已保存」不能覆盖新会话的未保存状态。
    shell.set_unsaved(old, 11, false);

    let window = FakeWindow::new(Some("返回"));
    shell.close_requested(window.clone());
    wait(&rig, "close-check", || {
        !window.tokens.lock().unwrap().is_empty()
    });
    let token = window.tokens.lock().unwrap()[0];
    // 旧会话迟到的 close-check 回应被忽略。
    shell.confirm_close_state(token, old, 12, false);
    assert!(!window.seen("destroy"));
    assert!(!window.seen("ask"));
    // 新会话回应有改动，弹出未保存提示。
    shell.confirm_close_state(token, current, 3, true);
    wait(&rig, "提示", || window.seen("ask"));
    assert!(window.descriptions.lock().unwrap()[0].contains("没保存的改动"));
    wait(&rig, "恢复", || !rig.gamepad.state().operating);
    assert!(!window.seen("destroy"));
}

/// 评论 4 反例 3：前端不回应时超时转保守提示，等待期间不持有设备锁、急停立即可用。
#[test]
fn unresponsive_frontend_times_out_to_conservative_prompt_without_blocking_estop() {
    let rig = Rig::<SimLink>::new();
    let shell = Arc::new(shell_with_timeout(&rig, &bars(), Duration::from_millis(80)));
    holding(&rig);
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);

    // 窗口不回应 close-check。
    let window = FakeWindow::new(Some("返回"));
    shell.close_requested(window.clone());
    wait(&rig, "close-check", || {
        !window.tokens.lock().unwrap().is_empty()
    });
    // 等待前端回应期间，急停不受阻塞并立即生效。
    let start = Instant::now();
    shell.gamepad_end(true);
    assert!(start.elapsed() < ms(50));
    assert_eq!(
        rig.during(|| shell.gamepad_ended()),
        Some(Release::FirmwareProcessed)
    );
    assert_eq!(rig.gamepad.state().connection, Phase::Stopped);

    // 超时后显示保守提示（「无法确认」）。
    wait(&rig, "保守提示", || window.seen("ask"));
    assert!(window.descriptions.lock().unwrap()[0].contains("无法确认"));
}

/// 评论 4 反例 4：有未保存改动且设备松键未确认时，先选「返回」保留改动与连接，再退出两种提醒都出现。
#[test]
fn unsaved_and_unconfirmed_release_shows_both_prompts_and_return_keeps_connection() {
    let rig = Rig::<SimLink>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    holding(&rig);
    rig.link().inject(Injection::Block(ms(60_000)));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);

    // 第一次关闭选「返回」：连接不断开，未保存状态仍在。
    let first = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));
    shell.close_requested(first.clone());
    wait(&rig, "首次提示", || first.seen("ask"));
    wait(&rig, "返回后解除暂停", || {
        !rig.gamepad.state().operating
    });
    assert_eq!(*first.log.lock().unwrap(), ["ask"]);
    assert_eq!(
        rig.gamepad.state().connection,
        Phase::Connected,
        "选返回时设备连接不受影响"
    );

    // 第二次关闭选「不保存并退出」：未保存提示与断电提醒都出现，不互相覆盖。
    let second = FakeWindow::responding(&shell, epoch, 3, true, Some("不保存并退出"));
    shell.close_requested(second.clone());
    wait(&rig, "关闭完成", || second.seen("destroy"));
    assert_eq!(*second.log.lock().unwrap(), ["ask", "warn", "destroy"]);
}

/// Issue #48 A1 & PR #43 P1：Asking / Closing 期间硬拒绝新连接、输入、弹框、自动施工与启动采集，仅保留急停。
#[test]
fn asking_and_closing_gate_device_lifecycle_while_allowing_estop() {
    let rig = Rig::<SimLink>::with_automation();
    let capture = bars();
    let source = capture.sources()[0].items[0].id;
    let shell = Arc::new(shell_with(&rig, &capture));
    let input_epoch = rig.connect(Mode::Pointer);
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);

    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("不保存并退出"));
    window.hold_ask.store(true, Ordering::SeqCst);
    window.unanswered.store(true, Ordering::SeqCst);
    shell.close_requested(window.clone());
    wait(&rig, "进入 Asking", || window.seen("ask"));

    // Asking 期间全部拒绝，急停仍可用。
    assert_eq!(
        shell.gamepad_connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert_eq!(shell.gamepad_set_mode(Mode::Pointer), Err("closing"));
    assert_eq!(shell.gamepad_host("wake"), Err("closing"));
    assert_eq!(shell.gamepad_begin_modal(), Err("closing"));
    assert_eq!(shell.capture_start(source), Err("closing"));
    assert_eq!(
        rig.gamepad.acquire_automation().map(drop),
        Err(PortError::Busy)
    );
    assert_eq!(rig.press(input_epoch, &["a"]), Err(Refused::Unavailable));

    // 卡写后放行 Asking 进入 Closing（停在 warn_not_released），继续验证 Closing 门禁。
    rig.link().inject(Injection::Block(ms(60_000)));
    window.hold_ask.store(false, Ordering::SeqCst);
    wait(&rig, "进入 Closing 断电提醒", || window.seen("warn"));
    assert_eq!(
        shell.gamepad_connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert_eq!(shell.gamepad_begin_modal(), Err("closing"));
    assert_eq!(shell.capture_start(source), Err("closing"));
    assert_eq!(rig.press(input_epoch, &["a"]), Err(Refused::Unavailable));

    window.unanswered.store(false, Ordering::SeqCst);
    wait(&rig, "销毁", || window.seen("destroy"));
}

/// 正在连接时关窗并选返回，立即弹出提示且不强行断开连接。
fn closing_while_connecting_asks_at_once<B: Board>() {
    let rig = Rig::<B>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    rig.bench.hold.store(true, Ordering::SeqCst);
    rig.gamepad
        .connect(B::KIND, "COM3".into(), Mode::Gamepad)
        .unwrap();
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));
    shell.close_requested(window.clone());
    // 打开端口一直没有返回，提示照样立即弹出。
    wait(&rig, "提示", || window.seen("ask"));
    wait(&rig, "返回后恢复", || !rig.gamepad.state().operating);
    rig.bench.hold.store(false, Ordering::SeqCst);
    let view = rig.until("连接完成", |view| view.connection == Phase::Connected);
    assert_eq!((view.error, view.generation), (None, 1));
    rig.end(EndCause::Disconnect);
}

/// 对话框线程崩溃后窗口仍能关掉，断电提醒也不会因此丢掉。
#[test]
fn a_crashed_dialog_does_not_lock_the_window() {
    struct Broken {
        shell: Arc<Shell>,
        epoch: u64,
        ask: bool,
        reached: Arc<AtomicBool>,
    }
    impl Closing for Broken {
        fn emit_close_check(&self, token: u64) {
            self.shell
                .confirm_close_state(token, self.epoch, 2, self.ask);
        }
        fn ask_discard(&self, _: &str) -> Option<String> {
            self.reached.store(true, Ordering::SeqCst);
            assert!(!self.ask, "测试：询问时崩溃");
            Some("不保存并退出".into())
        }
        fn warn_not_released(&self, _: &Warning) {
            self.reached.store(true, Ordering::SeqCst);
            panic!("测试：提醒时崩溃");
        }
        fn destroy(&self) -> bool {
            unreachable!()
        }
    }
    for ask in [true, false] {
        let rig = Rig::<SimLink>::new();
        let shell = Arc::new(shell_with(&rig, &bars()));
        holding(&rig);
        rig.link().unplug();
        rig.until("断线", |view| view.connection == Phase::Disconnected);
        let epoch = shell.begin_close_session();
        shell.set_unsaved(epoch, 1, ask);
        let reached = Arc::<AtomicBool>::default();
        let broken = Broken {
            shell: shell.clone(),
            epoch,
            ask,
            reached: reached.clone(),
        };
        shell.close_requested(broken);
        wait(&rig, "对话框", || reached.load(Ordering::SeqCst));
        let window = FakeWindow::responding(&shell, epoch, 3, ask, Some("不保存并退出"));
        wait(&rig, "再次关闭", || {
            shell.close_requested(window.clone());
            window.seen("destroy")
        });
        assert!(window.seen("warn"));
        assert!(!rig.gamepad.state().operating, "不再挡着输入");
    }
}

/// 窗口没能关掉时可以再试。
#[test]
fn a_failed_close_can_be_retried() {
    let rig = Rig::<SimLink>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);
    let window = FakeWindow::responding(&shell, epoch, 2, false, None);
    window.closes.store(false, Ordering::SeqCst);
    let closes = || window.log.lock().unwrap().len();
    shell.close_requested(window.clone());
    wait(&rig, "再次关闭", || {
        shell.close_requested(window.clone());
        closes() >= 2
    });
}

/// 回答提示、看断电提醒都要用键盘和鼠标，弹出时必须已经还给电脑，按键也不会再送到主机。
fn closing_hands_the_keyboard_and_mouse_back_before_asking<B: Board>() {
    struct Watching {
        window: FakeWindow,
        hands: Hands,
        /// 每次弹出时，电脑是不是收得到键盘和鼠标。
        free: Arc<Mutex<Vec<bool>>>,
    }
    impl Watching {
        fn look(&self) {
            let start = Instant::now();
            // 弹出前就按着的那个键除外，它要等松开才归电脑。
            let free = || {
                let wants = self.hands.wants();
                !self.hands.key("KeyF", true) && !wants.mouse && wants.cursor.is_none()
            };
            // 由悬浮手柄自己的线程通知钩子，测试里是主线程，等它一下。
            while !free() && start.elapsed() < PATIENCE {
                thread::sleep(ms(1));
            }
            self.free.lock().unwrap().push(free());
        }
    }
    impl Closing for Watching {
        fn emit_close_check(&self, token: u64) {
            self.window.emit_close_check(token);
        }
        fn ask_discard(&self, description: &str) -> Option<String> {
            self.look();
            self.window.ask_discard(description)
        }
        fn warn_not_released(&self, warning: &Warning) {
            self.look();
            self.window.warn_not_released(warning);
        }
        fn destroy(&self) -> bool {
            self.look();
            self.window.destroy()
        }
    }
    for unsaved in [true, false] {
        let rig = Rig::<B>::new();
        let shell = Arc::new(shell_with(&rig, &bars()));
        rig.connect(B::OTHER_MODE);
        rig.play(Grab::All);
        assert!(rig.hands.key("KeyL", true));
        rig.advance(LAG);
        assert_eq!(rig.keys(), ["a"]);
        rig.link().block(ms(60_000));
        let epoch = shell.begin_close_session();
        shell.set_unsaved(epoch, 1, unsaved);
        let window = Watching {
            window: FakeWindow::responding(&shell, epoch, 2, unsaved, Some("不保存并退出")),
            hands: rig.hands.clone(),
            free: Arc::default(),
        };
        let (seen, free) = (window.window.clone(), window.free.clone());
        shell.close_requested(window);
        wait(&rig, "关闭", || seen.seen("destroy"));
        let expected = [unsaved.then_some("ask"), Some("warn"), Some("destroy")];
        let expected: Vec<_> = expected.into_iter().flatten().collect();
        assert_eq!(*seen.log.lock().unwrap(), expected);
        assert_eq!(*free.lock().unwrap(), vec![true; expected.len()]);
        assert!(!rig.pad.state().open && !rig.hands.listening());
    }
}

/// 松键优先于释放采集设备：等用户断电期间，画面还在。窗口消失之前两者都已放开。
fn closing_releases_the_capture_device_after_the_buttons<B: Board>() {
    let rig = Rig::<B>::new();
    let capture = watching();
    let shell = Arc::new(shell_with(&rig, &capture));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);
    holding(&rig);
    rig.link().block(ms(60_000));
    let window = FakeWindow::responding(&shell, epoch, 2, false, None);
    window.unanswered.store(true, Ordering::SeqCst);
    shell.close_requested(window.clone());
    wait(&rig, "断电提醒", || window.seen("warn"));
    assert_eq!(capture.state().phase, capture::Phase::Live);
    window.unanswered.store(false, Ordering::SeqCst);
    wait(&rig, "关闭", || window.seen("destroy"));
    assert_eq!(capture.state().phase, capture::Phase::Idle);
}

fn leaving_without_a_window_releases_first<B: Board>() {
    let rig = Rig::<B>::new();
    let capture = watching();
    let shell = shell_with(&rig, &capture);
    holding(&rig);
    let warned = AtomicUsize::new(0);
    let unreleased = rig.during(|| shell.exit_with(|_| void_inc(&warned)));
    assert_eq!(
        unreleased
            .iter()
            .map(|u| u.report.result)
            .collect::<Vec<_>>(),
        if B::BEST == Release::FirmwareProcessed {
            vec![]
        } else {
            vec![B::BEST]
        }
    );
    assert_eq!(
        warned.load(Ordering::SeqCst),
        usize::from(B::BEST != Release::FirmwareProcessed)
    );
    assert_eq!(capture.state().phase, capture::Phase::Idle);
    rig.advance(LAG);
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Disconnected);
    assert_eq!(view.release.unwrap().result, B::BEST);
    assert!(rig.is_neutral() && !rig.link().is_open());

    // 未确认松键时，`exit()` 与 `exit_with()` 不丢弃结果且提醒一次，不重复提醒。
    let rig2 = Rig::<B>::new();
    let shell2 = Arc::new(shell_with(&rig2, &bars()));
    holding(&rig2);
    rig2.link().unplug();
    rig2.until("断线", |v| v.connection == Phase::Disconnected);
    let warned2 = AtomicUsize::new(0);
    assert_eq!(
        shell2
            .exit_with(|_| void_inc(&warned2))
            .iter()
            .map(|u| u.report.result)
            .collect::<Vec<_>>(),
        vec![Release::Unconfirmed]
    );
    assert_eq!(warned2.load(Ordering::SeqCst), 1);
    assert_eq!(
        shell2
            .exit_with(|_| void_inc(&warned2))
            .iter()
            .map(|u| u.report.result)
            .collect::<Vec<_>>(),
        vec![Release::Unconfirmed]
    );
    assert_eq!(
        warned2.load(Ordering::SeqCst),
        1,
        "同一份未确认结果不重复弹窗"
    );
}
fn void_inc(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::SeqCst);
}

/// 先把键盘和鼠标还给电脑，再松键，最后才释放采集设备。松键卡住时，前一步不等它，后一步不抢先。
#[test]
fn leaving_goes_in_order_even_when_the_release_is_stuck() {
    let rig = Rig::<SimLink>::new();
    let capture = watching();
    let shell = shell_with(&rig, &capture);
    holding(&rig);
    rig.play(Grab::Keys);
    rig.link().block(ms(60_000));
    thread::scope(|scope| {
        let leaving = scope.spawn(|| shell.exit());
        while rig.hands.listening() && !leaving.is_finished() {
            thread::sleep(ms(1));
        }
        assert_eq!(rig.gamepad.state().connection, Phase::Connected);
        while rig.gamepad.state().connection == Phase::Connected {
            assert_eq!(capture.state().phase, capture::Phase::Live);
            thread::sleep(ms(5));
        }
        leaving.join().unwrap();
    });
    assert_eq!(capture.state().phase, capture::Phase::Idle);
}

/// 按哪个就是哪个：急停之后须重新连接，断开只是断开。
fn the_stop_and_disconnect_buttons_are_not_swapped<B: Board>() {
    for (emergency, phase, cause) in [
        (true, Phase::Stopped, EndCause::EmergencyStop),
        (false, Phase::Disconnected, EndCause::Disconnect),
    ] {
        let rig = Rig::<B>::new();
        holding(&rig);
        rig.gamepad.end(emergency);
        rig.during(|| rig.gamepad.ended());
        let view = rig.gamepad.state();
        assert_eq!(view.connection, phase);
        assert_eq!(view.release.unwrap().cause, cause);
    }
}

/// 浏览器快捷键（如 Ctrl+P）会弹出挡住急停的对话框。
#[test]
fn the_window_keeps_browser_shortcuts_off() {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    let config: Value = serde_json::from_str(&fs::read_to_string(config).unwrap()).unwrap();
    for window in config["app"]["windows"].as_array().unwrap() {
        assert_eq!(window["browserAcceleratorKeys"], false);
    }
}

/// 1366×768 或放大到 150% 的笔记本上，默认大小的窗口比屏幕还高，右下角的急停会落在屏幕外面。
#[test]
fn the_main_window_opens_inside_the_screen() {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    let config: Value = serde_json::from_str(&fs::read_to_string(config).unwrap()).unwrap();
    let main = &config["app"]["windows"][0];
    assert_eq!(main["label"], "main");
    assert_eq!(main["center"], true);
    // 标题栏按 100% 估高，放大时会估矮，留出的高度就是补这一段的。
    assert!(main["preventOverflow"]["height"].as_u64().unwrap() >= 32);
}

/// 悬浮窗总在最前面。打开时会避开急停，主窗口后来挪到它底下时，也要让开。
#[test]
fn the_pad_gives_way_when_the_main_window_moves() {
    let main = source("src/main.rs");
    let moved = "(MAIN, WindowEvent::Moved(_) | WindowEvent::Resized(_)) => {";
    let (_, handler) = main.split_once(moved).unwrap();
    let (handler, _) = handler.split_once("(PAD,").unwrap();
    assert!(handler.contains("uncover_hand(window.app_handle())"));
}

/// PR #43 P1 最小反例（TwinJoy 与伊机控双路径）：关窗完成松键后、等待采集释放期间，
/// 不得重新打开手柄或采集（避免伊机控静默退出丢失提醒），急停仍立即可用，且 destroy 失败后门禁恢复并允许重试关闭。
fn closing_while_capture_releases_blocks_reopen_and_recovers_on_failed_destroy<B: Board>() {
    let rig = Rig::<B>::new();
    let backend = SlowReleaseBackend::default();
    let capture = Capture::new(backend.clone(), |_| {});
    let source = capture.sources()[0].items[0].id;
    capture.start(source).unwrap();
    let start = Instant::now();
    while capture.state().phase != capture::Phase::Live {
        assert!(start.elapsed() < ms(5000));
        thread::sleep(ms(1));
    }
    assert_eq!(backend.opens.load(Ordering::SeqCst), 1);

    let shell = Arc::new(shell_with(&rig, &capture));
    let input_epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(input_epoch, &["a"]), Ok(()));
    rig.advance(LAG);
    assert_eq!(rig.keys(), ["a"]);

    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);
    backend.hold_release.store(true, Ordering::SeqCst);
    let window = FakeWindow::responding(&shell, epoch, 2, false, None);
    window.closes.store(false, Ordering::SeqCst);
    shell.close_requested(window.clone());

    // 等到手柄已断开且采集进入释放等待窗口。
    wait(&rig, "手柄松键并进入采集释放窗口", || {
        rig.gamepad.state().connection == Phase::Disconnected
            && backend.releasing.load(Ordering::SeqCst)
    });
    assert!(!window.seen("destroy"));
    // 伊机控在采集释放前须先弹出「请看一眼游戏画面」，绝不静默跳过。
    assert_eq!(window.seen("warn"), B::HOLDS);

    // 并发注入 connect / drive / capture_start：全部受关闭门禁拦截，无新设备打开。
    assert_eq!(
        shell.gamepad_connect(B::KIND, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert_eq!(rig.press(input_epoch, &["b"]), Err(Refused::Unavailable));
    assert_eq!(shell.capture_start(source), Err("closing"));
    assert_eq!(capture.start(source), Err("closing"));
    assert_eq!(
        backend.opens.load(Ordering::SeqCst),
        1,
        "关闭释放期间不得重新打开采集设备"
    );
    // 采样只在模拟时间前进时产生，先推进，避免读到松键前的旧采样。
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert!(!rig.link().is_open());

    // 急停在采集卡住期间仍立即可用。
    let estop_start = Instant::now();
    shell.gamepad_end(true);
    assert!(estop_start.elapsed() < ms(50));

    // 放行采集释放，首次 destroy 失败 -> 门禁解除，可重新开始采集与连接，再试关窗可成功。
    backend.hold_release.store(false, Ordering::SeqCst);
    wait(&rig, "首次关闭失败返回", || window.seen("destroy"));
    // 等待 reopen 完成并解除门禁。
    let reopen_start = Instant::now();
    loop {
        if shell.capture_start(source).is_ok() {
            break;
        }
        assert!(
            reopen_start.elapsed() < PATIENCE,
            "destroy 失败后门禁未恢复"
        );
        thread::sleep(ms(2));
    }
    let live_start = Instant::now();
    while capture.state().phase != capture::Phase::Live {
        assert!(live_start.elapsed() < ms(5000));
        thread::sleep(ms(1));
    }
    assert_eq!(backend.opens.load(Ordering::SeqCst), 2);
    // 重试关闭应成功销毁窗口并释放采集设备。
    let retry_window = FakeWindow::responding(&shell, epoch, 3, false, None);
    shell.close_requested(retry_window.clone());
    wait(&rig, "重试关闭成功", || retry_window.seen("destroy"));
    assert_eq!(capture.state().phase, capture::Phase::Idle);
}

/// PR #43 P2 最小反例：自动施工占用设备时关窗（未保存改动或前端超时），
/// 弹出系统提示前必须先停止施工并确认松键，绝不出现「提示已弹出且施工仍在继续」。
#[test]
fn closing_while_automation_occupied_stops_automation_before_prompt() {
    for timeout_case in [false, true] {
        let rig = Rig::<SimLink>::with_automation();
        let shell = Arc::new(shell_with_timeout(&rig, &bars(), ms(60)));
        let _page = rig.connect(Mode::Pointer);
        let auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
        assert!(rig.gamepad.state().occupied);
        let epoch = shell.begin_close_session();
        shell.set_unsaved(epoch, 1, !timeout_case);

        let observed_at_ask = Arc::new(Mutex::new(None::<(bool, Phase, bool)>));
        let obs = observed_at_ask.clone();
        let gamepad = rig.gamepad.clone();
        let link = rig.link();
        let mut window = if timeout_case {
            FakeWindow::new(Some("返回"))
        } else {
            FakeWindow::responding(&shell, epoch, 2, true, Some("返回"))
        };
        window.on_ask = Some(Arc::new(move || {
            let view = gamepad.state();
            let neutral = link.with_device(|d| {
                d.samples()
                    .last()
                    .is_none_or(|s| s.pad == input_port::sim::PadReport::default())
            });
            *obs.lock().unwrap() = Some((view.occupied, view.connection, neutral));
        }));

        shell.close_requested(window.clone());
        wait(&rig, "关窗提示弹出", || window.seen("ask"));
        let (occupied, conn, neutral) = observed_at_ask
            .lock()
            .unwrap()
            .expect("应记录提示弹出瞬间状态");
        assert!(
            !occupied && conn != Phase::Connected && neutral,
            "timeout={timeout_case}: 提示弹出时施工必须已停止并归中，实际 occupied={occupied} conn={conn:?} neutral={neutral}"
        );
        // 自动化租约已失效，不能继续施工。
        assert_eq!(
            auto.place(PlaceTap { attempt_id: 1 }).map(drop),
            Err(PortError::Closed)
        );
        // 选「返回」后窗口不关闭，且设备保持停用，不会自动恢复施工。
        wait(&rig, "返回后结束", || !rig.gamepad.state().operating);
        assert!(!window.seen("destroy"));
        assert!(!rig.gamepad.state().occupied);
        assert_eq!(rig.gamepad.state().connection, Phase::Stopped);
    }

    // 选「不保存并退出」：自动化已确认松键停止，不误弹断电提醒，正常释放采集并关闭窗口。
    let rig = Rig::<SimLink>::with_automation();
    let capture = watching();
    let shell = Arc::new(shell_with(&rig, &capture));
    let _page = rig.connect(Mode::Pointer);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("不保存并退出"));
    shell.close_requested(window.clone());
    wait(&rig, "自动化停止后退出", || window.seen("destroy"));
    assert_eq!(*window.log.lock().unwrap(), ["ask", "destroy"]);
    assert_eq!(capture.state().phase, capture::Phase::Idle);

    // 边界：自动化占用且串口卡死导致松键无法确认时，绝不弹弃改提示，立即提醒断电并复位关闭流程。
    let rig = Rig::<SimLink>::with_automation();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let _page = rig.connect(Mode::Pointer);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    rig.link().inject(Injection::Block(ms(60_000)));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));
    shell.close_requested(window.clone());
    wait(&rig, "未确认松键提醒断电", || window.seen("warn"));
    wait(&rig, "关闭流程复位", || {
        !rig.gamepad.state().operating
    });
    assert_eq!(
        *window.log.lock().unwrap(),
        ["warn"],
        "未确认松键时不得弹出遮挡急停的弃改提示"
    );
    assert!(!rig.gamepad.state().occupied);
    assert_eq!(rig.gamepad.state().connection, Phase::Stopped);
}

/// PR #43 P3 最小反例：关窗提示期间暂停输入并让模拟开发板归中；选「返回」后 epoch 递增且可继续操作。
/// 若把 `suspend_input()` 换成空操作，本测试必须失败。
#[test]
fn close_prompt_suspends_input_and_increments_epoch_on_return() {
    for timeout_case in [false, true] {
        let rig = Rig::<SimLink>::new();
        let shell = Arc::new(shell_with_timeout(&rig, &bars(), ms(60)));
        let input_epoch = rig.connect(Mode::Gamepad);
        assert_eq!(rig.press(input_epoch, &["a", "zl"]), Ok(()));
        rig.advance(LAG);
        assert_eq!(rig.report().keys, [0x20, 2]);
        let epoch_before = rig.gamepad.state().epoch;

        let close_epoch = shell.begin_close_session();
        shell.set_unsaved(close_epoch, 1, !timeout_case);
        let window = if timeout_case {
            FakeWindow::new(Some("返回"))
        } else {
            FakeWindow::responding(&shell, close_epoch, 2, true, Some("返回"))
        };
        window.hold_ask.store(true, Ordering::SeqCst);
        shell.close_requested(window.clone());
        wait(&rig, "关窗提示弹出", || window.seen("ask"));

        // 提示弹出期间：模拟开发板必须已归中，且处于 operating 封锁态。
        rig.advance(LAG);
        assert!(
            rig.is_neutral(),
            "timeout={timeout_case}: 提示期间模拟开发板未归中"
        );
        assert!(
            rig.gamepad.state().operating,
            "timeout={timeout_case}: 提示期间应暂停输入（operating=true）"
        );
        assert_eq!(rig.press(input_epoch, &["a"]), Err(Refused::Unavailable));

        // 选「返回」后：恢复操作，epoch 严格递增，旧 epoch 失效，新 epoch 可正常操作。
        window.hold_ask.store(false, Ordering::SeqCst);
        wait(&rig, "返回后恢复操作", || {
            !rig.gamepad.state().operating
        });
        let after = rig.gamepad.state();
        assert_eq!(after.connection, Phase::Connected);
        assert!(
            after.epoch > epoch_before,
            "timeout={timeout_case}: 返回后 epoch 须递增（before={epoch_before}, after={}）",
            after.epoch
        );
        assert_eq!(
            rig.press(input_epoch, &["a"]),
            Err(Refused::Cleared(after.epoch))
        );
        assert_eq!(rig.press(after.epoch, &["b"]), Ok(()));
        rig.advance(LAG);
        assert_eq!(rig.report().keys, [0, 1]);
    }
}

/// PR #47 P1 最小反例：关窗时按设备能力判断松键结果。
/// 伊机控最多只能确认到 `HostWritten`，自动施工中带未保存改动关窗：
/// 正常松键后应继续弹出弃改提示并完成关窗（退出前给「请看一眼游戏画面」）；
/// 写入卡住/断线返回 `Unconfirmed` 时仍须提醒拔电并中止关窗。
#[test]
fn closing_while_easycon_automation_occupied_respects_device_best_release() {
    // 1. 伊机控正常松键（HostWritten == best_release）：继续关窗流程。
    let rig = Rig::<EasyLink>::with_automation();
    let capture = watching();
    let shell = Arc::new(shell_with(&rig, &capture));
    let _page = rig.connect(Mode::Gamepad);
    let auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    assert!(rig.gamepad.state().occupied);
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("不保存并退出"));
    shell.close_requested(window.clone());
    wait(
        &rig,
        "伊机控自动施工正常停止后完成关窗",
        || window.seen("destroy"),
    );
    assert_eq!(
        *window.log.lock().unwrap(),
        ["ask", "warn", "destroy"],
        "伊机控正常松键应继续走弃改确认，退出前再提醒看画面"
    );
    assert_eq!(*window.warned.lock().unwrap(), ["请看一眼游戏画面"]);
    assert_eq!(*window.warn_buttons.lock().unwrap(), ["看过了，退出"]);
    assert_eq!(
        auto.place(PlaceTap { attempt_id: 1 }).map(drop),
        Err(PortError::Closed)
    );
    assert_eq!(capture.state().phase, capture::Phase::Idle);

    // 2. 伊机控写入卡住（不推进模拟时间，确保写超时返回 Unconfirmed != best_release）：仍提醒拔电并中止关窗。
    let rig = Rig::<EasyLink>::with_automation();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let _page = rig.connect(Mode::Gamepad);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    rig.link().block(ms(60_000));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));
    shell.close_requested(window.clone());
    let start = Instant::now();
    while !window.seen("warn") || rig.gamepad.state().operating {
        assert!(start.elapsed() < PATIENCE, "伊机控未确认松键未提醒或未复位");
        thread::sleep(ms(5));
    }
    assert_eq!(*window.log.lock().unwrap(), ["warn"]);
    assert_eq!(*window.warned.lock().unwrap(), ["按键很可能还按着"]);
    assert_eq!(*window.warn_buttons.lock().unwrap(), ["已拔电，返回"]);
    assert!(!rig.gamepad.state().occupied);
    assert_eq!(rig.gamepad.state().connection, Phase::Stopped);
}

/// PR #47 P3 最小反例（兼保护 `state.guard.reopen()`）：
/// 中止关窗路径的断电提醒按钮不得写「退出」，并记下已提醒过；
/// 提醒结束后必须 `reopen()` 允许再次关窗，且再次关窗时不再重复弹出同一提醒。
fn aborted_close_warning_uses_non_exit_button_dedups_and_reopens_close_guard<B: Board>() {
    let rig = Rig::<B>::with_automation();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let _page = rig.connect(Mode::Gamepad);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    rig.link().block(ms(60_000));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);

    let first = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));
    shell.close_requested(first.clone());
    // 不推进模拟时间，让写入真正卡在传输层直到 `SETTLE` 返回 `Unconfirmed`。
    let start = Instant::now();
    while !first.seen("warn") || rig.gamepad.state().operating {
        assert!(start.elapsed() < PATIENCE, "首次中止关窗未提醒或未复位");
        thread::sleep(ms(5));
    }
    assert_eq!(*first.log.lock().unwrap(), ["warn"]);
    let buttons = first.warn_buttons.lock().unwrap().clone();
    assert_eq!(buttons.len(), 1);
    assert!(
        !buttons[0].contains("退出") && buttons[0].contains("返回"),
        "中止关窗路径按钮不得写退出，实际为 {:?}",
        buttons[0]
    );

    // 再次关窗：若去掉 `state.guard.reopen()`，本次关闭会被静默忽略而卡死；
    // 同时同一块已提醒过的板子不得再次重复弹窗。
    let second = FakeWindow::responding(&shell, epoch, 3, true, Some("不保存并退出"));
    shell.close_requested(second.clone());
    let start = Instant::now();
    while !second.seen("destroy") {
        assert!(start.elapsed() < PATIENCE, "再次关窗未完成销毁");
        thread::sleep(ms(5));
    }
    assert_eq!(
        *second.log.lock().unwrap(),
        ["ask", "destroy"],
        "同一份未确认结果在中止关窗时已提醒，不应再次重复弹窗"
    );
}

/// PR #47 P3 最小反例（保护 `acquire_automation` 的 `slot.blocked > 0` 检查）：
/// 系统文件框或前端模态框持有封锁期间（未关窗），不得启动自动施工；释放封锁后恢复正常。
fn automation_cannot_start_while_modal_dialog_holds_block<B: Board>() {
    let rig = Rig::<B>::with_automation();
    let _page = rig.connect(Mode::Gamepad);

    let rest = rig.during(|| rig.gamepad.rest()).unwrap();
    assert!(rig.gamepad.state().operating);
    assert_eq!(
        rig.gamepad.acquire_automation().map(drop),
        Err(PortError::Busy),
        "系统文件框打开期间（slot.blocked > 0）必须拒绝启动自动施工"
    );
    assert!(!rig.gamepad.state().occupied);
    drop(rest);

    let hold = rig.during(|| rig.gamepad.acquire_modal_hold()).unwrap();
    assert_eq!(
        rig.gamepad.acquire_automation().map(drop),
        Err(PortError::Busy),
        "前端模态框封锁期间必须拒绝启动自动施工"
    );
    rig.gamepad.release_modal_hold(hold);

    let auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();
    assert!(rig.gamepad.state().occupied);
    rig.during(|| drop(auto));
    rig.during(|| rig.gamepad.reclaim_manual()).unwrap();
}

/// PR #47 P3 最小反例：普通手动连接在松键（`release_all` 临时取走 `slot.lease`）的瞬间关窗并选「返回」，
/// 不得被 `stop_automation_if_occupied` 误当成自动施工而急停，连接须保持可用。
fn closing_during_manual_release_all_keeps_manual_connection_on_return<B: Board>() {
    let rig = Rig::<B>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let input_epoch = rig.connect(Mode::Gamepad);
    assert_eq!(rig.press(input_epoch, &["a"]), Ok(()));
    rig.advance(LAG);
    assert!(!rig.is_neutral());

    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("返回"));

    // 串口短暂卡住（在推进模拟时间前不会解除），让 `rest()` 里的 `release_all()` 稳稳停在
    // 取走 `slot.lease` 之后的松键等待中。
    rig.link().block(ms(80));
    thread::scope(|scope| {
        let releasing = scope.spawn(|| rig.gamepad.rest());
        let start = Instant::now();
        while !rig.gamepad.state().operating {
            assert!(start.elapsed() < PATIENCE, "未进入 rest operating");
            thread::sleep(ms(1));
        }
        // 等 `release_all()` 拿到 `ops` 锁并把 `slot.lease` 取走后，再触发关窗。
        thread::sleep(ms(15));
        shell.close_requested(window.clone());
        wait(&rig, "关窗弃改提示弹出", || window.seen("ask"));
        // 推进模拟时间让 `release_all()` 完成松键并归还手动租约。
        while !releasing.is_finished() {
            rig.step();
        }
        let rest_guard = releasing.join().unwrap();
        drop(rest_guard);
    });
    wait(&rig, "返回后恢复操作", || {
        !rig.gamepad.state().operating
    });

    assert_eq!(
        *window.log.lock().unwrap(),
        ["ask"],
        "普通手动连接在松键瞬间关窗并选返回，不得触发断电提醒或关闭"
    );
    assert_eq!(
        rig.gamepad.state().connection,
        Phase::Connected,
        "选返回后普通手动连接必须保持已连接，不能被误急停"
    );
    assert_eq!(rig.press(rig.epoch(), &["b"]), Ok(()));
}

/// Windows 上检出的源码可能是 CRLF 换行，统一后再查找。
fn source(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// 从源码里取出命令名，三处必须一致：写了命令却没有注册，或界面调用了不存在的命令，都会在这里发现。
#[test]
fn every_command_is_registered_and_used() {
    let main = source("src/main.rs");
    let names = |found: Vec<&str>| {
        let count = found.len();
        let set: BTreeSet<String> = found.into_iter().map(str::to_owned).collect();
        assert_eq!(set.len(), count, "有重复的命令");
        set
    };
    let is_name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    let defined = names(
        main.split("#[tauri::command]")
            .skip(1)
            .map(|rest| {
                let rest = rest.split_once("fn ").unwrap().1;
                &rest[..rest.find(|c| !is_name(c)).unwrap()]
            })
            .collect(),
    );
    let list = main.split_once("generate_handler![").unwrap().1;
    let registered = names(
        list[..list.find(']').unwrap()]
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect(),
    );
    assert_eq!(registered, defined, "写了的命令都要注册");

    // 界面只在 api 目录里调用后端。取每次调用第一个参数里的全部名字。
    let mut called = BTreeSet::new();
    for file in fs::read_dir(repo("apps/desktop/src/api")).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if !name.ends_with(".ts") || name.contains(".test.") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        for call in text.split("invoke").skip(1) {
            let Some(open) = call.find(['(', ',', ';', '}']) else {
                continue;
            };
            let Some(call) = call[open..].strip_prefix('(') else {
                continue;
            };
            let first = &call[..call.find([',', ')']).unwrap()];
            // 有条件的写法里，问号之前是条件，不是命令名。
            let first = first.split_once('?').map_or(first, |(_, names)| names);
            let found: Vec<_> = first.split('"').skip(1).step_by(2).collect();
            assert!(!found.is_empty(), "{name} 里有认不出命令名的调用：{first}");
            called.extend(found.into_iter().map(str::to_owned));
        }
    }
    // `get_error_codes` 由主线提供用于后端错误码自省，前端不直接调用。
    let mut expected_called = registered;
    expected_called.remove("get_error_codes");
    assert_eq!(called, expected_called, "界面调用的与注册的命令要一致");
}

/// 系统文件对话框只能由 `Shell` 弹出，并且都先松键。
#[test]
fn file_dialogs_are_only_shown_through_modal() {
    let shell = source("src/shell.rs");
    let shown = shell.matches("dialogs.").count();
    assert!(shown >= 3);
    assert_eq!(shell.matches("self.modal(|| dialogs.").count(), shown);
    let main = source("src/main.rs");
    let (before, rest) = main.split_once("impl Dialogs for SystemDialogs {").unwrap();
    let (_, after) = rest.split_once("\n}\n").unwrap();
    for outside in [before, after] {
        for shows in [".blocking_pick", ".blocking_save", ".pick_", ".save_file"] {
            assert!(!outside.contains(shows), "绕过了 Shell 的对话框");
        }
    }
}

/// 只放行用得到的来源：图标是内存里的 `blob:`，没有任何外部地址。
#[test]
fn the_content_policy_stays_minimal() {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    let config: Value = serde_json::from_str(&fs::read_to_string(config).unwrap()).unwrap();
    let expected = serde_json::json!({
        "default-src": "'self'",
        "connect-src": "'self' ipc: http://ipc.localhost blob: data:",
        "img-src": "'self' blob:",
        "object-src": "'none'",
        "base-uri": "'none'",
        "form-action": "'none'",
    });
    assert_eq!(config["app"]["security"]["csp"], expected);
}

/// `main.rs` 必须把 `max_bytes` 传给 `read_bounded`，并在启动时用应用数据目录调用 `remember_in`。
#[test]
fn main_wires_asset_pack_byte_limit_and_recent_storage() {
    let main = source("src/main.rs");

    let (_, read_cmd_rest) = main
        .split_once("async fn read_asset_pack_file(")
        .expect("main.rs 缺少 read_asset_pack_file");
    let (read_cmd_body, _) = read_cmd_rest
        .split_once("\n#[tauri::command]")
        .expect("read_asset_pack_file 边界异常");
    assert!(
        read_cmd_body.contains("max_bytes: Option<u64>"),
        "read_asset_pack_file 缺少 max_bytes: Option<u64> 参数"
    );
    assert!(
        read_cmd_body.contains("match max_bytes")
            && read_cmd_body.contains("read_bounded(&path, limit)"),
        "read_asset_pack_file 未把 max_bytes 传给 current.read_bounded"
    );

    let (_, main_body) = main
        .split_once("fn main() {")
        .expect("main.rs 缺少 fn main()");
    let (_, setup_rest) = main_body
        .split_once(".setup(|")
        .expect("main() 缺少 .setup(...)");
    let (setup_body, _) = setup_rest.split_once("Ok(())").expect("setup 闭包边界异常");
    assert!(
        setup_body.contains("app_local_data_dir()") && setup_body.contains(".remember_in("),
        "main() 的 setup 未用 app_local_data_dir 调用 remember_in"
    );
}

/// 复审必改 3：算计划、找初始位置的时候不占着岛数据的锁，别的岛数据读写照常进行。
#[test]
fn planning_does_not_hold_the_island_data_lock() {
    let rig = Rig::<SimLink>::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    // 示例场地只看清 5 层，飘浮施工要 6 层才算得出计划。
    let site = fs::read_to_string(repo("examples/island_field_test_site.json")).unwrap();
    let tall = site.replace("\"clear_layers\":5", "\"clear_layers\":6");
    assert_ne!(tall, site);
    fs::write(data.join("my-island.json"), tall).unwrap();
    shell.remember_in(Some(data));
    let placed = fs::read_to_string(repo("examples/placement_house_on_test_site.json")).unwrap();
    let worker = {
        let shell = Arc::clone(&shell);
        thread::spawn(move || {
            // 连着算几份计划，每一份都要把搭和拆推演一遍。
            (0..4).all(|_| json(shell.plan_placement(&placed))["status"] == "planned")
        })
    };
    thread::sleep(Duration::from_millis(300));
    let clock = std::time::Instant::now();
    let read = json(shell.read_my_island());
    let waited = clock.elapsed();
    assert_eq!(read["status"], "loaded");
    assert!(!worker.is_finished(), "规划应当还在算");
    assert!(
        waited < Duration::from_millis(250),
        "读岛数据等了 {waited:?}"
    );
    assert!(worker.join().unwrap());
}
