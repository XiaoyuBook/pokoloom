//! 用彩条和注入的故障驱动真实的采集线程，不接触本机设备。

use input_port::easycon::sim::{Injection as EasyFault, SimEasyCon};
use input_port::port::{ConnectError, InputPort, ManualGrant, SharedOptions};
use input_port::sim::{Injection, SimLink};
use pokoloom_desktop::capture::{
    Backend, Capture, Listing, Phase, SourceKind, SystemBackend, Target, View, Wanted,
};
use pokoloom_desktop::gamepad::{self, DeviceKind, EndCause, Gamepad, Mode, Release};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use video_hub::synthetic::{Fault, SyntheticSource};
use video_hub::{CaptureCancellation, CaptureSource, RawFrame, VideoError};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// 记录打开着的设备数，释放后才减一。
struct Counted(SyntheticSource, Arc<AtomicUsize>);
impl CaptureSource for Counted {
    fn cancellation(&self) -> Option<CaptureCancellation> {
        self.0.cancellation()
    }
    fn next_frame(&mut self, timeout_ms: u64) -> Result<Arc<RawFrame>, VideoError> {
        self.0.next_frame(timeout_ms)
    }
    fn stop(&mut self, timeout_ms: u64) -> Result<(), VideoError> {
        self.0.stop(timeout_ms)
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        // 真实设备释放得慢。
        thread::sleep(ms(40));
        self.1.fetch_sub(1, SeqCst);
    }
}
/// 卡死的驱动：出过几帧之后不再返回，取消和停止都不理会，设备也就一直占着。
struct Stubborn(SyntheticSource, Arc<AtomicBool>);
impl CaptureSource for Stubborn {
    fn next_frame(&mut self, timeout_ms: u64) -> Result<Arc<RawFrame>, VideoError> {
        if self.0.next_frame(1000)?.frame_seq < 5 {
            return self.0.next_frame(timeout_ms);
        }
        while self.1.load(SeqCst) {
            thread::sleep(ms(5));
        }
        Err(VideoError::SourceLost)
    }
    fn stop(&mut self, _: u64) -> Result<(), VideoError> {
        Ok(())
    }
}
/// 采集时刻早就过去的画面。
struct Late(SyntheticSource, u64);
impl CaptureSource for Late {
    fn cancellation(&self) -> Option<CaptureCancellation> {
        self.0.cancellation()
    }
    fn next_frame(&mut self, timeout_ms: u64) -> Result<Arc<RawFrame>, VideoError> {
        let mut frame = (*self.0.next_frame(timeout_ms)?).clone();
        frame.captured_at_ms = video_hub::monotonic_ms().saturating_sub(self.1);
        Ok(Arc::new(frame))
    }
    fn stop(&mut self, timeout_ms: u64) -> Result<(), VideoError> {
        self.0.stop(timeout_ms)
    }
}
#[derive(Clone, Default)]
struct Bench {
    /// 为真时打开的是卡死的驱动，改回假之后才放开。
    stubborn: Arc<AtomicBool>,
    /// 画面交出来时已经过去的毫秒数。
    late: Arc<AtomicUsize>,
    fault: Arc<Mutex<Fault>>,
    refuse: Arc<Mutex<Option<VideoError>>>,
    hold: Arc<AtomicBool>,
    /// 打开要用的毫秒数。
    delay: Arc<AtomicUsize>,
    /// 进入过驱动。
    entered: Arc<AtomicBool>,
    open: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}
