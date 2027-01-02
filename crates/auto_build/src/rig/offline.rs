//! 合成 1080p 色块按串口实际按键切换，走正式采集、续提、识别与记录链路。
use super::*;
use crate::{
    cli::finish_site,
    record::{Header, Record},
    run::Site,
    sight::Memory,
};
use input_port::sim::{Injection, Key, Observed, SimLink};
use std::{
    fs::{self, File},
    path::PathBuf,
};
use video_hub::{FrameIntegrity, PixelFormat, PlaneLayout, VideoError};

// 每套装置都有独立的实时续提、采集与串口线程。避免并行创建十余套装置
// 挤掉 80 ms 按下观测窗口；装置内部仍全并发，沿用生产时限。
static DEVICE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq)]
enum View {
    Unknown,
    Held,
    Empty,
    Dialog,
    Human,
    Dots,
}
fn pixels(view: View) -> Arc<Vec<u8>> {
    let mut bytes = vec![255; 1920 * 1080 * 4];
    let mut paint = |x: usize, y: usize, w: usize, h: usize, rgb: [u8; 3]| {
        for j in y..y + h {
            for i in x..x + w {
                let p = (j * 1920 + i) * 4;
                bytes[p..p + 3].copy_from_slice(&rgb);
            }
        }
    };
    paint(730, 1022, 450, 36, [50; 3]);
    let yellow = [245, 225, 30];
    match view {
        View::Held | View::Empty => {
            paint(1000, 560, 160, 110, [218, 190, 213]);
            for x in [1000, 1130] {
                paint(x, 670, 30, 30, [110, 180, 220]);
            }
            if view == View::Held {
                paint(480 + 107 - 40, 903, 81, 55, yellow);
            }
        }
        View::Human => paint(760, 1030, 50, 20, [255; 3]),
        View::Dialog | View::Dots => {
            // 底部蓝色面板上提问的那行白字。
            paint(350, 880, 1210, 200, [62, 68, 182]);
            for k in 0..12 {
                paint(436 + 38 * k, 912 + 6 * (k % 5), 30, 6, [255; 3]);
                paint(440 + 38 * k + 4 * (k % 3), 912, 5, 36, [255; 3]);
            }
            if view == View::Dialog {
                paint(1410, 650, 100, 50, yellow);
            } else {
                for x in [1410, 1450, 1490] {
                    paint(x, 650, 2, 2, yellow);
                }
            }
        }
        View::Unknown => {}
    }
    Arc::new(bytes)
}
thread_local! {
    /// 画面来源给下一张画面定好的采集时刻，见 [`stamp`]。
    static STAMP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}
