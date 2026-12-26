//! 采集画面的预览。只供观看，不识别、不录制。
//!
//! 与手柄完全分开：不共用锁、线程或队列。每次开始都新建一个线程，由它独占采集设备，
//! 负责打开、查看状态、交付画面和释放。界面的调用只改状态或留下请求，从不等待设备。
//! 驱动卡死时线程只能放弃等待，设备可能仍被本软件占用，这时如实告诉用户。
//!
//! 画面由界面逐帧来取。同一时刻最多一个请求，取到的总是最新一帧，所以不会积压。
//! 一段时间没人来取就停止编码，采集保持连接。

use serde::Serialize;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use video_hub::synthetic::{Fault, SyntheticSource};
use video_hub::{
    CaptureSource, CaptureStatus, FrameHub, JpegFrame, LatestFrameHub, PREVIEW_MAX_EDGE_TIERS,
    PreviewSubscription, VideoCapture, VideoError, monotonic_ms,
};

const LIST_MS: u64 = 5_000;
const OPEN_MS: u64 = 5_000;
const FIRST_FRAME_MS: u64 = 5_000;
const RELEASE_MS: u64 = 1_500;
const EXIT: Duration = Duration::from_secs(2);
const CHECK: Duration = Duration::from_millis(100);
/// 没有新画面时，一次请求最多等这么久。
const FRAME_WAIT: Duration = Duration::from_millis(100);
/// 这么久没人来取画面就停止编码。
const UNWATCHED: Duration = Duration::from_millis(500);
/// 编码线程按这个节拍查看新帧。Windows 的等待误差约 15 毫秒，取 60 时会漏掉 30 帧来源里的帧。
const PREVIEW_FPS: u32 = 120;
const JPEG_QUALITY: u8 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    ObsWindow,
    MediaFoundation,
    DirectShow,
    /// 彩条，不是真实画面。
    TestPattern,
}
impl SourceKind {
    /// 占用后别的程序就打不开。窗口可以同时被多个程序采集，没释放也不影响下一次。
    pub fn is_exclusive(self) -> bool {
        match self {
            Self::MediaFoundation | Self::DirectShow => true,
            Self::ObsWindow | Self::TestPattern => false,
        }
    }
}
/// 可以打开的来源。标识只留在 Rust 端，不交给界面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    #[cfg(windows)]
    Window(video_hub::wgc::ObsWindow),
    MediaFoundation(String),
    DirectShow(String),
    TestPattern,
}
impl Target {
    fn kind(&self) -> SourceKind {
        match self {
            #[cfg(windows)]
            Self::Window(_) => SourceKind::ObsWindow,
            Self::MediaFoundation(_) => SourceKind::MediaFoundation,
            Self::DirectShow(_) => SourceKind::DirectShow,
            Self::TestPattern => SourceKind::TestPattern,
        }
    }
}
/// 一类来源，以及其中每一项的名称。
pub struct Listing {
    pub kind: SourceKind,
    pub found: Result<Vec<(String, Target)>, VideoError>,
}