impl Backend for Bench {
    fn list(&self) -> Vec<Listing> {
        let card = |name: &str| (name.to_owned(), Target::MediaFoundation(name.to_owned()));
        vec![
            Listing {
                kind: SourceKind::ObsWindow,
                found: Err(VideoError::SourceLost),
            },
            Listing {
                kind: SourceKind::MediaFoundation,
                found: Ok(vec![card("秘密设备甲"), card("秘密设备乙")]),
            },
            Listing {
                kind: SourceKind::TestPattern,
                found: Ok(vec![(String::new(), Target::TestPattern)]),
            },
        ]
    }
    fn open(&self, _: &Target) -> Result<Box<dyn CaptureSource>, VideoError> {
        self.entered.store(true, SeqCst);
        thread::sleep(ms(self.delay.load(SeqCst) as u64));
        while self.hold.load(SeqCst) {
            thread::sleep(ms(1));
        }
        if let Some(error) = self.refuse.lock().unwrap().clone() {
            return Err(error);
        }
        let fault = *self.fault.lock().unwrap();
        let bars = SyntheticSource::color_bars("test", 1, 320, 180, 60, fault)?;
        if self.stubborn.load(SeqCst) {
            return Ok(Box::new(Stubborn(bars, self.stubborn.clone())));
        }
        let late = self.late.load(SeqCst);
        if late > 0 {
            return Ok(Box::new(Late(bars, late as u64)));
        }
        let open = self.open.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(open, SeqCst);
        Ok(Box::new(Counted(bars, self.open.clone())))
    }
}
struct Rig {
    bench: Bench,
    capture: Capture,
    views: Arc<Mutex<Vec<View>>>,
}
impl Rig {
    fn new() -> Self {
        let bench = Bench::default();
        let views: Arc<Mutex<Vec<View>>> = Arc::default();
        let log = views.clone();
        let capture = Capture::new(bench.clone(), move |view| log.lock().unwrap().push(*view));
        Self {
            bench,
            capture,
            views,
        }
    }
    fn start(&self) -> u64 {
        self.start_from(1, 0)
    }
    fn start_from(&self, group: usize, item: usize) -> u64 {
        let groups = self.capture.sources();
        let id = groups[group].items[item].id;
        self.capture.start(id).unwrap().generation
    }
    fn until_unreleased(&self) {
        let start = Instant::now();
        while !self.capture.state().unreleased {
            assert!(start.elapsed() < ms(3000), "没有提醒设备没释放");
            thread::sleep(ms(2));
        }
    }
    fn until(&self, phase: Phase) -> View {
        let start = Instant::now();
        loop {
            let view = self.capture.state();
            if view.phase == phase {
                return view;
            }
            assert!(start.elapsed() < ms(12_000), "没有等到 {phase:?}：{view:?}");
            thread::sleep(ms(2));
        }
    }
    fn ask(&self, generation: u64, after: u64) -> mpsc::Receiver<Vec<u8>> {
        let (send, receive) = mpsc::channel();
        let wanted = Wanted {
            generation,
            after,
            edge: 480,
        };
        self.capture.request(wanted, move |frame| {
            let _ = send.send(frame);
        });
        receive
    }
    /// 一直取到新画面为止。
    fn frame(&self, generation: u64, after: u64) -> Frame {
        let start = Instant::now();
        loop {
            let bytes = self.ask(generation, after).recv_timeout(ms(1000)).unwrap();
            if !bytes.is_empty() {
                return Frame::of(&bytes);
            }
            assert!(start.elapsed() < ms(5000), "没有画面");
        }
    }
}
struct Frame {
    seq: u64,
    age: u32,
    size: (u32, u32),
}
impl Frame {
    fn of(bytes: &[u8]) -> Self {
        let field = |i: usize| u32::from_le_bytes(bytes[i * 4..][..4].try_into().unwrap());
        assert_eq!(bytes[16..18], [0xff, 0xd8], "头之后是 JPEG");
        Self {
            seq: field(0).into(),
            age: field(1),
            size: (field(2), field(3)),
        }
    }
}

