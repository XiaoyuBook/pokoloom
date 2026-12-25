//! 弹框、关闭握手、门禁、重新载入和退出的先后顺序。窗口和对话框是假的，手柄走真实链路，见 `rig`。

mod rig;

use input_port::sim::{Injection, Observed};
use pokoloom_desktop::gamepad::{DeviceKind, EndCause, Mode, Phase, Rejection, Release};
use pokoloom_desktop::shell::{Closing, Dialogs, Shell};
use pokoloom_desktop::workspace::Workspace;
use rig::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}
const CATALOG: &str = "tools/catalog/samples/catalog.sample.json";
const BLUEPRINT: &str = "examples/blueprint_m1_ground_10x10.json";

/// 连上设备，按住一个键并锁定另一个。
fn holding(rig: &Rig) {
    let mut page = rig.connect(Mode::Gamepad);
    let id = page.lock();
    let held = page.snapshot(&["a"], &[(id, "zl", 600_000)]);
    rig.gamepad.submit(held);
    rig.advance(LAG);
    assert_eq!(rig.pad().keys, [0x20, 2]);
}
fn wait(rig: &Rig, what: &str, holds: impl Fn() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < PATIENCE, "没有等到：{what}");
        rig.step();
    }
}

/// 弹出时核对输入已经松开，然后替用户选好。
struct FakeDialogs<'a> {
    rig: &'a Rig,
    picked: Option<PathBuf>,
    shown: AtomicBool,
}
impl<'a> FakeDialogs<'a> {
    fn new(rig: &'a Rig, picked: Option<PathBuf>) -> Self {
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
            let link = self.rig.link();
            let centered = link.with_device(|d| matches!(d.trace().last(), Some(Observed::Center)));
            assert!(centered, "弹出之前固件已归中");
        }
        Ok(self.picked.clone())
    }
}
impl Dialogs for FakeDialogs<'_> {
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
#[test]
fn every_dialog_waits_for_a_confirmed_release() {
    type Show = fn(&Shell, &FakeDialogs) -> Result<Value, String>;
    let text = fs::read_to_string(repo(BLUEPRINT)).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cases: [(Show, PathBuf, &str); 4] = [
        (
            |shell, d| shell.open(d, "", Workspace::open_catalog).map(json),
            repo(CATALOG),
            "opened",
        ),
        (
            |shell, d| shell.open(d, "", Workspace::open_blueprint).map(json),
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
    let check = |(show, path, done): (Show, PathBuf, &str)| {
        let rig = Rig::new();
        let shell = Shell::new(rig.gamepad.clone());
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
}
fn json(outcome: impl serde::Serialize) -> Value {
    serde_json::to_value(outcome).unwrap()
}

/// P0/A1：自动施工占用端口期间，任何系统文件框都必须以 `device_occupied` 拒绝弹出。
#[test]
fn automation_occupation_blocks_all_system_dialogs() {
    let rig = Rig::with_automation();
    let shell = Shell::new(rig.gamepad.clone());
    shell.workspace().open_catalog(&repo(CATALOG)).unwrap();
    shell.workspace().open_blueprint(&repo(BLUEPRINT)).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let text = fs::read_to_string(repo(BLUEPRINT)).unwrap();
    let _page = rig.connect(Mode::Pointer);
    let _auto = rig.during(|| rig.gamepad.acquire_automation()).unwrap();

    let dialogs = FakeDialogs::new(&rig, Some(folder.path().join("saved.json")));
    let opened = json(
        shell
            .open(&dialogs, "打开蓝图", Workspace::open_blueprint)
            .unwrap(),
    );
    assert_eq!(opened["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let saved = json(shell.save_blueprint(&dialogs, &text).unwrap());
    assert_eq!(saved["failure"]["code"], "device_occupied");
    assert!(!dialogs.shown.load(Ordering::SeqCst));

    let pack = shell.open_asset_pack(&dialogs);
    assert_eq!(pack, Err("device_occupied".into()));
    assert!(!dialogs.shown.load(Ordering::SeqCst));
}

/// 换了素材包之后，旧编号读不到新文件夹。
#[test]
fn an_old_pack_id_never_reaches_the_new_folder() {
    let rig = Rig::new();
    let shell = Shell::new(rig.gamepad.clone());
    let folder = tempfile::tempdir().unwrap();
    let dialogs = FakeDialogs::new(&rig, Some(folder.path().to_owned()));
    let first = shell.open_asset_pack(&dialogs).unwrap().unwrap();
    assert!(shell.asset_pack(first).is_some());
    let second = shell.open_asset_pack(&dialogs).unwrap().unwrap();
    assert!(shell.asset_pack(first).is_none());
    assert!(shell.asset_pack(second).is_some());
    let missing = FakeDialogs::new(&rig, Some(folder.path().join("missing")));
    let refused = shell.open_asset_pack(&missing);
    assert_eq!(refused, Err("pack_not_readable".into()));
}

#[derive(Clone)]
struct FakeWindow {
    log: Arc<Mutex<Vec<&'static str>>>,
    descriptions: Arc<Mutex<Vec<String>>>,
    tokens: Arc<Mutex<Vec<u64>>>,
    answer: Option<&'static str>,
    /// 询问提示停在屏幕上，供测试在 `Asking` 期间注入并发操作。
    hold_ask: Arc<AtomicBool>,
    /// 断电提醒停在屏幕上，等用户回答。
    unanswered: Arc<AtomicBool>,
    closes: bool,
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
            unanswered: Arc::default(),
            closes: true,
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
    fn warn_not_released(&self) {
        self.push("warn");
        while self.unanswered.load(Ordering::SeqCst) {
            thread::sleep(ms(1));
        }
    }
    fn destroy(&self) -> bool {
        self.push("destroy");
        self.closes
    }
}

/// 最近一次松键没有得到确认、之后也没有重新连上过，关窗前必定提醒断电；
/// 不论有没有未保存的改动、先前是否点过「返回」、重复点了几次关闭。其他情况不提醒。
#[test]
fn closing_warns_exactly_when_the_last_release_is_unconfirmed() {
    type Scene = (&'static str, fn(&Rig), bool);
    fn unplug(rig: &Rig) {
        holding(rig);
        rig.link().inject(Injection::Unplug);
        rig.until("断线", |view| view.connection == Phase::Disconnected);
    }
    let scenes: [Scene; 9] = [
        ("从没连接过", |_| {}, false),
        ("正按着键", holding, false),
        (
            "写入卡住",
            |rig| {
                holding(rig);
                rig.link().inject(Injection::Block(ms(60_000)));
            },
            true,
        ),
        ("已经断线", unplug, true),
        (
            "急停没有确认",
            |rig| {
                holding(rig);
                rig.link().inject(Injection::Block(ms(60_000)));
                assert_eq!(rig.end(EndCause::EmergencyStop), Release::Unconfirmed);
                rig.until("停用", |view| view.connection == Phase::Stopped);
            },
            true,
        ),
        (
            "急停已确认",
            |rig| {
                holding(rig);
                let result = rig.end(EndCause::EmergencyStop);
                assert_eq!(result, Release::FirmwareProcessed);
            },
            false,
        ),
        (
            "断线后没能重新连上",
            |rig| {
                unplug(rig);
                *rig.bench.refuse.lock().unwrap() = Some(io::ErrorKind::NotConnected);
                rig.gamepad
                    .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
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
                    .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
                    .unwrap();
            },
            true,
        ),
    ];
    for (name, arrange, warns) in scenes {
        for (unsaved, go_back) in [(false, false), (true, false), (true, true)] {
            let rig = Rig::new();
            let shell = Arc::new(Shell::new(rig.gamepad.clone()));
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
            let expected: Vec<_> = [(unsaved, "ask"), (warns, "warn"), (true, "destroy")]
                .into_iter()
                .filter_map(|(shown, what)| shown.then_some(what))
                .collect();
            assert_eq!(*window.log.lock().unwrap(), expected, "{name}");
            rig.bench.hold.store(false, Ordering::SeqCst);
        }
    }
}

/// 评论 4 反例 1 & 2：刷新后编辑再关窗仍提示未保存；旧会话迟到的「已保存」不覆盖新会话。
#[test]
fn refresh_and_stale_epoch_preserve_unsaved_close_protection() {
    let rig = Rig::new();
    let shell = Arc::new(Shell::new(rig.gamepad.clone()));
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
    let rig = Rig::new();
    let shell = Arc::new(Shell::with_close_check_timeout(
        rig.gamepad.clone(),
        Duration::from_millis(80),
    ));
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
        Release::FirmwareProcessed
    );
    assert_eq!(rig.gamepad.state().connection, Phase::Stopped);

    // 超时后显示保守提示（「无法确认」）。
    wait(&rig, "保守提示", || window.seen("ask"));
    assert!(window.descriptions.lock().unwrap()[0].contains("无法确认"));
}

/// 评论 4 反例 4：有未保存改动且设备松键未确认时，先选「返回」保留改动与连接，再退出两种提醒都出现。
#[test]
fn unsaved_and_unconfirmed_release_shows_both_prompts_and_return_keeps_connection() {
    let rig = Rig::new();
    let shell = Arc::new(Shell::new(rig.gamepad.clone()));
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

/// Issue #48 A1：Asking / Closing 期间硬拒绝新连接、接管、非中立提交与弹框，仅保留急停。
#[test]
fn asking_and_closing_gate_device_lifecycle_while_allowing_estop() {
    let rig = Rig::new();
    let shell = Arc::new(Shell::new(rig.gamepad.clone()));
    let mut page = rig.connect(Mode::Gamepad);
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);

    let window = FakeWindow::responding(&shell, epoch, 2, true, Some("不保存并退出"));
    window.hold_ask.store(true, Ordering::SeqCst);
    window.unanswered.store(true, Ordering::SeqCst);
    shell.close_requested(window.clone());
    wait(&rig, "进入 Asking", || window.seen("ask"));

    // Asking 期间全部拒绝，非法载荷仍触发清键并返回 Invalid，急停仍可用。
    assert_eq!(
        shell.gamepad_connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert_eq!(shell.gamepad_set_mode(Mode::Pointer), Err("closing"));
    assert_eq!(shell.gamepad_host("wake"), Err("closing"));
    assert_eq!(shell.gamepad_begin_modal(), Err("closing"));
    assert!(shell.gamepad_attach().attachment.is_none());
    let non_neutral = page.snapshot(&["a"], &[]);
    assert_eq!(
        refused(shell.gamepad_submit(non_neutral)),
        Rejection::Operating
    );
    let mut bad = page.snapshot(&[], &[]);
    bad["sticks"]["left"]["x"] = Value::Null;
    assert_eq!(refused(shell.gamepad_submit(bad)), Rejection::Invalid);

    // 卡写后放行 Asking 进入 Closing（停在 warn_not_released），继续验证 Closing 门禁。
    rig.link().inject(Injection::Block(ms(60_000)));
    window.hold_ask.store(false, Ordering::SeqCst);
    wait(&rig, "进入 Closing 断电提醒", || window.seen("warn"));
    assert_eq!(
        shell.gamepad_connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert_eq!(shell.gamepad_begin_modal(), Err("closing"));
    assert!(shell.gamepad_attach().attachment.is_none());

    window.unanswered.store(false, Ordering::SeqCst);
    wait(&rig, "销毁", || window.seen("destroy"));
}

/// 正在连接时关窗并选返回，立即弹出提示且不强行断开连接。
#[test]
fn closing_while_connecting_asks_at_once() {
    let rig = Rig::new();
    let shell = Arc::new(Shell::new(rig.gamepad.clone()));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, true);
    rig.bench.hold.store(true, Ordering::SeqCst);
    rig.gamepad
        .connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad)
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

/// 窗口没能关掉时可以再试。
#[test]
fn a_failed_close_can_be_retried() {
    let rig = Rig::new();
    let shell = Arc::new(Shell::new(rig.gamepad.clone()));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);
    let mut window = FakeWindow::responding(&shell, epoch, 2, false, None);
    window.closes = false;
    let closes = || window.log.lock().unwrap().len();
    shell.close_requested(window.clone());
    wait(&rig, "再次关闭", || {
        shell.close_requested(window.clone());
        closes() >= 2
    });
}

/// 重新载入时旧界面来不及松键，新界面也可能一直载入不完。
#[test]
fn a_page_load_releases_everything() {
    let rig = Rig::new();
    let shell = Shell::new(rig.gamepad.clone());
    holding(&rig);
    shell.page_started();
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert_eq!(rig.gamepad.state().connection, Phase::Connected);
}

#[test]
fn leaving_without_a_window_releases_and_surfaces_unconfirmed() {
    let rig = Rig::new();
    let shell = Shell::new(rig.gamepad.clone());
    holding(&rig);
    let warned = AtomicUsize::new(0);
    let release = rig.during(|| shell.exit_with(|_| void_inc(&warned)));
    assert_eq!(release, Some(Release::FirmwareProcessed));
    assert_eq!(warned.load(Ordering::SeqCst), 0);
    rig.advance(LAG);
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Disconnected);
    assert_eq!(view.release.unwrap().result, Release::FirmwareProcessed);
    assert!(rig.is_neutral() && !rig.link().is_open());

    // 未确认松键时，`exit()` 与 `exit_with()` 不丢弃结果且提醒一次，不重复提醒。
    let rig2 = Rig::new();
    let shell2 = Arc::new(Shell::new(rig2.gamepad.clone()));
    holding(&rig2);
    rig2.link().inject(Injection::Unplug);
    rig2.until("断线", |v| v.connection == Phase::Disconnected);
    let warned2 = AtomicUsize::new(0);
    assert_eq!(
        shell2.exit_with(|_| void_inc(&warned2)),
        Some(Release::Unconfirmed)
    );
    assert_eq!(warned2.load(Ordering::SeqCst), 1);
    assert_eq!(
        shell2.exit_with(|_| void_inc(&warned2)),
        Some(Release::Unconfirmed)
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

/// 按哪个就是哪个：急停之后须重新连接，断开只是断开。
#[test]
fn the_stop_and_disconnect_buttons_are_not_swapped() {
    for (emergency, phase, cause) in [
        (true, Phase::Stopped, EndCause::EmergencyStop),
        (false, Phase::Disconnected, EndCause::Disconnect),
    ] {
        let rig = Rig::new();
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