/// 画面来源在决定画什么之前调用：取现在的时刻，并让这张画面就标这个时刻。这样“标着某时刻
/// 之后的画面，画的一定是那时刻之后的世界”，不管画这一张花了多久、线程被搁了多久。
pub(crate) fn stamp() -> u64 {
    let at = monotonic_ms();
    STAMP.set(Some(at));
    at
}
fn frame(bytes: Arc<Vec<u8>>, seq: u64) -> RawFrame {
    RawFrame {
        source_id: "offline".into(),
        frame_id: seq,
        frame_seq: seq,
        video_generation: 1,
        captured_at_ms: STAMP.take().unwrap_or_else(monotonic_ms),
        width: 1920,
        height: 1080,
        pixel_format: PixelFormat::Rgba8,
        integrity: FrameIntegrity::Unverified,
        planes: vec![PlaneLayout {
            offset: 0,
            stride: 7680,
        }],
        bytes,
    }
}
fn calibration() -> Memory {
    let shot = |v| Shot::from_raw(&frame(pixels(v), 1)).unwrap();
    let mut m = Memory::default();
    m.learn_text("human", shot(View::Human).hint_text());
    m.learn_land(&shot(View::Dialog)).unwrap();
    m
}
struct Source<F> {
    seq: u64,
    next: F,
}
impl<F: FnMut() -> Result<RawFrame, VideoError> + Send> CaptureSource for Source<F> {
    fn next_frame(&mut self, timeout: u64) -> Result<Arc<RawFrame>, VideoError> {
        sleep(Duration::from_millis(timeout.min(40)));
        self.seq += 1;
        let mut raw = (self.next)()?;
        raw.frame_id = self.seq;
        raw.frame_seq = self.seq;
        Ok(Arc::new(raw))
    }
    fn stop(&mut self, _: u64) -> Result<(), VideoError> {
        Ok(())
    }
}
fn open(
    link: &SimLink,
    interrupt: &Interrupt,
    next: impl FnMut() -> Result<RawFrame, VideoError> + Send + 'static,
) -> (Pad, Eye) {
    let mut capture = VideoCapture::new(NonZeroUsize::new(4).unwrap(), 1, 60).unwrap();
    capture.start(Source { seq: 0, next }, 5000).unwrap();
    let mut eye = Eye::from_capture(capture);
    // 正式构造出来的必须是真实时钟。测试台里画面核对、写记录要多久看机器快慢，
    // 所以前态的年龄只算手柄脚本规定的时长，采到新画面归零；300 毫秒的界线不变。
    assert!(matches!(eye.clock, Clock::Real));
    eye.elapse(Some(0));
    first_picture(&mut eye);
    let pair = InputPort::connect_shared_strict_with("sim".into(), link.transport(), link.clone())
        .unwrap();
    let pad = Pad::from_port(pair, &mut eye, interrupt.clone()).unwrap();
    (pad, eye)
}
/// 等采集出第一张画面。测试机满载时采集线程过一秒才轮得上跑，那不是断流，不能算测试失败；
/// 出过画面之后，一秒没有新画面照旧算断流。
fn first_picture(eye: &mut Eye) {
    let start = Instant::now();
    while let Err(why) = eye.now() {
        assert!(
            why.contains("一秒内没有新画面") && start.elapsed() < Duration::from_secs(20),
            "{why}"
        );
    }
}
/// 第一张画面来得慢（满载时见过一秒多）不算断流。反例：只等一秒的测试台在这里就崩了，
/// `close_and_interrupt` 的子进程还没按键就退出。
#[test]
fn bench_waits_for_a_slow_first_picture() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let img = pixels(View::Held);
    let mut late = Some(Duration::from_millis(1600));
    let (pad, mut eye) = open(&link(), &Interrupt::default(), move || {
        if let Some(late) = late.take() {
            sleep(late);
        }
        Ok(frame(img.clone(), 0))
    });
    eye.now().unwrap();
    pad.close().unwrap();
}
fn path(name: &str) -> PathBuf {
    static ID: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "poko-{}-{}-{name}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ))
}
struct Job {
    film: Option<Filming>,
    site: Site,
    record: PathBuf,
    log: PathBuf,
}
impl Job {
    fn new(
        link: &SimLink,
        interrupt: &Interrupt,
        next: impl FnMut() -> Result<RawFrame, VideoError> + Send + 'static,
    ) -> Self {
        let (pad, eye) = open(link, interrupt, next);
        let record = path("job.jsonl");
        let log = path("steps.jsonl");
        let stock = vec![5, 6];
        let mut site = Site::new(
            pad,
            eye,
            calibration(),
            std::env::temp_dir(),
            File::create_new(&log).unwrap(),
            0,
            stock.clone(),
        );
        site.job = Some(
            Record::start(
                Record::new_file(&record).unwrap(),
                Header {
                    binding: serde_json::json!({}),
                    existing: Default::default(),
                    stock,
                    build: vec![],
                    fly: true,
                },
                site.eye.key().unwrap(),
                vec![0; 96],
            )
            .unwrap(),
        );
        Self {
            site,
            record,
            log,
            film: None,
        }
    }
    fn finish(
        self,
        fly: bool,
        work: Result<(), String>,
        checkpoint: bool,
    ) -> (Result<(), String>, u64) {
        let interrupt = self.site.pad.interrupt.clone();
        let reads = self.site.eye.reads.clone();
        let before = reads.load(Ordering::Relaxed);
        let result = finish_site(self.site, fly, work, self.film, &interrupt);
        let lines = fs::read_to_string(&self.record).unwrap();
        fs::remove_file(self.record).unwrap();
        fs::remove_file(self.log).unwrap();
        let events: Vec<serde_json::Value> = lines
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let count = |name: &str| events.iter().filter(|v| v.get(name).is_some()).count();
        assert_eq!(count("Halted"), usize::from(result.is_err()), "{result:?}");
        assert_eq!(count("Checkpoint"), usize::from(checkpoint), "{result:?}");
        (result, reads.load(Ordering::Relaxed) - before)
    }
}
fn link() -> SimLink {
    SimLink::realtime(Duration::from_millis(15))
}
fn low(link: &SimLink, interrupt: &Interrupt) -> Job {
    let image = pixels(View::Unknown);
    let mut j = Job::new(link, interrupt, move || Ok(frame(image.clone(), 0)));
    j.site.controlled = true;
    j
}
/// 短脉冲在板子上只露面二十几毫秒。核对的人晚来一步，仍要认得它写出过；没写出过的、
/// 次序不对的仍算没看到，照旧停机。反例：只看“此刻按着什么”的实现，机器一忙就误停。
#[test]
fn a_short_press_is_confirmed_however_late_one_looks() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b, idle) = (
        press(PadButton::A),
        press(PadButton::B),
        PadState::default(),
    );
    let sent = [(a, 40), (idle, 40), (b, 40)];
    for (claimed, good) in [
        (&sent[..], true),
        (&[(a, 40), (a, 40), (idle, 40), (b, 40), (a, 40)], false),
        (&[(b, 40), (a, 40)], false),
        (&[(press(PadButton::X), 40)], false),
    ] {
        let board = link();
        let image = pixels(View::Unknown);
        let (pad, eye) = open(&board, &Interrupt::default(), move || {
            Ok(frame(image.clone(), 0))
        });
        let watch = pad.port.as_ref().unwrap().status();
        let from = watch.get().version;
        pad.begin(&sent).unwrap();
        // 等三段都写出又松开之后，才开始核对。
        wait(|| presses(&board).len() == 2 && pad.held() == Some(idle));
        sleep(Duration::from_millis(50));
        let seen = pad.observe(claimed, from);
        assert_eq!(seen.is_ok(), good, "{claimed:?}：{seen:?}");
        // 没看到就停机，之后什么也发不出去。
        assert_eq!(pad.begin(&[(a, 40)]).is_ok(), good);
        drop(pad);
        eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
    }
}
#[test]
fn unsafe_checkpoint_landing() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let board = link();
    let j = low(&board, &Interrupt::default());
    let (result, reads) = j.finish(true, Err("低能量".into()), false);
    let err = result.unwrap_err();
    assert!(
        err.contains("低能量") && err.contains("落地前界面不明"),
        "{err}"
    );
    // 刚停下时画面可能还没收势，所以看上两秒；一直认不出就一个键也不按。
    assert!(reads >= 1, "没看画面");
    assert!(presses(&board).is_empty(), "界面不明却按了键");
}
#[test]
fn unsafe_checkpoint_close() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for fly in [true, false] {
        let board = link();
        let mut j = low(&board, &Interrupt::default());
        j.site.controlled = fly;
        j.site.gather_home = !fly;
        board.inject(Injection::Unplug);
        let (result, reads) = j.finish(fly, Err("业务停机".into()), false);
        let err = result.unwrap_err();
        assert!(
            err.contains("业务停机") && err.contains("未确认松键") && err.contains("Unconfirmed"),
            "{err}"
        );
        assert_eq!(reads, 0);
    }
}
#[test]
fn unsafe_checkpoint_interrupt() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let i = Interrupt::default();
    let j = low(&link(), &i);
    i.raise_close();
    let (result, reads) = j.finish(true, Err("低能量".into()), false);
    let err = result.unwrap_err();
    assert!(err.contains("低能量") && err.contains("中断"), "{err}");
    assert_eq!(reads, 0);
}