#[test]
fn frames_are_always_the_latest_and_never_queue_up() {
    let rig = Rig::new();
    let generation = rig.start();
    assert_eq!(
        rig.until(Phase::Live).source,
        Some(SourceKind::MediaFoundation)
    );
    let first = rig.frame(generation, 0);
    assert_eq!(first.size, (320, 180));
    let second = rig.frame(generation, first.seq);
    assert!(second.seq > first.seq);
    // 界面卡了一会儿：下一次直接拿到新画面，中间的都不补。
    thread::sleep(ms(400));
    let third = rig.frame(generation, second.seq);
    assert!(third.seq >= second.seq + 10, "{} {}", second.seq, third.seq);
    assert!(third.age < 200, "{}", third.age);
    // 停止观看期间不编码，恢复后不会先看到停止前留下的旧画面。
    thread::sleep(ms(800));
    let encoded = rig.capture.encoded();
    assert!(encoded > 0);
    thread::sleep(ms(400));
    assert_eq!(rig.capture.encoded(), encoded);
    let back = rig.frame(generation, 0);
    assert!(back.age < 200, "{}", back.age);
    assert!(back.seq > third.seq + 30);
    assert!(rig.capture.shut_down());
}

/// 没有画面、来源断开、窗口关闭各有原因，结束后设备已释放。
#[test]
fn faults_are_named_and_release_the_device() {
    let rig = Rig::new();
    *rig.bench.fault.lock().unwrap() = Fault::NoFramesAfter(5);
    let generation = rig.start();
    rig.until(Phase::Stalled);
    let request = rig.ask(generation, 5);
    assert!(request.recv_timeout(ms(500)).unwrap().is_empty());
    assert_eq!(rig.until(Phase::Failed).error, Some("frames_stopped"));
    assert!(rig.capture.shut_down());
    assert_eq!(rig.bench.open.load(SeqCst), 0);

    *rig.bench.fault.lock().unwrap() = Fault::DisconnectAfter(20);
    rig.start();
    assert_eq!(rig.until(Phase::Failed).error, Some("source_lost"));
    // 已经报告中断，但设备还在释放。
    assert!(rig.capture.shut_down());
    assert_eq!(rig.bench.open.load(SeqCst), 0);
    *rig.bench.fault.lock().unwrap() = Fault::DisconnectAfter(0);
    rig.start();
    let error = rig.until(Phase::Failed).error;
    assert_eq!(error, Some("capture_device_unavailable"));
    for (error, code) in [
        (VideoError::WindowMinimized, "window_minimized"),
        (VideoError::WindowClosed, "window_closed"),
        (
            VideoError::Backend("忙".into()),
            "capture_device_unavailable",
        ),
    ] {
        *rig.bench.refuse.lock().unwrap() = Some(error);
        rig.start();
        assert_eq!(rig.until(Phase::Failed).error, Some(code));
    }
    // 关掉失败提示。
    rig.capture.stop();
    let view = rig.capture.state();
    assert_eq!((view.phase, view.error), (Phase::Idle, None));
}

/// 驱动不理会取帧时限：状态仍如实变化，请求立刻有答复，停止后设备释放。
#[test]
fn a_blocked_driver_is_reported_and_can_be_stopped() {
    let rig = Rig::new();
    *rig.bench.fault.lock().unwrap() = Fault::StallAfter(5);
    let generation = rig.start();
    rig.until(Phase::Stalled);
    let start = Instant::now();
    rig.ask(generation, 5).recv_timeout(ms(500)).unwrap();
    rig.capture.stop();
    assert!(start.elapsed() < ms(500));
    rig.until(Phase::Idle);
    assert_eq!(rig.bench.open.load(SeqCst), 0);
}

/// 设备没有及时释放时一定要告诉用户，不论是用户停的还是先出了故障；故障原因也不能丢。
/// 之后同一台设备重新出画面，才不再提醒。退出不会一直等，第二次更不会重复等。
#[test]
fn a_device_that_is_not_released_is_always_reported() {
    for stop_first in [true, false] {
        let rig = Rig::new();
        rig.bench.stubborn.store(true, SeqCst);
        rig.start();
        rig.until(Phase::Live);
        let error = if stop_first {
            rig.capture.stop();
            None
        } else {
            assert_eq!(rig.until(Phase::Failed).error, Some("frames_stopped"));
            Some("frames_stopped")
        };
        rig.until_unreleased();
        let view = rig.capture.state();
        let phase = if stop_first {
            Phase::Idle
        } else {
            Phase::Failed
        };
        assert_eq!((rig.until(phase).error, view.error), (error, error));
        // 推送给页面的最后一份也带着它。
        assert!(rig.views.lock().unwrap().last().unwrap().unreleased);

        rig.bench.stubborn.store(false, SeqCst);
        // 切到另一台设备 B 正常出图，A 未释放的提醒仍保留，直到设备 A 重新出图才清除。
        let groups = rig.capture.sources();
        rig.capture.start(groups[1].items[1].id).unwrap();
        assert!(
            rig.until(Phase::Live).unreleased,
            "来源 A 未释放时切到来源 B，unreleased 须继续为 true"
        );
        rig.start();
        assert!(
            rig.capture.state().unreleased,
            "还没重新打开，不能说已经好了"
        );
        assert!(!rig.until(Phase::Live).unreleased);
        assert!(rig.capture.shut_down());
    }
}