/// 枚举和打开来源。测试换成可注入故障的来源。
pub trait Backend: Send + Sync + 'static {
    fn list(&self) -> Vec<Listing>;
    fn open(&self, target: &Target) -> Result<Box<dyn CaptureSource>, VideoError>;
}
pub struct SystemBackend;
impl Backend for SystemBackend {
    fn list(&self) -> Vec<Listing> {
        let mut all = Vec::new();
        #[cfg(windows)]
        {
            use video_hub::{CaptureDevice, dshow, msmf, wgc};
            let named = |devices: Vec<CaptureDevice>, target: fn(String) -> Target| {
                devices
                    .into_iter()
                    .map(|d| (d.name, target(d.id)))
                    .collect()
            };
            all.push(Listing {
                kind: SourceKind::ObsWindow,
                found: wgc::enumerate_windows().map(|windows| {
                    let windows = windows.into_iter();
                    windows
                        .map(|w| (w.title.clone(), Target::Window(w)))
                        .collect()
                }),
            });
            all.push(Listing {
                kind: SourceKind::MediaFoundation,
                found: msmf::enumerate_devices(LIST_MS).map(|d| named(d, Target::MediaFoundation)),
            });
            all.push(Listing {
                kind: SourceKind::DirectShow,
                found: dshow::enumerate_devices(LIST_MS).map(|d| named(d, Target::DirectShow)),
            });
        }
        all.push(Listing {
            kind: SourceKind::TestPattern,
            found: Ok(vec![(String::new(), Target::TestPattern)]),
        });
        all
    }
    fn open(&self, target: &Target) -> Result<Box<dyn CaptureSource>, VideoError> {
        match target {
            #[cfg(windows)]
            Target::Window(window) => {
                video_hub::wgc::open(window.clone(), 1, OPEN_MS).map(|s| Box::new(s) as _)
            }
            #[cfg(windows)]
            Target::MediaFoundation(id) => {
                video_hub::msmf::open(id.clone(), None, 1, OPEN_MS).map(|s| Box::new(s) as _)
            }
            #[cfg(windows)]
            Target::DirectShow(id) => {
                video_hub::dshow::open(id.clone(), None, 1, OPEN_MS).map(|s| Box::new(s) as _)
            }
            #[cfg(not(windows))]
            Target::MediaFoundation(_) | Target::DirectShow(_) => {
                Err(VideoError::Backend("只支持 Windows".into()))
            }
            Target::TestPattern => {
                SyntheticSource::color_bars("test-pattern", 1, 1920, 1080, 30, Fault::None)
                    .map(|s| Box::new(s) as _)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceItem {
    /// 每次列出都会换新，只能用来开始。
    pub id: u64,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceGroup {
    pub kind: SourceKind,
    pub items: Vec<SourceItem>,
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Idle,
    Opening,
    /// 已打开，还没有收到第一帧。
    Waiting,
    Live,
    /// 超过 1 秒没有新帧，或迟迟等不到第一帧。
    Stalled,
    /// 正在释放设备。
    Stopping,
    /// 已经结束，原因见 `error`。
    Failed,
}
impl Phase {
    fn is_running(self) -> bool {
        matches!(
            self,
            Self::Opening | Self::Waiting | Self::Live | Self::Stalled
        )
    }
}
/// 推送给界面的状态。不含设备名和窗口标题。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct View {
    /// 随每次变化增大，界面据此丢弃迟到的旧状态。
    pub version: u64,
    /// 每次开始加一。
    pub generation: u64,
    pub phase: Phase,
    pub source: Option<SourceKind>,
    pub error: Option<&'static str>,
    /// 有独占的设备没能确认释放，可能仍被本软件占用。与 `error` 无关，换来源后仍保留，
    /// 直到同一台设备重新出画面。
    pub unreleased: bool,
}

/// 界面请求一帧时附带的信息。
#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    pub generation: u64,
    /// 界面已经有的最新一帧。
    pub after: u64,
    /// 画面显示区域的长边，像素。
    pub edge: u32,
}
struct Request {
    wanted: Wanted,
    reply: Box<dyn FnOnce(Vec<u8>) + Send>,
}
impl Request {
    /// 空内容表示没有新画面。
    fn decline(self) {
        (self.reply)(Vec::new())
    }
}

struct Slot {
    view: View,
    /// 没能确认释放的设备。
    held: Vec<Target>,
    /// 退出时已经为哪一代等满过时限。
    gave_up: Option<u64>,
    listed: Vec<(u64, Target)>,
    next_id: u64,
    request: Option<Request>,
}
struct Inner {
    backend: Box<dyn Backend>,
    notify: Box<dyn Fn(&View) + Send + Sync>,
    close_gate: AtomicBool,
    slot: Mutex<Slot>,
    /// 有新请求、要求停止或已经结束。
    changed: Condvar,
    /// 当前来源已编码的画面数。
    encoded: AtomicU64,
    /// 采集线程从打开到释放一直持有，换来源时后一个等前一个放开设备。
    device: Mutex<()>,
}
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Capture(Arc<Inner>);

impl Capture {
    /// `notify` 在状态变化时调用，可能来自任意线程。
    pub fn new(backend: impl Backend, notify: impl Fn(&View) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Inner {
            backend: Box::new(backend),
            notify: Box::new(notify),
            close_gate: AtomicBool::new(false),
            slot: Mutex::new(Slot {
                view: View {
                    version: 0,
                    generation: 0,
                    phase: Phase::Idle,
                    source: None,
                    error: None,
                    unreleased: false,
                },
                held: Vec::new(),
                gave_up: None,
                listed: Vec::new(),
                next_id: 1,
                request: None,
            }),
            changed: Condvar::new(),
            encoded: AtomicU64::new(0),
            device: Mutex::new(()),
        }))
    }
    pub(crate) fn set_close_gate(&self, active: bool) {
        let _slot = lock(&self.0.slot);
        self.0.close_gate.store(active, Ordering::SeqCst);
    }
    fn is_closing(&self) -> bool {
        self.0.close_gate.load(Ordering::SeqCst)
    }
    pub fn state(&self) -> View {
        lock(&self.0.slot).view
    }
    /// 当前来源已编码的画面数，约每 100 毫秒更新，用来确认没人观看时不编码。
    pub fn encoded(&self) -> u64 {
        self.0.encoded.load(Ordering::Relaxed)
    }
    fn update(&self, change: impl FnOnce(&mut View)) -> View {
        self.update_slot(|slot| change(&mut slot.view))
    }
    fn update_slot(&self, change: impl FnOnce(&mut Slot)) -> View {
        let view = {
            let mut slot = lock(&self.0.slot);
            let before = slot.view;
            change(&mut slot);
            slot.view.unreleased = !slot.held.is_empty();
            if slot.view == before {
                return before;
            }
            slot.view.version += 1;
            self.0.changed.notify_all();
            slot.view
        };
        (self.0.notify)(&view);
        view
    }

    /// 列出来源，不打开设备。可能要几秒。
    pub fn sources(&self) -> Vec<SourceGroup> {
        let found = self.0.backend.list();
        let mut slot = lock(&self.0.slot);
        slot.listed.clear();
        found
            .into_iter()
            .map(|Listing { kind, found }| SourceGroup {
                kind,
                failed: found.is_err(),
                items: found
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, target)| {
                        let id = slot.next_id;
                        slot.next_id += 1;
                        slot.listed.push((id, target));
                        SourceItem { id, name }
                    })
                    .collect(),
            })
            .collect()
    }

    /// 开始后立即返回，结果见状态。正在采集时先释放原来的设备；窗口关闭门禁期间拒绝打开。
    pub fn start(&self, source: u64) -> Result<View, &'static str> {
        let (view, target) = {
            let mut slot = lock(&self.0.slot);
            if self.is_closing() {
                return Err("closing");
            }
            let found = slot.listed.iter().find(|(id, _)| *id == source);
            let target = found.ok_or("source_outdated")?.1.clone();
            slot.view.generation += 1;
            slot.view.phase = Phase::Opening;
            slot.view.source = Some(target.kind());
            slot.view.error = None;
            slot.view.unreleased = !slot.held.is_empty();
            slot.view.version += 1;
            self.0.changed.notify_all();
            (slot.view, target)
        };
        (self.0.notify)(&view);
        let this = self.clone();
        let spawned = thread::Builder::new()
            .name("capture".into())
            .spawn(move || this.run(view.generation, &target));
        if spawned.is_err() {
            self.finish(view.generation, Some("capture_internal"));
        }
        Ok(self.state())
    }
    /// 立即返回，设备随后释放。
    pub fn stop(&self) {
        self.update(|view| match view.phase {
            Phase::Failed => (view.phase, view.error) = (Phase::Idle, None),
            phase if phase.is_running() => view.phase = Phase::Stopping,
            _ => {}
        });
    }
    /// 退出前调用。设备在时限内释放完返回真。关窗和退出各调用一次，等满过就不再等。
    pub fn shut_down(&self) -> bool {
        self.stop();
        let busy = |slot: &mut Slot| slot.view.phase == Phase::Stopping;
        let slot = lock(&self.0.slot);
        let waited_before = slot.gave_up == Some(slot.view.generation);
        let limit = if waited_before { Duration::ZERO } else { EXIT };
        let deadline = Instant::now() + limit;
        let waited = self.0.changed.wait_timeout_while(slot, limit, busy);
        drop(waited);
        // 刚失败或刚换来源时，释放可能还没做完。
        loop {
            if self.0.device.try_lock().is_ok() {
                return !self.state().unreleased;
            }
            if Instant::now() >= deadline {
                let mut slot = lock(&self.0.slot);
                slot.gave_up = Some(slot.view.generation);
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    /// 请求一帧。`reply` 恰好调用一次：16 字节的头加 JPEG，或者为空，表示暂时没有新画面。
    /// 新请求会顶掉还没处理的旧请求。
    pub fn request(&self, wanted: Wanted, reply: impl FnOnce(Vec<u8>) + Send + 'static) {
        let request = Request {
            wanted,
            reply: Box::new(reply),
        };
        let declined = {
            let mut slot = lock(&self.0.slot);
            let View {
                generation, phase, ..
            } = slot.view;
            if wanted.generation == generation && phase.is_running() {
                self.0.changed.notify_all();
                slot.request.replace(request)
            } else {
                Some(request)
            }
        };
        if let Some(request) = declined {
            request.decline()
        }
    }

    // ---- 采集线程 ----

    fn run(&self, generation: u64, target: &Target) {
        let _device = lock(&self.0.device);
        let work = AssertUnwindSafe(|| self.capture(generation, target));
        let error = catch_unwind(work).unwrap_or(Some("capture_internal"));
        self.finish(generation, error);
    }
    fn is_over(&self, slot: &Slot, generation: u64) -> bool {
        slot.view.generation != generation || !slot.view.phase.is_running()
    }
    /// 从打开到释放。返回结束的原因，主动停止时为空。
    fn capture(&self, generation: u64, target: &Target) -> Option<&'static str> {
        if self.is_over(&lock(&self.0.slot), generation) {
            return None;
        }
        let kind = target.kind();
        let asked = Instant::now();
        let source = match self.0.backend.open(target) {
            Ok(source) => source,
            // 只能从用掉的时间看出是超时。打开它的线程可能还在驱动里。
            Err(_) if kind.is_exclusive() && asked.elapsed() >= Duration::from_millis(OPEN_MS) => {
                self.hold(target);
                return Some("capture_open_timeout");
            }
            Err(error) => return Some(error_code(kind, &error, false)),
        };
        let started = VideoCapture::new(NonZeroUsize::MIN, PREVIEW_FPS, JPEG_QUALITY).and_then(
            |mut capture| {
                let video = capture.start(source, FIRST_FRAME_MS)?;
                Ok((capture, video))
            },
        );
        let Ok((mut capture, video)) = started else {
            return Some("capture_internal");
        };
        let fault = self.serve(generation, &capture, video, target);
        if let Some(code) = fault {
            // 先告诉界面，释放设备可能还要一会儿。
            self.fail(generation, code);
        }
        if capture.stop(RELEASE_MS) == Err(VideoError::StopTimedOut) {
            self.hold(target);
        }
        fault
    }
    /// 记下没能确认释放的设备。放弃等待之后，驱动线程可能又自己放开了，这里无从得知。
    fn hold(&self, target: &Target) {
        if !target.kind().is_exclusive() {
            return;
        }
        self.update_slot(|slot| {
            if !slot.held.contains(target) {
                slot.held.push(target.clone());
            }
        });
    }
    fn serve(
        &self,
        generation: u64,
        capture: &VideoCapture,
        video: u64,
        target: &Target,
    ) -> Option<&'static str> {
        let hub = capture.hub();
        let mut viewer: Option<Viewer> = None;
        let mut asked = Instant::now();
        let mut check = Instant::now();
        let mut had_frame = false;
        loop {
            let request = {
                let slot = lock(&self.0.slot);
                let wait = check.saturating_duration_since(Instant::now());
                let idle =
                    |slot: &mut Slot| slot.request.is_none() && !self.is_over(slot, generation);
                let mut slot = self
                    .0
                    .changed
                    .wait_timeout_while(slot, wait, idle)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                if self.is_over(&slot, generation) {
                    return None;
                }
                slot.request.take()
            };
            if let Some(Request { wanted, reply }) = request {
                asked = Instant::now();
                let tier = edge_tier(wanted.edge);
                let viewer = match &mut viewer {
                    Some(viewer) if viewer.tier == tier => viewer,
                    slot => slot.insert(Viewer::new(capture, &hub, video, tier)),
                };
                reply(
                    viewer
                        .next(wanted.after)
                        .map_or_else(Vec::new, |f| encode(&f)),
                );
            }
            if Instant::now() < check {
                continue;
            }
            check = Instant::now() + CHECK;
            let encoded = capture.preview_encodes();
            self.0.encoded.store(encoded, Ordering::Relaxed);
            if asked.elapsed() >= UNWATCHED {
                viewer = None;
            }
            let phase = match hub.status(video) {
                Ok(CaptureStatus::Live) => Phase::Live,
                Ok(CaptureStatus::NoFrames) => Phase::Stalled,
                Ok(CaptureStatus::Idle | CaptureStatus::WaitingForFirstFrame) => Phase::Waiting,
                Ok(CaptureStatus::Failed(error)) | Err(error) => {
                    return Some(error_code(target.kind(), &error, had_frame));
                }
            };
            had_frame |= phase == Phase::Live;
            self.update_slot(|slot| {
                if !self.is_over(slot, generation) {
                    slot.view.phase = phase;
                    if phase == Phase::Live {
                        slot.held.retain(|held| held != target);
                    }
                }
            });
        }
    }
    fn fail(&self, generation: u64, code: &'static str) {
        self.update(|view| {
            if view.generation == generation && view.phase.is_running() {
                (view.phase, view.error) = (Phase::Failed, Some(code));
            }
        });
    }
    fn finish(&self, generation: u64, error: Option<&'static str>) {
        if let Some(code) = error {
            self.fail(generation, code);
        }
        self.update(|view| {
            if view.generation == generation && view.phase == Phase::Stopping {
                (view.phase, view.error) = (Phase::Idle, error);
            }
        });
        let left = {
            let mut slot = lock(&self.0.slot);
            let old = |r: &mut Request| r.wanted.generation <= generation;
            slot.request.take_if(old)
        };
        if let Some(request) = left {
            request.decline()
        }
    }
}

