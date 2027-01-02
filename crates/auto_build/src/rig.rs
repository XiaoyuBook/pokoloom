//! 按键与视频装置：独立线程按固定间隔续发当前按键，视频侧只交出动作之后采到的新画面。

use crate::{
    film::{self, Film},
    run::settled_step,
    sight::Shot,
};
use input_port::{
    cli::Interrupt,
    manual::{Buttons, PadButton, PadState, Snapshot, StickPosition},
    manual::{ControlMode, Grip},
    port::{CloseReason, ConnectError, DeviceKind, InputPort, SharedOptions, StopHandle},
    session::StopResult,
    status::{LinkState, Owner},
};
#[cfg(any(windows, test))]
use std::num::NonZeroUsize;
use std::{
    collections::VecDeque,
    io::ErrorKind,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{JoinHandle, sleep, spawn},
    time::{Duration, Instant},
};
#[cfg(any(windows, test))]
use video_hub::CaptureSource;
#[cfg(windows)]
use video_hub::DeviceMode;
use video_hub::{CaptureStatus, RawFrame, RawSubscription, VideoCapture, monotonic_ms};

/// 固件的手动控制需要持续续期，间隔须明显短于其超时。
const RENEW: Duration = Duration::from_millis(40);
/// 一秒没有新画面即视为视频中断。
const VIDEO_LOST: Duration = Duration::from_millis(1000);
/// 伊机控松键写出后，过这么久采到的画面才算数：取画面延迟标定值的上限。
const SEEN_AFTER: u64 = 1500;
/// 此后这么久之内须看到画面停住。
const STILL_WITHIN: u64 = 6000;
/// 伊机控没有固件回报：松键只知道写出了，没有看过画面。
const UNSEEN: &str = "未确认松键（伊机控没有固件回报，松键只是写出，未经画面确认），请人工复核";

/// `--port` 的写法：`<串口>` 或 `twinjoy:<串口>` 连 TwinJoy，`easycon:<串口>` 连伊机控。
pub(crate) fn board(port: &str) -> Result<(DeviceKind, &str), String> {
    let (kind, name) = match port.split_once(':') {
        None => (DeviceKind::TwinJoy, port),
        Some(("twinjoy", name)) => (DeviceKind::TwinJoy, name),
        Some(("easycon", name)) => (DeviceKind::EasyCon, name),
        Some((other, _)) => return Err(format!("不认识的控制板：{other}")),
    };
    if name.is_empty() {
        return Err("控制板缺少串口名".into());
    }
    Ok((kind, name))
}

/// 等同一进程归还串口句柄，最多这么久。
const HANDBACK: Duration = Duration::from_secs(5);

/// 打开控制板。同一个进程刚关掉这个串口时，句柄要过一会儿才归还（飞到场地后接着施工就是这样），
/// 只为这一种情形等，每次重开之前先 `pause`；被别的程序占着、没有这个串口等别的错误立即返回。
/// 被拒绝的打开没有碰到串口，重来不会多发什么。
fn once_free<T>(
    patience: Duration,
    mut connect: impl FnMut() -> Result<T, ConnectError>,
    mut pause: impl FnMut() -> Result<(), String>,
) -> Result<T, String> {
    let until = Instant::now() + patience;
    loop {
        match connect() {
            Err(ConnectError::Open(ErrorKind::ResourceBusy)) if Instant::now() < until => pause()?,
            opened => return opened.map_err(|e| format!("控制板连接失败：{e:?}")),
        }
    }
}

/// 排好时限的输出。走完后自动松开归中，因此主线程掉队也不会一直按着。
#[derive(Default)]
struct Script {
    parts: VecDeque<(PadState, Duration)>,
    /// 首段的截止时刻。
    until: Option<Instant>,
    stop: bool,
    landing: bool,
    failure: Option<String>,
}

impl Script {
    /// 当前应输出的状态，以及它还剩多久。
    fn now(&mut self, now: Instant) -> (PadState, Option<Duration>) {
        if self.stop {
            return (PadState::default(), None);
        }
        while let Some(&(pad, length)) = self.parts.front() {
            let until = *self.until.get_or_insert(now + length);
            if now < until {
                return (pad, Some(until - now));
            }
            self.parts.pop_front();
            self.until = self.parts.front().map(|&(_, next)| until + next);
        }
        self.until = None;
        (PadState::default(), None)
    }
}