/// 只有同一台设备重新出画面才算放开了：换别的设备、重新打开但没有画面都不算。
#[test]
fn only_a_picture_from_the_same_device_clears_the_reminder() {
    let rig = Rig::new();
    rig.bench.stubborn.store(true, SeqCst);
    rig.start_from(1, 0);
    rig.until(Phase::Live);
    rig.capture.stop();
    rig.until_unreleased();
    rig.bench.stubborn.store(false, SeqCst);
    // 另一台正常出画面。
    rig.start_from(1, 1);
    assert!(rig.until(Phase::Live).unreleased);
    // 原来那台打开了，但一直没有画面。
    *rig.bench.fault.lock().unwrap() = Fault::NoFramesAfter(0);
    rig.start_from(1, 0);
    assert!(rig.until(Phase::Waiting).unreleased);
    assert!(rig.until(Phase::Stalled).unreleased);
    *rig.bench.fault.lock().unwrap() = Fault::None;
    rig.start_from(1, 0);
    assert!(!rig.until(Phase::Live).unreleased);
}

/// 窗口可以同时被多个程序采集，测试画面不占设备，没释放都不必提醒。
#[test]
fn only_exclusive_devices_are_worth_a_reminder() {
    use SourceKind::{DirectShow, MediaFoundation, ObsWindow, TestPattern};
    let exclusive = [ObsWindow, MediaFoundation, DirectShow, TestPattern].map(|k| k.is_exclusive());
    assert_eq!(exclusive, [false, true, true, false]);
    let rig = Rig::new();
    rig.bench.stubborn.store(true, SeqCst);
    rig.start_from(2, 0);
    rig.until(Phase::Live);
    rig.capture.stop();
    rig.until(Phase::Idle);
    assert!(!rig.capture.state().unreleased);
    rig.bench.stubborn.store(false, SeqCst);
}

/// 打开设备超时后，打开它的线程还在驱动里，设备同样可能被本软件占着。
#[test]
fn an_open_that_times_out_may_still_hold_the_device() {
    let rig = Rig::new();
    let error = VideoError::Backend("打开视频源超时或线程已退出".into());
    *rig.bench.refuse.lock().unwrap() = Some(error);
    rig.start();
    let view = rig.until(Phase::Failed);
    assert!(!view.unreleased, "很快就失败的不算超时");
    rig.bench.hold.store(true, SeqCst);
    rig.start();
    thread::sleep(ms(5100));
    rig.bench.hold.store(false, SeqCst);
    let view = rig.until(Phase::Failed);
    assert_eq!(view.error, Some("capture_open_timeout"));
    assert!(view.unreleased);
}

/// 只能按用时区分超时，时限是 5 秒。没到时限的失败不算；到了时限的一律当作超时，
/// 驱动其实已经给出普通错误也一样，宁可多提醒。
#[test]
fn a_failed_open_counts_as_a_timeout_only_from_the_limit_on() {
    let check = |delay: u64, error, unreleased| {
        let rig = Rig::new();
        rig.bench.delay.store(delay as usize, SeqCst);
        *rig.bench.refuse.lock().unwrap() = Some(VideoError::SourceLost);
        rig.start();
        let view = rig.until(Phase::Failed);
        assert_eq!(
            (view.error, view.unreleased),
            (Some(error), unreleased),
            "{delay}"
        );
    };
    thread::scope(|scope| {
        scope.spawn(|| check(4_500, "capture_device_unavailable", false));
        scope.spawn(|| check(5_000, "capture_open_timeout", true));
    });
}

