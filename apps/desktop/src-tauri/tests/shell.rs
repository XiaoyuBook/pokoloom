//! 弹框、关闭握手、门禁、重新载入和退出的先后顺序。窗口和对话框是假的，手柄走真实链路，见 `rig`。

mod rig;

use input_port::policy::PlaceTap;
use input_port::port::Error as PortError;
use input_port::sim::{Injection, Observed};
use pokoloom_desktop::capture::{self, Capture};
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
use video_hub::synthetic::{Fault, SyntheticSource};
use video_hub::{CaptureCancellation, CaptureSource, RawFrame, VideoError};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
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
fn shell_with(rig: &Rig, capture: &Capture) -> Shell {
    Shell::new(rig.gamepad.clone(), capture.clone())
}
fn shell_with_timeout(rig: &Rig, capture: &Capture, timeout: Duration) -> Shell {
    Shell::with_close_check_timeout(rig.gamepad.clone(), capture.clone(), timeout)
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
}
fn json(outcome: impl serde::Serialize) -> Value {
    serde_json::to_value(outcome).unwrap()
}

/// P0/A1：自动施工占用端口期间，任何系统文件框都必须以 `device_occupied` 拒绝弹出。
#[test]
fn automation_occupation_blocks_all_system_dialogs() {
    let rig = Rig::with_automation();
    let shell = shell_with(&rig, &bars());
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
    let shell = shell_with(&rig, &bars());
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

type AskObserver = Arc<dyn Fn() + Send + Sync>;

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
    fn warn_not_released(&self) {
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
    let rig = Rig::new();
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

/// Issue #48 A1 & PR #43 P1：Asking / Closing 期间硬拒绝新连接、接管、非中立提交、弹框、自动施工与启动采集，仅保留急停。
#[test]
fn asking_and_closing_gate_device_lifecycle_while_allowing_estop() {
    let rig = Rig::with_automation();
    let capture = bars();
    let source = capture.sources()[0].items[0].id;
    let shell = Arc::new(shell_with(&rig, &capture));
    let mut page = rig.connect(Mode::Pointer);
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
    assert_eq!(shell.capture_start(source), Err("closing"));
    assert_eq!(
        rig.gamepad.acquire_automation().map(drop),
        Err(PortError::Busy)
    );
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
    assert_eq!(shell.capture_start(source), Err("closing"));
    assert!(shell.gamepad_attach().attachment.is_none());

    window.unanswered.store(false, Ordering::SeqCst);
    wait(&rig, "销毁", || window.seen("destroy"));
}

/// 正在连接时关窗并选返回，立即弹出提示且不强行断开连接。
#[test]
fn closing_while_connecting_asks_at_once() {
    let rig = Rig::new();
    let shell = Arc::new(shell_with(&rig, &bars()));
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

/// 重新载入时旧界面来不及松键，新界面也可能一直载入不完。
#[test]
fn a_page_load_releases_everything() {
    let rig = Rig::new();
    let shell = shell_with(&rig, &bars());
    holding(&rig);
    shell.page_started();
    rig.advance(LAG);
    assert!(rig.is_neutral());
    assert_eq!(rig.gamepad.state().connection, Phase::Connected);
}

/// 松键优先于释放采集设备：等用户断电期间，画面还在。窗口消失之前两者都已放开。
#[test]
fn closing_releases_the_capture_device_after_the_buttons() {
    let rig = Rig::new();
    let capture = watching();
    let shell = Arc::new(shell_with(&rig, &capture));
    let epoch = shell.begin_close_session();
    shell.set_unsaved(epoch, 1, false);
    holding(&rig);
    rig.link().inject(Injection::Block(ms(60_000)));
    let window = FakeWindow::responding(&shell, epoch, 2, false, None);
    window.unanswered.store(true, Ordering::SeqCst);
    shell.close_requested(window.clone());
    wait(&rig, "断电提醒", || window.seen("warn"));
    assert_eq!(capture.state().phase, capture::Phase::Live);
    window.unanswered.store(false, Ordering::SeqCst);
    wait(&rig, "关闭", || window.seen("destroy"));
    assert_eq!(capture.state().phase, capture::Phase::Idle);
}

#[test]
fn leaving_without_a_window_releases_and_surfaces_unconfirmed() {
    let rig = Rig::new();
    let capture = watching();
    let shell = shell_with(&rig, &capture);
    holding(&rig);
    let warned = AtomicUsize::new(0);
    let release = rig.during(|| shell.exit_with(|_| void_inc(&warned)));
    assert_eq!(release, Some(Release::FirmwareProcessed));
    assert_eq!(warned.load(Ordering::SeqCst), 0);
    assert_eq!(capture.state().phase, capture::Phase::Idle);
    rig.advance(LAG);
    let view = rig.gamepad.state();
    assert_eq!(view.connection, Phase::Disconnected);
    assert_eq!(view.release.unwrap().result, Release::FirmwareProcessed);
    assert!(rig.is_neutral() && !rig.link().is_open());

    // 未确认松键时，`exit()` 与 `exit_with()` 不丢弃结果且提醒一次，不重复提醒。
    let rig2 = Rig::new();
    let shell2 = Arc::new(shell_with(&rig2, &bars()));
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

/// 松键卡住时，采集设备要等它有了结果才释放，不能抢在前面。
#[test]
fn leaving_waits_for_the_buttons_before_touching_the_capture_device() {
    let rig = Rig::new();
    let capture = watching();
    let shell = shell_with(&rig, &capture);
    holding(&rig);
    rig.link().inject(Injection::Block(ms(60_000)));
    thread::scope(|scope| {
        let leaving = scope.spawn(|| shell.exit());
        while rig.gamepad.state().connection == Phase::Connected {
            assert_eq!(capture.state().phase, capture::Phase::Live);
            thread::sleep(ms(5));
        }
        leaving.join().unwrap();
    });
    assert_eq!(capture.state().phase, capture::Phase::Idle);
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

/// PR #43 P1 最小反例：关窗完成松键后、等待采集释放期间，不得重新打开手柄或采集，
/// 急停仍立即可用，且 destroy 失败后门禁恢复并允许重试关闭。
#[test]
fn closing_while_capture_releases_blocks_reopen_and_recovers_on_failed_destroy() {
    let rig = Rig::new();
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
    let mut page = rig.connect(Mode::Gamepad);
    let held = page.snapshot(&["a"], &[]);
    assert_eq!(
        rig.gamepad.submit(held),
        pokoloom_desktop::gamepad::Submitted::Accepted
    );
    rig.advance(LAG);
    assert_eq!(rig.pad().keys, [0, 2]);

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

    // 并发注入 connect / attach / submit / capture_start：全部受关闭门禁拦截，无新设备打开。
    assert_eq!(
        shell.gamepad_connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad),
        Err("closing")
    );
    assert!(shell.gamepad_attach().attachment.is_none());
    let non_neutral = page.snapshot(&["b"], &[]);
    assert_ne!(
        shell.gamepad_submit(non_neutral),
        pokoloom_desktop::gamepad::Submitted::Accepted
    );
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
        let rig = Rig::with_automation();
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
    let rig = Rig::with_automation();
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
    let rig = Rig::with_automation();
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

/// PR #43 P3 最小反例：关窗提示期间暂停输入并让模拟开发板归中；选「返回」后 epoch 递增且可重新接管。
/// 若把 `suspend_input()` 换成空操作，本测试必须失败。
#[test]
fn close_prompt_suspends_input_and_increments_epoch_on_return() {
    for timeout_case in [false, true] {
        let rig = Rig::new();
        let shell = Arc::new(shell_with_timeout(&rig, &bars(), ms(60)));
        let mut page = rig.connect(Mode::Gamepad);
        let id = page.lock();
        let held = page.snapshot(&["a"], &[(id, "zl", 600_000)]);
        assert_eq!(
            rig.gamepad.submit(held),
            pokoloom_desktop::gamepad::Submitted::Accepted
        );
        rig.advance(LAG);
        assert_eq!(rig.pad().keys, [0x20, 2]);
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

        // 提示弹出期间：模拟开发板必须已归中（含 600s 锁定），且处于 operating 封锁态。
        rig.advance(LAG);
        assert!(
            rig.is_neutral(),
            "timeout={timeout_case}: 提示期间模拟开发板未归中"
        );
        assert!(
            rig.gamepad.state().operating,
            "timeout={timeout_case}: 提示期间应暂停输入（operating=true）"
        );
        assert!(shell.gamepad_attach().attachment.is_none());

        // 选「返回」后：恢复操作，epoch 严格递增，旧凭据失效，重新接管后可正常操作。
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
            refused(shell.gamepad_submit(page.snapshot(&["a"], &[]))),
            Rejection::Detached
        );
        let mut resumed = rig.page();
        assert_eq!(
            shell.gamepad_submit(resumed.snapshot(&["b"], &[])),
            pokoloom_desktop::gamepad::Submitted::Accepted
        );
        rig.advance(LAG);
        assert_eq!(rig.pad().keys, [0, 1]);
    }
}