// 只看送达模拟板的 D 帧；连续续提算一次，必须经过中立才算下一次按下。
fn presses(board: &SimLink) -> Vec<PadButton> {
    board.with_device(|d| {
        let mut result = vec![];
        let mut prev = None;
        for event in d.trace() {
            let key = match event {
                Observed::Dual(c) if *c == Default::default() => None,
                Observed::Dual(c) if c.key == Some(Key::A) => Some(PadButton::A),
                Observed::Pad(p) if p.keys == [0, 1] => Some(PadButton::B),
                Observed::Pad(_) | Observed::Dual(_) => panic!("意外按键 {event:?}"),
                _ => continue,
            };
            if key != prev {
                result.extend(key);
                prev = key;
            }
        }
        result
    })
}
#[test]
fn held_slot_lags_active_slot() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    use PadButton::{A, B};
    // 做完了、可控停机、别的停机但确知脚下空旷：三种都落地，最后一种不记断点。
    for (controlled, open) in [(false, false), (true, false), (false, true)] {
        let board = link();
        let observer = board.clone();
        let images = [View::Held, View::Empty, View::Dialog, View::Human].map(pixels);
        let mut stowing = 0;
        let mut job = Job::new(&board, &Interrupt::default(), move || {
            let mut phase = presses(&observer).len();
            // 手持槽为第二槽，第一槽从头就暗。收物有延迟，必须等真实槽熄灭。
            if phase == 1 && stowing < 12 {
                stowing += 1;
                phase = 0;
            }
            Ok(frame(images[phase].clone(), 0))
        });
        job.site.controlled = controlled;
        job.site.open = open;
        let work = if controlled || open {
            Err("低能量".into())
        } else {
            Ok(())
        };
        let shared = job.site.pad.shared.clone();
        let (result, _) = job.finish(true, work.clone(), !open);
        assert!(shared.script.lock().unwrap().landing);
        assert_eq!(result, work);
        assert_eq!(presses(&board), [B, B, A]);
    }
}