/// 打开卡住时退出，等到时限为止；再次调用立即返回。之后又开始过，就重新等。
#[test]
fn shutting_down_twice_waits_once() {
    let rig = Rig::new();
    rig.bench.hold.store(true, SeqCst);
    let shut = || {
        let start = Instant::now();
        assert!(!rig.capture.shut_down());
        start.elapsed()
    };
    rig.start();
    while !rig.bench.entered.load(SeqCst) {
        thread::sleep(ms(1));
    }
    assert!(shut() >= ms(1900));
    assert!(shut() < ms(200));
    rig.start();
    assert!(shut() >= ms(1900));
    rig.bench.hold.store(false, SeqCst);
    let start = Instant::now();
    while !rig.capture.shut_down() {
        assert!(start.elapsed() < ms(5000));
    }
}

/// 页面靠这个时间判断是不是旧画面。
#[test]
fn frames_carry_how_old_they_are() {
    // 时钟从进程启动算起，太早就没有「700 毫秒前」。
    while video_hub::monotonic_ms() < 1000 {
        thread::sleep(ms(20));
    }
    let rig = Rig::new();
    rig.bench.late.store(700, SeqCst);
    let generation = rig.start();
    rig.until(Phase::Live);
    let age = rig.frame(generation, 0).age;
    assert!((700..1500).contains(&age), "{age}");
}

#[test]
fn requests_are_answered_exactly_once() {
    let rig = Rig::new();
    let nothing = |r: mpsc::Receiver<Vec<u8>>| assert!(r.recv_timeout(ms(500)).unwrap().is_empty());
    nothing(rig.ask(0, 0));
    rig.bench.hold.store(true, SeqCst);
    let generation = rig.start();
    // 打开设备期间的请求先留着，被新请求顶掉的立刻答复。
    let first = rig.ask(generation, 0);
    let second = rig.ask(generation, 0);
    nothing(first);
    nothing(rig.ask(generation + 1, 0));
    rig.capture.stop();
    assert_eq!(rig.capture.state().phase, Phase::Stopping);
    rig.bench.hold.store(false, SeqCst);
    nothing(second);
    rig.until(Phase::Idle);
    assert_eq!(rig.bench.open.load(SeqCst), 0);
}

/// 不先停止，直接换来源：旧设备让出后新来源照常出画面，旧来源的请求不会拿到新画面。
#[test]
fn starting_another_source_replaces_the_current_one() {
    let rig = Rig::new();
    let first = rig.start();
    rig.until(Phase::Live);
    rig.frame(first, 0);
    let second = rig.start();
    assert_eq!(rig.capture.state().phase, Phase::Opening);
    rig.until(Phase::Live);
    rig.frame(second, 0);
    let stale = rig.ask(first, 0).recv_timeout(ms(500)).unwrap();
    assert!(stale.is_empty());
    assert_eq!(rig.bench.open.load(SeqCst), 1);
    assert!(rig.capture.shut_down());
}