/// 正在观看的界面。存在期间持续编码，丢弃后停止。
struct Viewer {
    preview: PreviewSubscription,
    tier: u32,
    /// 停止观看期间留下的旧画面不再交付。
    from: u64,
}
impl Viewer {
    fn new(capture: &VideoCapture, hub: &LatestFrameHub, video: u64, tier: u32) -> Self {
        Self {
            preview: capture.subscribe_preview_with_max_edge(tier),
            tier,
            from: hub.latest_meta(video).map_or(0, |latest| latest.frame_seq),
        }
    }
    fn next(&self, after: u64) -> Option<Arc<JpegFrame>> {
        let from = self.from.max(after.saturating_add(1));
        self.preview.wait_at_least(from, FRAME_WAIT).ok().flatten()
    }
}
fn edge_tier(edge: u32) -> u32 {
    let mut tiers = PREVIEW_MAX_EDGE_TIERS.into_iter();
    let largest = PREVIEW_MAX_EDGE_TIERS[PREVIEW_MAX_EDGE_TIERS.len() - 1];
    tiers.find(|tier| *tier >= edge).unwrap_or(largest)
}
/// 头为四个小端 u32：帧序号、画面已有多旧（毫秒）、宽、高。其后是 JPEG。
fn encode(frame: &JpegFrame) -> Vec<u8> {
    let age = monotonic_ms().saturating_sub(frame.captured_at_ms);
    let small = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let head = [
        small(frame.frame_seq),
        small(age),
        frame.width,
        frame.height,
    ];
    let mut out = Vec::with_capacity(16 + frame.bytes.len());
    out.extend(head.iter().flat_map(|field| field.to_le_bytes()));
    out.extend_from_slice(&frame.bytes);
    out
}
/// `had_frame`：已经出过画面。后端不区分「被占用」和其他打开失败。
fn error_code(kind: SourceKind, error: &VideoError, had_frame: bool) -> &'static str {
    match (error, kind) {
        (VideoError::WindowMinimized, _) => "window_minimized",
        (VideoError::WindowClosed, _) => "window_closed",
        _ if had_frame => match error {
            VideoError::NoFramesTimeout(_) => "frames_stopped",
            _ => "source_lost",
        },
        (_, SourceKind::ObsWindow) => "window_open_failed",
        (_, SourceKind::TestPattern) => "capture_internal",
        _ => "capture_device_unavailable",
    }
}
