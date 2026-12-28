//! 按键与视频装置：独立线程按固定间隔续发当前按键，视频侧只交出动作之后采到的新画面。

use crate::{film::Film, sight::Shot};
use input_port::{
    manual::{Buttons, PadButton, PadState, Snapshot, StickPosition},
    port::{DeviceKind, InputPort, SharedOptions},
    session::StopResult,
};
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{JoinHandle, sleep, spawn},
    time::{Duration, Instant},
};
use video_hub::{
    CaptureSource, CaptureStatus, DeviceMode, RawFrame, RawSubscription, VideoCapture, monotonic_ms,
};

/// 固件的手动控制需要持续续期，间隔须明显短于其超时。
const RENEW: Duration = Duration::from_millis(40);
/// 一秒没有新画面即视为视频中断。
const VIDEO_LOST: Duration = Duration::from_millis(1000);

/// 排好时限的输出。走完后自动松开归中，因此主线程掉队也不会一直按着。
#[derive(Default)]
struct Script {
    parts: VecDeque<(PadState, Duration)>,
    /// 首段的截止时刻。
    until: Option<Instant>,
    stop: bool,
}

impl Script {
    /// 当前应输出的状态，以及它还剩多久。
    fn now(&mut self, now: Instant) -> (PadState, Option<Duration>) {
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
    failure: Mutex<Option<String>>,
}

/// 手柄输出。丢弃时停止、松键并归中。
pub struct Pad {
    shared: Arc<Shared>,
    port: Option<InputPort>,
    worker: Option<JoinHandle<()>>,
}

impl Pad {
    pub fn open(port: &str) -> Result<Self, String> {
        let (port, grant) = InputPort::connect_shared(SharedOptions {
            device: DeviceKind::TwinJoy,
            port: port.into(),
            automation: None,
        })
        .map_err(|e| format!("控制板连接失败：{e:?}"))?;
        let lease = port
            .acquire_manual(&grant)
            .map_err(|e| format!("取得手动控制失败：{e:?}"))?;
        let shared = Arc::new(Shared::default());
        let mine = shared.clone();
        let worker = spawn(move || {
            let mut seq = lease.resume_point().seq;
            loop {
                let (pad, stop) = {
                    let mut script = mine.script.lock().unwrap();
                    (script.now(Instant::now()).0, script.stop)
                };
                seq += 1;
                let sent = lease.submit(&Snapshot {
                    seq,
                    buttons: pad.buttons,
                    left: pad.left,
                    right: pad.right,
                    pointer: lease.resume_point().pointer,
                    ..Default::default()
                });
                if let Err(e) = sent {
                    *mine.failure.lock().unwrap() = Some(format!("{e:?}"));
                    return;
                }
                if stop {
                    return;
                }
                let mut script = mine.script.lock().unwrap();
                let (next, left) = script.now(Instant::now());
                if (next, script.stop) == (pad, stop) {
                    let wait = left.map_or(RENEW, |l| l.min(RENEW));
                    let _ = mine.changed.wait_timeout(script, wait).unwrap();
                }
            }
        });
        Ok(Self {
            shared,
            port: Some(port),
            worker: Some(worker),
        })
    }

    /// 立即改为输出这几段并返回，走完后自动松开归中。会取代尚未走完的旧输出。
    pub fn begin(&self, parts: &[(PadState, u64)]) {
        let mut script = self.shared.script.lock().unwrap();
        script.parts = parts
            .iter()
            .map(|&(pad, ms)| (pad, Duration::from_millis(ms)))
            .collect();
        script.until = None;
        self.shared.changed.notify_all();
    }

    /// 立即松开归中。
    pub fn release(&self) {
        self.begin(&[]);
    }

    /// 保持指定输出一段时间后松开。
    pub fn hold(&self, pad: PadState, ms: u64) -> Result<(), String> {
        self.play(&[(pad, ms)])
    }

    /// 连续输出多段，中间不松开，结束后松开并归中。
    pub fn play(&self, parts: &[(PadState, u64)]) -> Result<(), String> {
        self.begin(parts);
        sleep(Duration::from_millis(parts.iter().map(|p| p.1).sum()));
        self.check()
    }