/// 随机交错开始、换来源、停止、请求和故障：驱动正常时，同一时刻最多打开一台设备，最后全部释放，
/// 状态版本只增不减，推送里没有设备名。
#[test]
fn switching_never_holds_two_devices() {
    let rig = Rig::new();
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut pick = |n: u64| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random % n
    };
    for _ in 0..150 {
        let generation = rig.capture.state().generation;
        match pick(6) {
            0 | 1 => {
                let faults = [
                    Fault::None,
                    Fault::DisconnectAfter(1),
                    Fault::StallAfter(1),
                    Fault::NoFramesAfter(1),
                ];
                *rig.bench.fault.lock().unwrap() = faults[pick(4) as usize];
                rig.start();
            }
            2 => rig.capture.stop(),
            3 => drop(rig.capture.sources()),
            _ => {
                let answer = rig.ask(generation, 0);
                answer.recv_timeout(ms(3000)).expect("每个请求都有答复");
            }
        }
        thread::sleep(ms(pick(25)));
    }
    assert!(rig.capture.shut_down());
    assert_eq!(rig.bench.open.load(SeqCst), 0);
    assert_eq!(rig.bench.most.load(SeqCst), 1);
    assert_eq!(rig.capture.state().phase, Phase::Idle);
    let mut versions: Vec<_> = rig
        .views
        .lock()
        .unwrap()
        .iter()
        .map(|v| v.version)
        .collect();
    let pushed = versions.len();
    versions.sort_unstable();
    versions.dedup();
    assert_eq!(versions.len(), pushed, "每次变化只推送一次");
    let text = serde_json::to_string(&*rig.views.lock().unwrap()).unwrap();
    assert!(!text.contains("秘密"));
}

#[test]
fn sources_must_come_from_the_latest_listing() {
    let rig = Rig::new();
    let old = rig.capture.sources();
    assert!(old[0].failed && old[0].items.is_empty());
    assert_eq!(old[1].items[1].name, "秘密设备乙");
    rig.capture.sources();
    assert_eq!(
        rig.capture.start(old[1].items[0].id),
        Err("source_outdated")
    );
    assert_eq!(rig.capture.state().phase, Phase::Idle);
}

enum Board {
    Twinjoy(SimLink),
    Easycon(SimLink<SimEasyCon>),
}
impl gamepad::Backend for Board {
    fn ports(&self) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
    fn open(
        &self,
        kind: DeviceKind,
        _: &str,
        _: &input_port::port::Abort,
    ) -> Result<(InputPort, ManualGrant), ConnectError> {
        let options = SharedOptions {
            device: kind.board(),
            port: String::new(),
            automation: None,
        };
        match self {
            Self::Twinjoy(link) => {
                InputPort::connect_shared_with(options, link.transport(), link.clone())
            }
            Self::Easycon(link) => {
                InputPort::connect_shared_with(options, link.transport(), link.clone())
            }
        }
    }
}
/// 采集驱动卡死、打开设备卡死、界面不停地取画面时，TwinJoy 与伊机控（9600 慢速）急停都在时限内完成。
#[test]
fn a_blocked_picture_never_delays_the_emergency_stop() {
    for easycon in [false, true] {
        for hang_while_opening in [false, true] {
            let rig = Rig::new();
            *rig.bench.fault.lock().unwrap() = Fault::StallAfter(5);
            rig.bench.hold.store(hang_while_opening, SeqCst);
            let generation = rig.start();
            if !hang_while_opening {
                rig.until(Phase::Stalled);
            }
            let (kind, expected, limit, pad, cleanup): (_, _, _, _, Box<dyn FnOnce()>) = if easycon
            {
                let link = SimLink::realtime_with(SimEasyCon::new(9_600, ms(15)));
                let pad = Gamepad::new(Board::Easycon(link.clone()), |_| {});
                (
                    DeviceKind::Easycon,
                    Release::HostWritten,
                    ms(1500),
                    pad,
                    Box::new(move || link.inject(EasyFault::Unplug)),
                )
            } else {
                let link = SimLink::realtime(ms(15));
                let pad = Gamepad::new(Board::Twinjoy(link.clone()), |_| {});
                (
                    DeviceKind::Twinjoy,
                    Release::FirmwareProcessed,
                    ms(500),
                    pad,
                    Box::new(move || link.inject(Injection::Unplug)),
                )
            };
            pad.connect(kind, String::new(), Mode::Gamepad).unwrap();
            while pad.state().connection == gamepad::Phase::Connecting {
                thread::sleep(ms(1));
            }
            let done = AtomicBool::new(false);
            thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        while !done.load(SeqCst) {
                            drop(rig.ask(generation, 5));
                        }
                    });
                }
                thread::sleep(ms(50));
                let start = Instant::now();
                pad.request_end(EndCause::EmergencyStop);
                let sent = start.elapsed();
                let result = pad.ended();
                let took = start.elapsed();
                done.store(true, SeqCst);
                assert_eq!(result, Some(expected), "easycon={easycon}");
                assert!(
                    sent < ms(20) && took < limit,
                    "easycon={easycon} sent={sent:?} took={took:?}"
                );
            });
            cleanup();
            rig.bench.hold.store(false, SeqCst);
            assert!(rig.capture.shut_down());
        }
    }
}