/// 评审必改 4：飘浮采集（`hover`）中途出了错，角色还飘在空中，也得落地，否则一直耗能量。
/// 原先只有“可控停机”才落地，采集里出的错都不算，角色就留在了空中。
/// 落地的每一下按键之前照旧看画面；串口断了、视频没了，就什么键都不发。
#[test]
fn capture_that_fails_still_lands() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    use PadButton::{A, B};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fault {
        None,
        Unplugged,
        NoVideo,
    }
    for fault in [Fault::None, Fault::Unplugged, Fault::NoVideo] {
        let board = link();
        let observer = board.clone();
        let images = [View::Held, View::Empty, View::Dialog, View::Human].map(pixels);
        let dark = Arc::new(AtomicBool::new(false));
        let (mut stowing, off) = (0, dark.clone());
        let mut job = Job::new(&board, &Interrupt::default(), move || {
            if off.load(Ordering::Relaxed) {
                return Err(VideoError::NoFrames);
            }
            let mut phase = presses(&observer).len();
            if phase == 1 && stowing < 12 {
                stowing += 1;
                phase = 0;
            }
            Ok(frame(images[phase].clone(), 0))
        });
        // 这个场面里读不出库存，采集第一步就报错；角色是飘着、手里拿着东西的。
        let work = crate::cli::capture(&mut job.site, true, 0, &[crate::cli::Op::Shot]);
        let why = work.clone().unwrap_err();
        match fault {
            Fault::None => {}
            Fault::Unplugged => board.inject(Injection::Unplug),
            Fault::NoVideo => dark.store(true, Ordering::Relaxed),
        }
        let (result, _) = job.finish(true, work, fault == Fault::None);
        if fault == Fault::None {
            assert_eq!(result, Err(why), "{fault:?}");
            assert_eq!(presses(&board), [B, B, A], "{fault:?}");
        } else {
            let err = result.unwrap_err();
            assert!(
                err.contains(&why) && err.contains("未确认解除变身"),
                "{fault:?}: {err}"
            );
            assert!(presses(&board).is_empty(), "{fault:?}");
        }
    }
}