    pub fn check(&self) -> Result<(), String> {
        match &*self.shared.failure.lock().unwrap() {
            Some(e) => Err(format!("控制板连接已失效：{e}")),
            None => Ok(()),
        }
    }

    /// 停止并关闭。只有固件确认处理了松键才算成功。
    pub fn close(mut self) -> Result<(), String> {
        self.finish()
    }

    fn finish(&mut self) -> Result<(), String> {
        self.shared.script.lock().unwrap().stop = true;
        self.release();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let Some(port) = self.port.take() else {
            return Ok(());
        };
        let closed = port.close();
        eprintln!("控制板关闭：{:?}，{:?}", closed.reason, closed.release);
        if closed.release == StopResult::FirmwareProcessed {
            Ok(())
        } else {
            Err(format!(
                "未确认松键（{:?}），请人工检查，必要时断开控制板电源",
                closed.release
            ))
        }
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            eprintln!("{e}");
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
    pub fn finish(mut self) -> Result<(), String> {
        self.end()
    }

    fn end(&mut self) -> Result<(), String> {
        self.stop.store(true, Ordering::Relaxed);
        match self.work.take().map(JoinHandle::join) {
            None | Some(Ok(Ok(()))) => Ok(()),
            Some(Ok(Err(e))) => Err(format!("录像没有写完整：{e}")),
            Some(Err(_)) => Err("录像线程异常退出".into()),
        }
    }
}

impl Drop for Filming {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// 常驻的 1080p 视频流。
pub struct Eye {
    capture: VideoCapture,
    frames: RawSubscription,
    last: Option<Arc<RawFrame>>,
    generation: u64,
}

impl Eye {
    /// 打开指定设备；省略时使用第一个 DirectShow 设备。固定每秒 10 帧，更高帧率在亮画面下会缺字节。
    #[cfg(windows)]
    pub fn open(device: Option<&str>) -> Result<Self, String> {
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
        Ok(Self {
            frames: hub.subscribe(),
            last: None,
            capture,
            generation,
        })
    }

    #[cfg(not(windows))]
    pub fn open(_device: Option<&str>) -> Result<Self, String> {
        Err("实机采集目前只支持 Windows".into())
    }

    /// 等待在 `after_ms`（进程单调时钟）之后采到的第一张画面。
    pub fn after(&mut self, after_ms: u64) -> Result<(u64, Shot), String> {
        let end = Instant::now() + VIDEO_LOST;
        loop {
            match self.frames.try_next() {
                Ok(Some(raw)) if raw.captured_at_ms > after_ms => {
                    let shot = Shot::from_raw(&raw).ok_or("画面不是完整的 1080p")?;
                    let at = raw.captured_at_ms;
                    self.last = Some(raw);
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

    /// 从现在起在后台把画面录进 `path`，与施工各看各的，互不等待。
    pub fn film(&self, path: &std::path::Path) -> Result<Filming, String> {
        let e = |e: std::io::Error| format!("录像不可写：{e}");
        let file = std::io::BufWriter::new(std::fs::File::create(path).map_err(e)?);
        let mut film = Film::new(file, FILM, 100).map_err(e)?;
        let mut frames = self.capture.hub().subscribe();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let work = spawn(move || {
            // 视频中断时也走到收尾，已录的部分仍能播放。
            while !done.load(Ordering::Relaxed) {
                match frames.try_next() {
                    Ok(Some(raw)) => {
                        let jpg = Shot::from_raw(&raw)
                            .and_then(|s| s.image().resize_box(FILM.0, FILM.1).ok())
                            .and_then(|i| vision_ops::pixel::encode_jpeg(&i, 75).ok());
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
            film.finish().map(drop)
        });
        Ok(Filming {
            stop,
            work: Some(work),
        })
    }

    /// 在后台把最近用过的画面存成 JPEG，不耽误施工。
    pub fn keep(&self, path: std::path::PathBuf) -> Option<JoinHandle<()>> {
        let raw = self.last.clone()?;
        Some(spawn(move || {
            if let Some(shot) = Shot::from_raw(&raw)
                && let Ok(jpg) = vision_ops::pixel::encode_jpeg(shot.image(), 60)
            {
                let _ = std::fs::write(path, jpg);
            }
        }))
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