/// 1080p30、细节丰富的画面，每帧约 200 KB。轮流给出十张，压缩耗时和大小接近真实画面。
struct Detailed(SyntheticSource, Vec<Arc<Vec<u8>>>);
impl Detailed {
    fn new() -> Self {
        let mut random = 1_u32;
        let picture = |n: u32| {
            let mut pixels = Vec::with_capacity(1920 * 1080 * 4);
            for i in 0..1920 * 1080_u32 {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                let (x, y) = (i % 1920, i / 1920);
                let texture = ((x + n * 20) / 8) ^ (y / 8);
                let grain = random % 48;
                pixels
                    .extend([texture + grain, y / 5 + grain, x / 8 + grain, 255].map(|v| v as u8));
            }
            Arc::new(pixels)
        };
        let bars = SyntheticSource::color_bars("detailed", 1, 1920, 1080, 30, Fault::None);
        Self(bars.unwrap(), (0..10).map(picture).collect())
    }
}
impl CaptureSource for Detailed {
    fn cancellation(&self) -> Option<CaptureCancellation> {
        self.0.cancellation()
    }
    fn next_frame(&mut self, timeout_ms: u64) -> Result<Arc<RawFrame>, VideoError> {
        let mut frame = (*self.0.next_frame(timeout_ms)?).clone();
        frame.bytes = self.1[frame.frame_seq as usize % self.1.len()].clone();
        Ok(Arc::new(frame))
    }
    fn stop(&mut self, timeout_ms: u64) -> Result<(), VideoError> {
        self.0.stop(timeout_ms)
    }
}

/// 1080p30 从采集到交付的耗时。运行：`cargo test --release --test capture -- --ignored --nocapture`
#[test]
#[ignore = "性能测量，不检查结果"]
fn measure_1080p30() {
    struct Pictures(bool);
    impl Backend for Pictures {
        fn list(&self) -> Vec<Listing> {
            vec![Listing {
                kind: SourceKind::TestPattern,
                found: Ok(vec![(String::new(), Target::TestPattern)]),
            }]
        }
        fn open(&self, target: &Target) -> Result<Box<dyn CaptureSource>, VideoError> {
            if self.0 {
                return Ok(Box::new(Detailed::new()));
            }
            SystemBackend.open(target)
        }
    }
    for (name, detailed) in [("彩条", false), ("细节丰富", true)] {
        let capture = Capture::new(Pictures(detailed), |_| {});
        let source = capture.sources()[0].items[0].id;
        let generation = capture.start(source).unwrap().generation;
        let (mut ages, mut bytes, mut after) = (Vec::new(), 0, 0);
        let mut start = Instant::now();
        while ages.len() < 300 {
            let (send, receive) = mpsc::channel();
            let wanted = Wanted {
                generation,
                after,
                edge: 1280,
            };
            capture.request(wanted, move |frame| send.send(frame).unwrap());
            let frame = receive.recv().unwrap();
            if frame.is_empty() {
                continue;
            }
            if after == 0 {
                start = Instant::now();
            }
            after = Frame::of(&frame).seq;
            ages.push(Frame::of(&frame).age);
            bytes += frame.len();
        }
        let fps = (ages.len() - 1) as f64 / start.elapsed().as_secs_f64();
        ages.sort_unstable();
        println!(
            "{name}：{fps:.1} 帧/秒，采集到交付中位 {} ms，95 分位 {} ms，平均每帧 {} 字节",
            ages[150],
            ages[285],
            bytes / ages.len()
        );
        assert!(capture.shut_down());
    }
}