#[test]
fn normal_form_and_failure_over_unknown_ground_do_not_press_keys() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for success in [true, false] {
        let board = link();
        let data = pixels(if success { View::Human } else { View::Held });
        let job = Job::new(&board, &Interrupt::default(), move || {
            Ok(frame(data.clone(), 0))
        });
        // 脚下是不是空的说不准时停机：落下去可能掉在建筑上，不落。
        assert!(!job.site.open, "一开头不能当作空旷");
        let shared = job.site.pad.shared.clone();
        let (result, reads) = job.finish(
            true,
            if success {
                Ok(())
            } else {
                Err("定位丢失".into())
            },
            success,
        );
        assert_eq!(shared.script.lock().unwrap().landing, success);
        if success {
            result.unwrap();
            assert!(reads >= 4);
        } else {
            let err = result.unwrap_err();
            assert!(
                err.contains("定位丢失") && err.contains("脚下有方块"),
                "{err}"
            );
            assert_eq!(reads, 0);
        }
        assert!(presses(&board).is_empty());
    }
}
#[derive(Clone, Copy, Debug)]
enum Abort {
    Dots,
    WrongDialog,
    NoFrames,
    Close,
    NeverHuman,
}
#[test]
fn landing_does_not_guess_retry_or_checkpoint() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    use PadButton::{A, B};
    for fault in [
        Abort::Dots,
        Abort::WrongDialog,
        Abort::NoFrames,
        Abort::Close,
        Abort::NeverHuman,
    ] {
        let board = link();
        let observer = board.clone();
        let i = Interrupt::default();
        let cancel = i.clone();
        let empty = pixels(View::Empty);
        let dialog = pixels(View::Dialog);
        let dots = pixels(View::Dots);
        let mut wrong = (*dialog).clone();
        // “是”高亮，提问的那行字不符。
        for y in 912..948 {
            for x in 436..900 {
                let p = (y * 1920 + x) * 4;
                let ink = (x / 20 + y / 9) % 2 == 0;
                wrong[p..p + 3].copy_from_slice(if ink { &[255; 3] } else { &[62, 68, 182] });
            }
        }
        let wrong = Arc::new(wrong);
        let mut job = Job::new(&board, &i, move || {
            let data = if presses(&observer).is_empty() {
                &empty
            } else {
                match fault {
                    Abort::Dots => &dots,
                    Abort::WrongDialog => &wrong,
                    Abort::NoFrames => return Err(VideoError::NoFrames),
                    Abort::Close => {
                        cancel.raise_close();
                        &dialog
                    }
                    Abort::NeverHuman => &dialog,
                }
            };
            Ok(frame(data.clone(), 0))
        });
        job.site.controlled = true;
        let (result, _) = job.finish(true, Err("低能量".into()), false);
        let err = result.unwrap_err();
        assert!(
            err.contains("低能量") && err.contains("未确认解除变身"),
            "{fault:?}: {err}"
        );
        let expected = match fault {
            Abort::NeverHuman => "未恢复正常形态",
            Abort::Dots | Abort::WrongDialog => "未确认解除变身弹窗与选项",
            Abort::Close => "中断",
            Abort::NoFrames => "视频",
        };
        assert!(err.contains(expected), "{fault:?}: {err}");
        let keys = if matches!(fault, Abort::NeverHuman) {
            vec![B, A]
        } else {
            vec![B]
        };
        assert_eq!(presses(&board), keys, "{fault:?}");
    }
}
fn wait(mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "模拟链路未达到预期状态"
        );
        sleep(Duration::from_millis(5));
    }
}
fn non_neutral(board: &SimLink) -> usize {
    board.with_device(|d| {
        d.trace()
            .iter()
            .filter(|o| match **o {
                Observed::Dual(c) => c != Default::default(),
                Observed::Pad(p) => p != Default::default(),
                _ => false,
            })
            .count()
    })
}
fn active(pad: &Pad, board: &SimLink) {
    pad.begin(&[(press(PadButton::A), 15000)]).unwrap();
    wait(|| non_neutral(board) >= 2);
}
fn released(watch: &input_port::port::StatusWatch) {
    assert!(
        matches!(
            watch.get().link,
            LinkState::Ended {
                release: StopResult::FirmwareProcessed,
                ..
            }
        ),
        "{:?}",
        watch.get().link
    );
}
fn assert_latched(pad: Pad, eye: Eye, board: &SimLink, cause: input_port::status::Cause) {
    let watch = pad.port.as_ref().unwrap().status();
    wait(|| pad.check().is_err());
    let count = non_neutral(board);
    // 在主动 close 之前，监视线程/严格协议必须已经请求并完成归中。
    wait(|| matches!(watch.get().link, LinkState::Ended { .. }));
    assert_eq!(
        watch.get().link,
        LinkState::Ended {
            cause,
            release: StopResult::FirmwareProcessed
        }
    );
    sleep(RENEW * 3);
    assert!(pad.begin(&[(press(PadButton::A), 100)]).is_err());
    let err = pad.close().unwrap_err();
    assert!(!err.contains("未确认松键"), "{err}");
    assert_eq!(count, non_neutral(board));
    eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
}
#[test]
fn strict_loss_and_same_batch_reconnection_are_terminal() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for fault in [
        Some(Injection::SilentLoseRight),
        Some(Injection::LoseLeft),
        None,
    ] {
        let board = link();
        let image = pixels(View::Human);
        let (pad, eye) = open(&board, &Interrupt::default(), move || {
            Ok(frame(image.clone(), 0))
        });
        active(&pad, &board);
        if let Some(f) = fault {
            board.inject(f);
        } else {
            board.with_device_mut(|d| d.bounce_left());
        }
        assert_latched(pad, eye, &board, input_port::status::Cause::ConsoleNotReady);
    }
}
#[test]
fn monitor_cuts_output_without_foreground_reads() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for fault in ["NoFrames", "FrameExpired", "Generated"] {
        let board = link();
        let image = pixels(View::Human);
        let cut = Arc::new(AtomicBool::new(false));
        let triggered = cut.clone();
        let (pad, eye) = open(&board, &Interrupt::default(), move || {
            let mut raw = frame(image.clone(), 0);
            if triggered.load(Ordering::Acquire) {
                match fault {
                    "NoFrames" => return Err(VideoError::NoFrames),
                    "Generated" => raw.integrity = FrameIntegrity::Generated,
                    _ => {}
                }
            }
            Ok(raw)
        });
        active(&pad, &board);
        let hub = eye.capture.hub();
        let generation = eye.generation;
        if fault == "FrameExpired" {
            hub.advance_generation();
        } else {
            cut.store(true, Ordering::Release);
        }
        wait(|| pad.check().is_err());
        match fault {
            "NoFrames" => wait(|| matches!(hub.status(generation), Ok(CaptureStatus::NoFrames))),
            "FrameExpired" => assert!(matches!(
                hub.status(generation),
                Err(VideoError::FrameExpired)
            )),
            _ => assert!(pad.shared.fault.load(Ordering::Acquire)),
        }
        assert!(pad.check().unwrap_err().contains("视频"));
        assert_latched(pad, eye, &board, input_port::status::Cause::Stopped);
    }
}
#[test]
fn finish_while_renewing_is_terminal() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let board = link();
    let image = pixels(View::Human);
    let (mut pad, eye) = open(&board, &Interrupt::default(), move || {
        Ok(frame(image.clone(), 0))
    });
    active(&pad, &board);
    let watch = pad.port.as_ref().unwrap().status();
    pad.finish().unwrap();
    released(&watch);
    assert!(pad.workers.is_empty());
    let count = non_neutral(&board);
    assert!(pad.begin(&[(press(PadButton::A), 100)]).is_err());
    sleep(RENEW * 3);
    assert_eq!(count, non_neutral(&board));
    board.with_device(|d| {
        let center = d
            .trace()
            .iter()
            .rposition(|o| *o == Observed::Center)
            .unwrap();
        assert!(
            !d.trace()[center..]
                .iter()
                .any(|o| matches!(o, Observed::Pad(_) | Observed::Dual(_)))
        );
    });
    eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
}