#[derive(Default)]
struct Shared {
    script: Mutex<Script>,
    changed: Condvar,
    last: AtomicU64,
    fault: AtomicBool,
}
impl Shared {
    fn stop(&self, s: &mut Script, handle: &StopHandle, reason: Option<String>) {
        s.stop = true;
        s.parts.clear();
        s.until = None;
        if s.failure.is_none() {
            s.failure = reason;
        }
        handle.request();
        self.changed.notify_all();
    }
}
fn permitted(landing: bool, pad: PadState) -> bool {
    !landing
        || pad.is_neutral()
        || [PadButton::A, PadButton::B]
            .iter()
            .any(|&k| pad == press(k))
}
pub fn combine(a: Result<(), String>, b: Result<(), String>) -> Result<(), String> {
    match (a, b) {
        (Err(a), Err(b)) => Err(format!("{a}；{b}")),
        (a, b) => a.and(b),
    }
}
fn join_until<T>(h: JoinHandle<T>, until: Instant) -> Result<T, String> {
    while !h.is_finished() {
        if Instant::now() >= until {
            return Err("线程未在收尾时限内退出".into());
        }
        sleep(Duration::from_millis(5));
    }
    h.join().map_err(|_| "线程异常退出".into())
}
fn valid(raw: &RawFrame, generation: u64, last: Option<(u64, u64)>) -> bool {
    raw.video_generation == generation
        && last.is_none_or(|(seq, at)| raw.frame_seq > seq && raw.captured_at_ms > at)
        && matches!(
            raw.integrity,
            video_hub::FrameIntegrity::StrictDecoded | video_hub::FrameIntegrity::Unverified
        )
        && (raw.width, raw.height) == (1920, 1080)
        && raw.validate_layout().is_ok()
}
impl Script {
    fn check(&self) -> Result<(), String> {
        if self.stop {
            Err(self.failure.clone().unwrap_or_else(|| "已停止".into()))
        } else {
            Ok(())
        }
    }
}

/// 手柄输出。丢弃时停止、松键并归中。
pub struct Pad {
    shared: Arc<Shared>,
    port: Option<InputPort>,
    workers: Vec<JoinHandle<()>>,
    interrupt: Interrupt,
    /// 这种板子松键最多能确认到哪一步。只有 TwinJoy 到得了固件确认。
    best: StopResult,
    /// 伊机控的松键与归中写出、串口关闭之后的时刻；还须看画面停住才算松开。
    neutral_at: Option<u64>,
    /// 与 `Eye` 共用的前态年龄，见 `Clock::Script`。
    #[cfg(test)]
    aged: Arc<AtomicU64>,
    /// 走完的每一段脚本：输出、规定的时长、走完的时刻。测试里的假世界据此推算镜头转了多少，
    /// 不去量宿主实际睡了多久。
    #[cfg(test)]
    played: Played,
}

/// 见 `Pad::played`。
#[cfg(test)]
pub(crate) type Played = Arc<Mutex<Vec<(PadState, u64, u64)>>>;