#[test]
fn interrupted_while_waiting_for_checkpoint() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let i = Interrupt::default();
    let cancel = i.clone();
    let board = link();
    let cut = Arc::new(AtomicBool::new(false));
    let stop = cut.clone();
    let image = pixels(View::Human);
    let job = Job::new(&board, &i, move || {
        if stop.load(Ordering::Acquire) {
            Err(VideoError::NoFrames)
        } else {
            Ok(frame(image.clone(), 0))
        }
    });
    cut.store(true, Ordering::Release);
    let reads = job.site.eye.reads.clone();
    let initial = reads.load(Ordering::Relaxed);
    let handler = spawn(move || {
        wait(|| reads.load(Ordering::Relaxed) > initial);
        cancel.raise_close();
    });
    let (result, _) = job.finish(false, Ok(()), false);
    handler.join().unwrap();
    let err = result.unwrap_err();
    assert!(err.contains("等帧中断"), "{err}");
}

#[cfg(windows)]
mod shutdown;

// 真实的采集与串口线程；测试只提供随按键变化的像素，不替换执行器。
pub(crate) fn with_site(
    mut next: impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static,
    test: impl FnOnce(&mut Site, &SimLink, &std::path::Path),
) {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let board = link();
    let observer = board.clone();
    let (pad, mut eye) = open(&board, &Interrupt::default(), move || {
        Ok(frame(next(&observer), 0))
    });
    eye.shots.take();
    let log = path("steps");
    let record = path("record");
    {
        // 这里的画面跟着手柄状态立刻变，没有采集延迟：标定里的延迟取允许的下限，各处等它的
        // 时间就短。延迟长短对不对由会转的镜头那几项另测（它们各自设定延迟）。
        let mut memory = crate::target::tests::memory();
        if let Some(target) = memory.target.as_mut() {
            target.latency_ms = 300;
        }
        let mut site = Site::new(
            pad,
            eye,
            memory,
            std::env::temp_dir(),
            File::create_new(&log).unwrap(),
            3,
            vec![13],
        );
        test(&mut site, &board, &record);
        site.pad.close().unwrap();
        site.eye
            .finish(Instant::now() + Duration::from_secs(2))
            .unwrap();
    }
    fs::remove_file(log).unwrap();
    if record.exists() {
        fs::remove_file(record).unwrap();
    }
}

pub(crate) fn actions(board: &SimLink) -> Vec<&'static str> {
    board.with_device(|d| {
        let mut keys = vec![];
        let mut prev = "";
        for e in d.trace() {
            let k = match e {
                Observed::Dual(c) if c.stick != (0, 0) => "stick",
                Observed::Dual(c) if c.key == Some(Key::A) => "A",
                Observed::Dual(c) if c.key == Some(Key::Zl) => "ZL",
                Observed::Dual(c) if c.key.is_some() => "lift",
                Observed::Pad(p) if p.keys == [0, 32] => "ZR",
                Observed::Pad(p) if p.keys == [32, 4] => "ZL+Y",
                Observed::Pad(p) if p.keys == [0, 1] => "B",
                Observed::Pad(p) if p.sticks[0] != (0, 0) => "stick",
                Observed::Pad(p) if p.keys != [0, 0] => "other",
                Observed::Pad(_) | Observed::Dual(_) => "",
                _ => continue,
            };
            if k != prev && !k.is_empty() {
                keys.push(k);
            }
            prev = k;
        }
        keys
    })
}

pub(crate) mod easycon;