impl Pad {
    pub(crate) fn open(port: &str, eye: &mut Eye, interrupt: Interrupt) -> Result<Self, String> {
        if interrupt.is_raised() {
            return Err("开机前中断".into());
        }
        let (device, name) = board(port)?;
        let connect = || match device {
            DeviceKind::TwinJoy => InputPort::connect_shared_strict(name.into()),
            DeviceKind::EasyCon => InputPort::connect_shared(SharedOptions {
                device,
                port: name.into(),
                automation: None,
            }),
        };
        let port_pair = once_free(HANDBACK, connect, || {
            if interrupt.is_raised() {
                return Err("开机前中断".into());
            }
            // 等的时候照常取画面，视频断了就不必再等。
            eye.now().map(|_| ())
        })?;
        Self::from_port(port_pair, eye, interrupt)
    }
    fn from_port(
        (port, grant): (InputPort, input_port::port::ManualGrant),
        eye: &mut Eye,
        interrupt: Interrupt,
    ) -> Result<Self, String> {
        let stop = port.stop_handle();
        interrupt.attach(stop.clone());
        eye.interrupt = interrupt.clone();
        let watch = port.status();
        let connection = port.info().connection;
        let best = port.info().capabilities.best_release;
        // 伊机控不报告主机与双柄的状态，只能看链路与控制权。
        let firmware = best == StopResult::FirmwareProcessed;
        let mut pad = Self {
            shared: Arc::default(),
            port: Some(port),
            workers: vec![],
            interrupt: interrupt.clone(),
            best,
            neutral_at: None,
            #[cfg(test)]
            aged: eye.aged.clone(),
            #[cfg(test)]
            played: Played::default(),
        };
        let lease = pad
            .port
            .as_ref()
            .unwrap()
            .acquire_manual(&grant)
            .map_err(|e| format!("取得手动控制失败：{e:?}"))?;
        let held = move || {
            let s = watch.get();
            let m = s.manual?;
            let h = m.host;
            (s.connection == connection
                && s.link == LinkState::Ready
                && s.owner == Owner::Manual
                && m.mode == ControlMode::Gamepad
                && (!firmware
                    || h.left_ready
                        && h.right_ready
                        && !h.paused
                        && !h.waking
                        && !h.pairing
                        && h.grip == Some(Grip::Both)))
            .then_some(m.held)
        };
        let start = Instant::now();
        while held() != Some(PadState::default()) {
            if interrupt.is_raised() || start.elapsed() > RENEW * 10 {
                return Err("双柄未就绪或未归中".into());
            }
            sleep(Duration::from_millis(5));
        }
        if !firmware {
            // 上一次可能留着没松开的键。连接时写出的归中没有固件回报，同样要看画面。
            eye.still(monotonic_ms() + SEEN_AFTER)
                .map_err(|e| format!("开工前{e}，未确认松键，请人工复核"))?;
        }
        let (at, _) = eye.now()?;
        // 看画面用了一两秒，这期间链路可能已经断了：画面再静也不能开工。
        if !firmware && held() != Some(PadState::default()) {
            return Err("开工前等画面时控制板失联或未归中，未确认松键，请人工复核".into());
        }
        let hub = eye.capture.hub();
        let generation = eye.generation;
        let mut frames = hub.subscribe();
        let video = pad.shared.clone();
        video.last.store(at, Ordering::Release);
        let cancel = stop.clone();
        pad.workers.push(spawn(move || {
            let mut prev = None;
            loop {
                if video.script.lock().unwrap().stop {
                    return;
                }
                let good = matches!(hub.status(generation), Ok(CaptureStatus::Live))
                    && match frames.try_next() {
                        Ok(Some(raw)) if valid(&raw, generation, prev) => {
                            prev = Some((raw.frame_seq, raw.captured_at_ms));
                            video.last.store(raw.captured_at_ms, Ordering::Release);
                            true
                        }
                        Ok(None) => true,
                        _ => false,
                    };
                if !good {
                    video.fault.store(true, Ordering::Release);
                    video.stop(
                        &mut video.script.lock().unwrap(),
                        &cancel,
                        Some("视频中断或帧换代".into()),
                    );
                    return;
                }
                sleep(RENEW);
            }
        }));
        let mine = pad.shared.clone();
        pad.workers.push(spawn(move || {
            let mut seq = lease.resume_point().seq;
            let mut s = mine.script.lock().unwrap();
            loop {
                if s.stop {
                    return;
                }
                let (next, left) = s.now(Instant::now());
                if interrupt.is_raised()
                    || held().is_none()
                    || mine.fault.load(Ordering::Acquire)
                    || monotonic_ms().saturating_sub(mine.last.load(Ordering::Acquire)) >= 1000
                {
                    mine.stop(&mut s, &stop, Some("外部急停、双柄失联或视频超时".into()));
                    return;
                }
                seq += 1;
                if let Err(e) = lease.submit(&Snapshot {
                    seq,
                    buttons: next.buttons,
                    left: next.left,
                    right: next.right,
                    pointer: lease.resume_point().pointer,
                    ..Default::default()
                }) {
                    mine.stop(&mut s, &stop, Some(format!("输入失效：{e:?}")));
                    return;
                }
                mine.changed.notify_all();
                s = mine
                    .changed
                    .wait_timeout(s, left.map_or(RENEW, |d| d.min(RENEW)))
                    .unwrap()
                    .0;
            }
        }));
        Ok(pad)
    }
    pub(crate) fn begin(&self, parts: &[(PadState, u64)]) -> Result<(), String> {
        let mut s = self.shared.script.lock().unwrap();
        s.check()?;
        if self.interrupt.is_raised()
            || parts
                .iter()
                .any(|&(p, d)| d == 0 || !permitted(s.landing, p))
        {
            return Err("急停或不允许的输出".into());
        }
        s.parts = parts
            .iter()
            .map(|&(p, d)| (p, Duration::from_millis(d)))
            .collect();
        s.until = None;
        self.shared.changed.notify_all();
        Ok(())
    }
    pub(crate) fn release(&self) {
        let _ = self.begin(&[]);
    }
    /// 走完的脚本另记进 `log`，见 `Pad::played`。
    #[cfg(test)]
    pub(crate) fn tell(&mut self, log: Played) {
        self.played = log;
    }
    pub(crate) fn hold(&self, pad: PadState, ms: u64) -> Result<(), String> {
        self.play(&[(pad, ms)])
    }
    fn held(&self) -> Option<PadState> {
        self.port.as_ref()?.status().get().manual.map(|m| m.held)
    }
    /// 这块板子写出 `pad` 后回报的状态。伊机控把摇杆量化成 8 位，半推 500 回报为 503；
    /// 用的就是驱动提交时的那个映射，所以仍是精确比较。TwinJoy 的映射是恒等的。
    fn expressed(&self, pad: PadState) -> Option<PadState> {
        let port = self.port.as_ref()?;
        Some(PadState {
            left: port.expressible(pad.left),
            right: port.expressible(pad.right),
            ..pad
        })
    }
    pub(crate) fn play(&self, parts: &[(PadState, u64)]) -> Result<(), String> {
        let from = self.port.as_ref().ok_or("控制板已关闭")?.status().get();
        self.begin(parts)?;
        self.observe(parts, from.version)
    }
    /// 核对 `from` 这一版状态之后，各段都依次写到了板子上，最后归中。看的是写出的全部记录，
    /// 不是“此刻按着什么”：40 毫秒的短脉冲在板子上只露面二十几毫秒，这边晚醒一步就错过了。
    fn observe(&self, parts: &[(PadState, u64)], mut from: u64) -> Result<(), String> {
        let watch = self.port.as_ref().ok_or("控制板已关闭")?.status();
        let start = Instant::now();
        let mut seen = 0;
        let mut s = self.shared.script.lock().unwrap();
        loop {
            s.check()?;
            let trail = watch.held_since(from);
            for &(_, held) in &trail {
                while let Some(&(p, _)) = parts.get(seen)
                    && Some(held) == self.expressed(p)
                {
                    seen += 1;
                }
            }
            let last = trail.last().copied();
            from = last.map_or(from, |(version, _)| version);
            if seen == parts.len()
                && s.parts.is_empty()
                && last.is_some_and(|(_, held)| held.is_neutral())
            {
                // 只计脚本规定的时长，不计宿主实际等了多久。
                #[cfg(test)]
                {
                    age(&self.aged, parts.iter().map(|p| p.1));
                    let end = monotonic_ms();
                    let mut log = self.played.lock().unwrap();
                    log.extend(parts.iter().map(|&(p, ms)| (p, ms, end)));
                }
                return Ok(());
            }
            if start.elapsed() > Duration::from_millis(parts.iter().map(|p| p.1).sum::<u64>() + 500)
            {
                break;
            }
            s = self
                .shared
                .changed
                .wait_timeout(s, Duration::from_millis(5))
                .unwrap()
                .0;
        }
        self.shared.stop(
            &mut s,
            &self.port.as_ref().unwrap().stop_handle(),
            Some("未观察到完整按键或松键".into()),
        );
        s.check()
    }
    pub(crate) fn enter_landing_mode(&self) -> Result<(), String> {
        {
            let mut s = self.shared.script.lock().unwrap();
            s.check()?;
            s.parts.clear();
            s.until = None;
            s.landing = true;
            self.shared.changed.notify_all();
        }
        self.hold(PadState::default(), 300)
    }
    pub(crate) fn holding_zl(&self) -> bool {
        self.held() == Some(press(PadButton::Zl))
            && self
                .shared
                .script
                .lock()
                .unwrap()
                .until
                .is_some_and(|t| t > Instant::now() + RENEW)
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.interrupt.is_raised() {
            return Err("外部急停".into());
        }
        self.shared.script.lock().unwrap().check()
    }
    /// 停止并关闭，不看画面。只有固件确认了松键才算成功，所以伊机控这样关一律算未确认。
    pub fn close(mut self) -> Result<(), String> {
        let closed = self.finish();
        match self.neutral_at.take() {
            Some(_) => combine(closed, Err(UNSEEN.into())),
            None => closed,
        }
    }
    /// 停止并关闭。TwinJoy 以固件确认为准，与 `close` 相同；伊机控在松键和归中写出之后，
    /// 还须在画面上连续两帧看到停住才算松开，看不到就是未确认。
    pub(crate) fn close_seen(mut self, eye: &mut Eye) -> Result<(), String> {
        let closed = self.finish();
        match self.neutral_at.take() {
            Some(at) if closed.is_ok() => eye
                .still(at + SEEN_AFTER)
                .map_err(|e| format!("未确认松键（伊机控的松键与归中已写出，但{e}），请人工复核")),
            Some(_) => combine(closed, Err(UNSEEN.into())),
            None => closed,
        }
    }
    fn finish(&mut self) -> Result<(), String> {
        let Some(port) = self.port.take() else {
            return Ok(());
        };
        let mut s = self.shared.script.lock().unwrap();
        self.shared.stop(&mut s, &port.stop_handle(), None);
        let failure = s.failure.clone();
        drop(s);
        let closed = port.close();
        eprintln!("控制板关闭：{:?}，{:?}", closed.reason, closed.release);
        // 伊机控最多到“已写出”，永远到不了固件确认；写出只是看画面的前提，见 `close_seen`。
        if self.best == StopResult::HostWritten && closed.release == StopResult::HostWritten {
            self.neutral_at = Some(monotonic_ms());
        }
        let written = self.neutral_at.is_some();
        let mut result = if closed.release != StopResult::FirmwareProcessed && !written {
            Err(format!("未确认松键（{:?}），请人工复核", closed.release))
        } else if self.interrupt.is_raised() || closed.reason != CloseReason::Stopped {
            Err("输入中断".into())
        } else {
            Ok(())
        };
        if let Some(e) = failure {
            result = combine(result, Err(e));
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        for w in self.workers.drain(..) {
            result = combine(result, join_until(w, deadline));
        }
        result
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            eprintln!("{e}");
        }
        if self.neutral_at.is_some() {
            eprintln!("{UNSEEN}");
        }
    }
}

pub fn press(button: PadButton) -> PadState {
    PadState {
        buttons: Buttons::NONE.with(button),
        ..Default::default()
    }
}

pub fn left(x: i16, y: i16) -> PadState {
    PadState {
        left: StickPosition { x, y },
        ..Default::default()
    }
}

pub fn right(x: i16, y: i16) -> PadState {
    PadState {
        right: StickPosition { x, y },
        ..Default::default()
    }
}

/// 录像的画面大小。
const FILM: (u32, u32) = (1280, 720);

/// 正在录的像，用完须 `finish`。
pub struct Filming {
    stop: Arc<AtomicBool>,
    work: Option<JoinHandle<std::io::Result<()>>>,
}

impl Filming {
    pub fn finish(mut self, deadline: Instant) -> Result<(), String> {
        self.end(deadline)
    }

    fn end(&mut self, deadline: Instant) -> Result<(), String> {
        self.stop.store(true, Ordering::Relaxed);
        match self.work.take().map(|h| join_until(h, deadline)) {
            None | Some(Ok(Ok(()))) => Ok(()),
            Some(Ok(Err(e))) => Err(format!("录像没有写完整：{e}")),
            Some(Err(e)) => Err(format!("录像可能不完整：{e}")),
        }
    }
}

impl Drop for Filming {
    fn drop(&mut self) {
        if let Err(e) = self.end(Instant::now() + Duration::from_millis(1500)) {
            eprintln!("{e}");
        }
    }
}

/// 判断前态过没过期时用的“现在”。
enum Clock {
    /// 进程单调时钟。实机只有这一种。
    Real,
    /// 离线测试台：最近一张已用画面的年龄取 `Eye::aged`，不看宿主的钟。
    #[cfg(test)]
    Script,
}
/// 前态年龄加上几段手柄脚本的时长，到顶为止。
#[cfg(test)]
fn age(aged: &AtomicU64, parts: impl Iterator<Item = u64>) {
    let ms = parts.fold(0, u64::saturating_add);
    let _ = aged.fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
        Some(v.saturating_add(ms))
    });
}

/// 常驻的 1080p 视频流。
pub struct Eye {
    interrupt: Interrupt,
    clock: Clock,
    #[cfg(test)]
    reads: Arc<AtomicU64>,
    /// 最近一张已用画面采到之后过了多少毫秒：采到新画面归零，`Pad::play` 每走完一段
    /// 脚本加上脚本规定的时长，测试还可用 `elapse` 直接设定。宿主算得、写得快慢不计入。
    #[cfg(test)]
    aged: Arc<AtomicU64>,
    capture: VideoCapture,
    frames: RawSubscription,
    last: Option<Arc<RawFrame>>,
    generation: u64,
    shots: Option<std::sync::mpsc::SyncSender<(Arc<RawFrame>, std::path::PathBuf)>>,
    writer: Option<JoinHandle<()>>,
}

/// 这次构建没开优化，或开着调试断言：认一张画面要慢好几倍。
pub(crate) const SLOW_BUILD: bool = cfg!(debug_assertions) || cfg!(slow_build);

/// 慢的构建不连真机：前帧还没核对完就过期了，实机上只会空转着耗能量。
pub(crate) fn release_only(slow: bool) -> Result<(), String> {
    if slow {
        return Err("这是调试版，太慢，不连接真机；请用 cargo build --release 的发布版".into());
    }
    Ok(())
}

impl Eye {
    /// 打开指定设备；省略时使用第一个 DirectShow 设备。固定每秒 10 帧，更高帧率在亮画面下会缺字节。
    /// 慢的构建在碰设备之前拒绝。
    #[cfg(windows)]
    pub fn open(device: Option<&str>) -> Result<Self, String> {
        release_only(SLOW_BUILD)?;
        let e = |e: video_hub::VideoError| format!("视频打开失败：{e}");
        let id = match device {
            Some(id) => id.to_string(),
            None => {
                video_hub::dshow::enumerate_devices(5_000)
                    .map_err(e)?
                    .into_iter()
                    .next()
                    .ok_or("没有可用的采集设备")?
                    .id
            }
        };
        let mut capture =
            VideoCapture::new(NonZeroUsize::new(4).expect("非零"), 1, 60).map_err(e)?;
        let hub = capture.hub();
        let generation = hub.generation();
        let mode = DeviceMode {
            width: crate::sight::WIDTH,
            height: crate::sight::HEIGHT,
            fps_numerator: 10,
            fps_denominator: 1,
        };
        let source: Box<dyn CaptureSource> =
            Box::new(video_hub::dshow::open(id, Some(mode), generation, 5_000).map_err(e)?);
        capture.start(source, 5_000).map_err(e)?;
        Ok(Self::from_capture(capture))
    }
    #[cfg(any(windows, test))]
    fn from_capture(capture: VideoCapture) -> Self {
        let hub = capture.hub();
        let generation = hub.generation();
        let (tx, rx) = std::sync::mpsc::sync_channel::<(Arc<RawFrame>, std::path::PathBuf)>(3);
        let writer = spawn(move || {
            for (raw, path) in rx {
                if Shot::from_raw(&raw)
                    .and_then(|s| vision_ops::pixel::encode_jpeg(s.image(), 60).ok())
                    .and_then(|jpg| std::fs::write(path, jpg).ok())
                    .is_none()
                {
                    eprintln!("诊断图写入失败");
                }
            }
        });
        Self {
            #[cfg(test)]
            reads: Arc::default(),
            #[cfg(test)]
            aged: Arc::default(),
            interrupt: Interrupt::default(),
            clock: Clock::Real,
            shots: Some(tx),
            writer: Some(writer),
            frames: hub.subscribe(),
            last: None,
            capture,
            generation,
        }
    }

    #[cfg(not(windows))]
    pub fn open(_device: Option<&str>) -> Result<Self, String> {
        release_only(SLOW_BUILD)?;
        Err("实机采集目前只支持 Windows".into())
    }

    /// 等待在 `after_ms`（进程单调时钟）之后采到的第一张画面。
    pub fn after(&mut self, after_ms: u64) -> Result<(u64, Shot), String> {
        #[cfg(test)]
        self.reads.fetch_add(1, Ordering::Relaxed);
        let end = Instant::now() + VIDEO_LOST;
        loop {
            if self.interrupt.is_raised() {
                return Err("等帧中断".into());
            }
            match self.frames.try_next() {
                Ok(Some(raw)) if raw.captured_at_ms > after_ms => {
                    if !valid(
                        &raw,
                        self.generation,
                        self.last.as_ref().map(|r| (r.frame_seq, r.captured_at_ms)),
                    ) || !matches!(
                        self.capture.hub().status(self.generation),
                        Ok(CaptureStatus::Live)
                    ) {
                        return Err("视频帧不可信".into());
                    }
                    let shot = Shot::from_raw(&raw).ok_or("画面不是完整的 1080p")?;
                    let at = raw.captured_at_ms;
                    self.last = Some(raw);
                    #[cfg(test)]
                    self.aged.store(0, Ordering::Release);
                    return Ok((at, shot));
                }
                Ok(_) => {}
                Err(e) => return Err(format!("视频中断：{e}")),
            }
            if let Ok(CaptureStatus::Failed(e)) = self.capture.hub().status(self.generation) {
                return Err(format!("视频中断：{e}"));
            }
            if Instant::now() > end {
                return Err("视频中断：一秒内没有新画面".into());
            }
            sleep(Duration::from_millis(5));
        }
    }

    /// 等到 `after_ms` 之后采到的画面里，连续两帧相对位移为零且变化低于门槛，才算停住。
    /// 判据与平移到位后的停稳相同；画面没有纹理时判不出位移，同样不算停住。
    pub(crate) fn still(&mut self, after_ms: u64) -> Result<(), String> {
        while monotonic_ms() < after_ms {
            if self.interrupt.is_raised() {
                return Err("等帧中断，画面未确认停住".into());
            }
            sleep(Duration::from_millis(5));
        }
        let end = after_ms + STILL_WITHIN;
        let (mut at, mut prev) = (after_ms, None);
        // 有宝可梦走动、下雨、旗子飘时画面一直在变；镜头连着几帧都停在同一处也算停住。拿这段
        // 开头的那张作准：只同上一帧比的话，慢慢挪动会被当成没动。
        let (mut anchor, mut fixed) = (None::<crate::sight::Thumb>, 0);
        loop {
            let (seen, shot) = self.after(at).map_err(|e| format!("{e}，画面未确认停住"))?;
            if seen > end {
                return Err("画面未在时限内停住".into());
            }
            let now = shot.thumb();
            if prev.as_ref().is_some_and(|last| settled_step(last, &now)) {
                return Ok(());
            }
            if anchor
                .as_ref()
                .is_some_and(|a| now.shift(a) == Some((0, 0)))
            {
                fixed += 1;
            } else {
                (fixed, anchor) = (0, Some(now.clone()));
            }
            if fixed >= 8 {
                return Ok(());
            }
            (at, prev) = (seen, Some(now));
        }
    }

    /// 从现在起在后台把画面录进 `path`，与施工各看各的，互不等待。
    pub fn film(&self, file: std::fs::File, interrupt: Interrupt) -> Result<Filming, String> {
        let e = |e: std::io::Error| format!("录像不可写：{e}");
        let file = std::io::BufWriter::new(file);
        let mut film = Film::new(file, FILM, 100).map_err(e)?;
        let mut frames = self.capture.hub().subscribe();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let work = spawn(move || {
            // 视频中断时也走到收尾，已录的部分仍能播放。
            while !done.load(Ordering::Relaxed) && !interrupt.is_raised() {
                match frames.try_next() {
                    Ok(Some(raw)) => {
                        let jpg = Shot::from_raw(&raw)
                            .and_then(|s| s.image().resize_box(FILM.0, FILM.1).ok())
                            .and_then(|i| film::still(&i));
                        if let Some(jpg) = jpg
                            && !film.push(raw.captured_at_ms, &jpg)?
                        {
                            break;
                        }
                    }
                    Ok(None) => sleep(Duration::from_millis(10)),
                    Err(_) => break,
                }
            }
            use std::io::Write;
            film.finish()?.flush()
        });
        Ok(Filming {
            stop,
            work: Some(work),
        })
    }

    /// 在后台把最近用过的画面存成 JPEG，不耽误施工。
    pub fn keep(&self, path: std::path::PathBuf) {
        if let (Some(last), Some(tx)) = (&self.last, &self.shots)
            && tx.try_send((last.clone(), path)).is_err()
        {
            eprintln!("诊断图队列已满，跳过");
        }
    }
    pub(crate) fn key(&self) -> Result<(u64, u64, u64, String), String> {
        let r = self.last.as_ref().ok_or("无有效帧")?;
        Ok((
            r.video_generation,
            r.frame_seq,
            r.captured_at_ms,
            format!("{:?}", r.integrity),
        ))
    }
    /// 判断最近一张已用画面是否过期时用的“现在”，与它的采集时刻同一时间轴。
    pub(crate) fn clock_ms(&self) -> u64 {
        match self.clock {
            Clock::Real => monotonic_ms(),
            #[cfg(test)]
            Clock::Script => self
                .last
                .as_ref()
                .map_or(0, |r| r.captured_at_ms)
                .saturating_add(self.aged.load(Ordering::Acquire)),
        }
    }
    /// 把最近一张已用画面的年龄定为 `ms` 毫秒，此后照常随手柄脚本增长、随新画面归零；
    /// `None` 换回实机用的真实时钟。
    #[cfg(test)]
    pub(crate) fn elapse(&mut self, ms: Option<u64>) {
        self.clock = ms.map_or(Clock::Real, |ms| {
            self.aged.store(ms, Ordering::Release);
            Clock::Script
        });
    }
    pub(crate) fn finish(mut self, end: Instant) -> Result<(), String> {
        self.shots.take();
        let stop = self
            .capture
            .stop(
                end.saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(500) as u64,
            )
            .map_err(|e| format!("停止采集失败：{e}"));
        combine(
            stop,
            self.writer.take().map_or(Ok(()), |w| join_until(w, end)),
        )
    }
    pub fn now(&mut self) -> Result<(u64, Shot), String> {
        self.after(monotonic_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 主线程排好输出后即使再也不来，按键也会按时松开。
    #[test]
    fn an_abandoned_script_lets_go_by_itself() {
        let begin = Instant::now();
        let at = |ms| begin + Duration::from_millis(ms);
        let (push, hold) = (press(PadButton::A), press(PadButton::Zl));
        let mut script = Script {
            parts: [
                (push, Duration::from_millis(350)),
                (hold, Duration::from_millis(1000)),
            ]
            .into(),
            ..Default::default()
        };
        assert_eq!(script.now(at(0)).0, push);
        assert_eq!(script.now(at(349)).0, push);
        // 轮询晚到不会推迟后一段的截止时刻。
        assert_eq!(script.now(at(420)).0, hold);
        assert_eq!(script.now(at(1349)).0, hold);
        assert_eq!(script.now(at(1350)), (PadState::default(), None));
        assert_eq!(script.now(at(9000)).0, PadState::default());
    }
}

#[cfg(test)]
mod regression {
    use super::*;
    #[test]
    fn stopped_script_is_neutral() {
        let mut s = Script {
            stop: true,
            ..Default::default()
        };
        s.parts.push_back((press(PadButton::A), RENEW));
        assert_eq!(s.now(Instant::now()).0, PadState::default());
    }
}
/// 实机：飞到场地后关掉串口、施工段立刻再开，句柄还没归还，开工就停。只等这一种；等待中被急停
/// 打断、到时还不归还、别的错误，都不算打开。
#[test]
fn a_port_this_process_just_closed_is_waited_for_and_nothing_else_is() {
    let busy = || Err::<i32, _>(ConnectError::Open(ErrorKind::ResourceBusy));
    let tries = std::cell::Cell::new(0);
    let count = || {
        tries.set(tries.get() + 1);
        tries.get()
    };
    let long = Duration::from_secs(60);
    let opened = once_free(long, || if count() < 4 { busy() } else { Ok(7) }, || Ok(()));
    assert_eq!((opened, tries.replace(0)), (Ok(7), 4));

    for other in [ErrorKind::PermissionDenied, ErrorKind::NotFound] {
        let pause = || panic!("不该等");
        let opened = once_free::<i32>(
            long,
            || {
                count();
                Err(ConnectError::Open(other))
            },
            pause,
        );
        assert!(opened.unwrap_err().contains("控制板连接失败"));
        assert_eq!(tries.replace(0), 1, "{other:?}");
    }

    let stopped = once_free::<i32>(
        long,
        || {
            count();
            busy()
        },
        || Err("开机前中断".into()),
    );
    assert_eq!((stopped, tries.replace(0)), (Err("开机前中断".into()), 1));

    let pause = || {
        sleep(Duration::from_millis(5));
        Ok(())
    };
    let never = once_free::<i32>(Duration::from_millis(40), busy, pause);
    assert!(never.unwrap_err().contains("ResourceBusy"));
}
#[test]
fn landing_only() {
    for key in [
        PadButton::Y,
        PadButton::Zr,
        PadButton::X,
        PadButton::Plus,
        PadButton::L,
    ] {
        assert!(!permitted(true, press(key)));
    }
    assert!(!permitted(true, left(20, 30)));
    assert!(permitted(true, press(PadButton::B)));
}
#[test]
fn port_names_a_board() {
    use DeviceKind::{EasyCon, TwinJoy};
    // 不写控制板就是 TwinJoy，与原来一样。
    assert_eq!(board("sim"), Ok((TwinJoy, "sim")));
    assert_eq!(board("twinjoy:sim"), Ok((TwinJoy, "sim")));
    assert_eq!(board("easycon:sim"), Ok((EasyCon, "sim")));
    for bad in ["easycon:", "EasyCon:sim", "other:sim", ""] {
        assert!(board(bad).is_err(), "{bad}");
    }
}
/// 复审必改 4、建议 2：慢的构建不连真机。公开的 `Eye::open` 自己也把关，在碰设备之前拒绝；
/// 测试本身就是调试版。设备名是编的，门禁要是被拿掉，这里也碰不到真的采集卡。
#[test]
fn a_slow_build_never_opens_the_capture_device() {
    assert!(release_only(true).unwrap_err().contains("调试版"));
    assert!(release_only(false).is_ok());
    assert_eq!(SLOW_BUILD, cfg!(debug_assertions) || cfg!(slow_build));
    if SLOW_BUILD {
        let refused = Eye::open(Some("不存在的采集设备")).err().unwrap();
        assert!(refused.contains("调试版"), "{refused}");
    }
}

#[test]
fn both_errors() {
    let e = combine(Err("业务".into()), Err("未确认松键".into())).unwrap_err();
    assert!(e.contains("业务") && e.contains("松键"));
}

#[test]
fn integrity_and_generation() {
    use video_hub::{FrameIntegrity::*, PlaneLayout};
    let mut raw = RawFrame {
        source_id: String::new(),
        frame_id: 2,
        frame_seq: 2,
        video_generation: 1,
        captured_at_ms: 20,
        width: 1920,
        height: 1080,
        pixel_format: video_hub::PixelFormat::Gray8,
        integrity: StrictDecoded,
        planes: vec![PlaneLayout {
            offset: 0,
            stride: 1920,
        }],
        bytes: Arc::new(vec![0; 1920 * 1080]),
    };
    assert!(valid(&raw, 1, Some((1, 10))));
    assert!(!valid(&raw, 2, None));
    assert!(!valid(&raw, 1, Some((2, 10))));
    assert!(!valid(&raw, 1, Some((1, 20))));
    for bad in [Generated, HeaderAndEndMarker] {
        raw.integrity = bad;
        assert!(!valid(&raw, 1, None));
    }
    raw.integrity = Unverified;
    raw.bytes = Arc::new(vec![0; 100]);
    assert!(!valid(&raw, 1, None));
}

#[cfg(test)]
pub(crate) mod offline;
