//! 议题 #71：残帧恰计一次、录制期核验范围可见。全部使用合成图像，并发时序由解码闸门确定。
use std::{
    path::PathBuf,
    sync::{Barrier, mpsc},
};

use super::*;
use crate::{
    InputRoute, PlaneLayout, RecordingLimits, RecordingManifest, RecordingReader, SuiteTier,
    pixels::{CapturedPixels, Pixels},
};

const LIMIT: Duration = Duration::from_secs(10);

fn good() -> Arc<[u8]> {
    LatestFrameHub::encode_test_jpeg(64, 48, 3)
}

/// 最小反例：扫描数据只留开头约 40 字节，再接回结束标记。文件头和结束标记检查都会放行。
fn hollow() -> Arc<[u8]> {
    let jpeg = good();
    let sos = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    let bad = [&jpeg[..sos + 40], &[0xff, 0xd9][..]].concat();
    assert!(crate::pixels::parse_mjpg(&bad).is_ok());
    bad.into()
}

struct Bench {
    hub: Arc<LatestFrameHub>,
    base: Instant,
}

impl Bench {
    fn new() -> Self {
        let base = Instant::now();
        Self {
            hub: Arc::new(LatestFrameHub::new_at(NonZeroUsize::MIN, base)),
            base,
        }
    }

    fn pending(&self, seq: u64, jpeg: Arc<[u8]>) -> PendingJpeg {
        let pending = PendingJpeg::new("bench", seq, self.hub.generation(), seq, 64, 48, jpeg);
        // 固定接收时刻，存活探查不会因测试机卡顿而提前解码。
        let at = self.base + Duration::from_millis(seq);
        pending.received.set(at).unwrap();
        pending
    }

    fn publish(&self, seq: u64, jpeg: Arc<[u8]>) {
        self.hub
            .publish_pending(Arc::new(self.pending(seq, jpeg)))
            .unwrap();
    }

    /// 发布一帧，其解码开始后停在闸门上，直到返回的发送端放行。
    fn publish_gated(
        &self,
        seq: u64,
        jpeg: Arc<[u8]>,
    ) -> (mpsc::Receiver<()>, mpsc::Sender<()>, Arc<PendingJpeg>) {
        let (entered, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let gate = Mutex::new((entered, gate));
        let mut pending = self.pending(seq, jpeg);
        pending.decode_gate = Some(Arc::new(move || {
            let gate = gate.lock().unwrap();
            gate.0.send(()).unwrap();
            gate.1.recv_timeout(LIMIT).unwrap();
        }));
        let pending = Arc::new(pending);
        self.hub.publish_pending(pending.clone()).unwrap();
        (started, release, pending)
    }
}

struct Recording {
    dir: PathBuf,
    recorder: BoundedRecorder,
}

impl Recording {
    fn open(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pokoloom_once_{name}_{}_{}",
            std::process::id(),
            crate::monotonic_us()
        ));
        let manifest =
            RecordingManifest::new(name, "bench", InputRoute::Gamepad, SuiteTier::MustPass);
        let recorder =
            BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
        Self { dir, recorder }
    }

    fn incomplete(&self) -> u64 {
        self.recorder.stats().incomplete_frames
    }

    /// 收尾后返回清单，以及离线严格解码失败的帧序号。同时核对清单与终端都写明 MJPG 的核验范围。
    fn finish(self) -> (RecordingManifest, Vec<u64>) {
        let stats = self.recorder.finish().unwrap();
        let manifest = crate::recording::read_manifest(&self.dir).unwrap();
        let mut reader = RecordingReader::open_dir(&self.dir).unwrap();
        let mut broken = Vec::new();
        while let Some(frame) = reader.next_frame() {
            let frame = frame.unwrap();
            if frame.decode_raw("bench").is_err() {
                broken.push(frame.frame_seq);
            }
        }
        std::fs::remove_dir_all(&self.dir).unwrap();
        let scope = manifest.mjpg_header_and_end_marker_only_frames.unwrap();
        let notices = stats.integrity_notices().concat();
        let notice = format!("{scope} 帧 MJPG 在录制时只检查了文件头和结束标记，没有校验扫描数据");
        assert_eq!(notices.contains(&notice), scope > 0, "{notices}");
        let warned = notices.contains("[告警]");
        assert_eq!(warned, manifest.incomplete_frames != Some(0), "{notices}");
        (manifest, broken)
    }
}

/// 三帧录制的读取方式。每种方式都分别跑「好/坏/好」与正常三帧。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reading {
    /// 没有任何读者，中间帧不解码。
    None,
    /// 每帧发布后强制读取两次。
    Forced,
    /// 读者解码中间帧时，第三帧已经发布。
    Replaced,
    /// 八个读者同时读中间帧，解码期间第三帧已经发布。
    Concurrent,
    /// 同步发布订阅逐帧解码。
    Hooked,
}

fn record_three(reading: Reading, bad: bool) -> (RecordingManifest, Vec<u64>) {
    let bench = Bench::new();
    let hub = &bench.hub;
    let recording = Recording::open("three");
    let tap = hub.attach_recorder(1, &recording.recorder).unwrap();
    let middle = if bad { hollow() } else { good() };
    let hook = (reading == Reading::Hooked).then(|| hub.on_publish(1, Box::new(|_| {})).unwrap());
    let read = |expected| {
        if reading == Reading::Forced {
            for _ in 0..2 {
                assert_eq!(hub.latest(1).unwrap().frame_seq, expected);
            }
        }
    };
    bench.publish(1, good());
    read(1);
    match reading {
        Reading::None | Reading::Forced | Reading::Hooked => {
            bench.publish(2, middle);
            read(if bad { 1 } else { 2 });
            bench.publish(3, good());
        }
        Reading::Replaced | Reading::Concurrent => {
            let (started, release, _) = bench.publish_gated(2, middle);
            let readers = if reading == Reading::Concurrent { 8 } else { 1 };
            let barrier = Barrier::new(readers);
            thread::scope(|scope| {
                for _ in 0..readers {
                    scope.spawn(|| {
                        barrier.wait();
                        hub.latest(1).unwrap()
                    });
                }
                started.recv_timeout(LIMIT).unwrap();
                bench.publish(3, good());
                release.send(()).unwrap();
            });
        }
    }
    read(3);
    drop((hook, tap));
    recording.finish()
}

#[test]
fn middle_loss_is_counted_exactly_once_in_every_reading_pattern() {
    let mut wrong = Vec::new();
    for reading in [
        Reading::None,
        Reading::Forced,
        Reading::Replaced,
        Reading::Concurrent,
        Reading::Hooked,
    ] {
        for bad in [true, false] {
            let (manifest, broken) = record_three(reading, bad);
            let case = format!("{reading:?} bad={bad}");
            // 没有读者时不逐帧全解码，坏帧照样入库，靠核验范围提示，不靠计数。
            let counted = u64::from(bad && reading != Reading::None);
            if manifest.incomplete_frames != Some(counted) {
                wrong.push(format!("{case}: {:?}", manifest.incomplete_frames));
            }
            assert_eq!(manifest.unverified_frames, Some(0), "{case}");
            assert_eq!(manifest.dropped_frames, 0, "{case}");
            assert_eq!(manifest.status, crate::SessionStatus::Complete, "{case}");
            // 有同步订阅时坏帧在入库前就被拒收。
            let stored_bad = bad && reading != Reading::Hooked;
            assert_eq!(broken, if stored_bad { vec![2] } else { vec![] }, "{case}");
            // 入库时没有严格解码的帧都要如实列出，不能让 0/0 看起来像全部核对过。
            assert_eq!(
                manifest.mjpg_header_and_end_marker_only_frames,
                Some(if reading == Reading::Hooked { 0 } else { 3 }),
                "{case}"
            );
        }
    }
    assert!(wrong.is_empty(), "计数不符：{wrong:?}");
}

/// 坏帧被新帧顶替后，八个读者各自按预览图取原图，都得知解码失败，仍只计一次。
#[test]
fn simultaneous_discoverers_count_one_failure() {
    let capture = VideoCapture::new(NonZeroUsize::MIN, 15, 80).unwrap();
    let hub = capture.hub();
    let base = hub.snapshot.load().updated;
    let bench = Bench { hub, base };
    let recording = Recording::open("shared");
    let tap = bench.hub.attach_recorder(1, &recording.recorder).unwrap();
    let bad = Arc::new(bench.pending(1, hollow()));
    bench.hub.publish_pending(bad.clone()).unwrap();
    bench.publish(2, good());
    let shown = JpegFrame {
        key: FrameKey {
            video_generation: 1,
            frame_id: 1,
        },
        frame_seq: 1,
        captured_at_ms: 1,
        width: 64,
        height: 48,
        source_width: 64,
        source_height: 48,
        bytes: good(),
        backing: PreviewBacking::Pending(bad),
        owner: Arc::downgrade(&bench.hub),
    };
    let preview = capture.subscribe_preview();
    let barrier = Barrier::new(8);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                barrier.wait();
                let raw = preview.raw_frame(&shown);
                assert_eq!(raw.err(), Some(VideoError::InvalidFrame));
            });
        }
    });
    assert_eq!(recording.incomplete(), 1);
    drop(tap);
    assert_eq!(recording.finish().0.incomplete_frames, Some(1));
}

/// 只有预览在看时，预览线程先发现坏帧也要计数。Windows 预览走缩小解码，不做严格核对。
#[cfg(not(windows))]
#[test]
fn preview_thread_failure_is_counted_once() {
    let capture = VideoCapture::new(NonZeroUsize::MIN, 240, 80).unwrap();
    let hub = capture.hub();
    let base = hub.snapshot.load().updated;
    // 先有一帧有效画面，预览线程取帧源时就不会为确认首帧而解码，坏帧只由编码步骤发现。
    let bench = Bench { hub, base };
    let recording = Recording::open("preview");
    let tap = bench.hub.attach_recorder(1, &recording.recorder).unwrap();
    bench.publish(1, good());
    bench.hub.latest(1).unwrap();
    let (started, release, _) = bench.publish_gated(2, hollow());
    let preview = capture.subscribe_preview();
    started.recv_timeout(LIMIT).unwrap();
    bench.publish(3, good());
    release.send(()).unwrap();
    // 预览线程按顺序处理：第 3 帧编码完成时，第 2 帧的失败必定已处理。
    assert!(preview.wait_at_least(3, LIMIT).unwrap().is_some());
    drop(tap);
    assert_eq!(recording.finish().0.incomplete_frames, Some(1));
}

/// 解码期间换代：失败记给本代录像，不得串到新一代。
#[test]
fn late_failure_is_never_attributed_to_the_next_generation() {
    for keep_old_tap in [true, false] {
        let bench = Bench::new();
        let hub = &bench.hub;
        let old = Recording::open("old");
        let new = Recording::open("new");
        let old_tap = hub.attach_recorder(1, &old.recorder).unwrap();
        bench.publish(1, good());
        hub.latest(1).unwrap();
        let (started, release, _) = bench.publish_gated(2, hollow());
        thread::scope(|scope| {
            let reader = scope.spawn(|| hub.latest(1).err());
            started.recv_timeout(LIMIT).unwrap();
            assert_eq!(hub.advance_generation(), 2);
            let new_tap = (!keep_old_tap).then(|| hub.attach_recorder(2, &new.recorder).unwrap());
            release.send(()).unwrap();
            assert_eq!(reader.join().unwrap(), Some(VideoError::FrameExpired));
            drop(new_tap);
        });
        assert_eq!(new.incomplete(), 0);
        assert_eq!(old.incomplete(), u64::from(keep_old_tap));
        drop(old_tap);
        for recording in [old, new] {
            drop(recording.recorder);
            std::fs::remove_dir_all(&recording.dir).unwrap();
        }
    }
}

fn raw(format: PixelFormat) -> CapturedPixels {
    let plane = |offset, stride| PlaneLayout { offset, stride };
    let (planes, len) = match format {
        PixelFormat::Nv12 => (vec![plane(0, 4), plane(8, 4)], 12),
        PixelFormat::Yuy2 => (vec![plane(0, 8)], 16),
        _ => (vec![plane(0, 16)], 32),
    };
    CapturedPixels::Raw(Pixels {
        width: 4,
        height: 2,
        format,
        planes,
        bytes: Arc::new(vec![90; len]),
    })
}

fn mjpg() -> CapturedPixels {
    crate::pixels::parse_mjpg(&good()).unwrap()
}

/// 由测试逐帧投喂，帧头故意使用别的代数，以覆盖会话重新绑定代数的路径。
struct Feed {
    frames: mpsc::Receiver<CapturedPixels>,
    seq: u64,
}

impl CaptureSource for Feed {
    fn next_frame(&mut self, _: u64) -> Result<Arc<RawFrame>, VideoError> {
        unreachable!("总线只调用 next_captured")
    }

    fn next_captured(&mut self, _: u64) -> Result<CapturedFrame, VideoError> {
        let pixels = self.frames.try_recv().map_err(|_| VideoError::NoFrames)?;
        self.seq += 1;
        Ok(CapturedFrame(pixels.into_captured("feed", self.seq, 99, 1)))
    }

    fn stop(&mut self, _: u64) -> Result<(), VideoError> {
        Ok(())
    }
}

#[derive(Default)]
struct SeenTap(Mutex<Vec<(u64, FrameIntegrity)>>);

impl RecordingTap for SeenTap {
    fn on_frame(&self, frame: RecordedFrame) {
        let entry = (frame.frame_seq, frame.integrity);
        self.0.lock().unwrap().push(entry);
    }
}

/// 裸像素、MJPG 在同一代内来回切换，再换代。每帧的核对程度都要在发布时就能读到，
/// 有没有录像器、有没有同步订阅都一样，且不会沿用上一帧或上一代的状态。
#[test]
fn every_consumer_sees_per_frame_integrity_across_format_and_generation_changes() {
    use FrameIntegrity::{HeaderAndEndMarker, StrictDecoded, Unverified};
    for recorded in [false, true] {
        for hooked in [false, true] {
            let mut capture = VideoCapture::new(NonZeroUsize::MIN, 240, 80).unwrap();
            let hub = capture.hub();
            for sequence in [
                vec![
                    raw(PixelFormat::Nv12),
                    mjpg(),
                    raw(PixelFormat::Yuy2),
                    raw(PixelFormat::Bgra8),
                    mjpg(),
                ],
                vec![mjpg(), raw(PixelFormat::Nv12)],
            ] {
                let generation = hub.generation();
                let tap = Arc::new(SeenTap::default());
                let tap_guard =
                    recorded.then(|| hub.attach_recording_tap(generation, tap.clone()).unwrap());
                let hook_seen = Arc::new(Mutex::new(Vec::new()));
                let sink = hook_seen.clone();
                let hook = hooked.then(|| {
                    let run = Box::new(move |frame: &RawFrame| {
                        let entry = (frame.frame_seq, frame.integrity);
                        sink.lock().unwrap().push(entry);
                    });
                    hub.on_publish(generation, run).unwrap().unwrap()
                });
                let (feed, frames) = mpsc::channel();
                capture.start(Feed { frames, seq: 0 }, 60_000).unwrap();
                let preview = capture.subscribe_preview();
                let mut expected = Vec::new();
                for (index, pixels) in sequence.into_iter().enumerate() {
                    let seq = index as u64 + 1;
                    let is_mjpg = matches!(pixels, CapturedPixels::Jpeg { .. });
                    let decoded = if is_mjpg { StrictDecoded } else { Unverified };
                    feed.send(pixels).unwrap();
                    // 无法确认完整性的画面照常预览。
                    let shown = preview.wait_at_least(seq, LIMIT).unwrap().unwrap();
                    assert_eq!(shown.frame_seq, seq);
                    let before = hub.latest_meta(generation).unwrap();
                    assert_eq!((before.frame_seq, before.key.frame_id), (seq, seq));
                    // MJPG 可能已被存活探查解码，两种状态都如实；裸像素只有一种。
                    assert!(
                        before.integrity == decoded
                            || is_mjpg && !hooked && before.integrity == HeaderAndEndMarker
                    );
                    assert_eq!(hub.latest(generation).unwrap().integrity, decoded);
                    assert_eq!(hub.latest_meta(generation).unwrap().integrity, decoded);
                    expected.push((seq, decoded));
                }
                capture.stop(5000).unwrap();
                assert_eq!(hub.latest(generation).err(), Some(VideoError::FrameExpired));
                assert_eq!(hub.latest(generation + 1).err(), Some(VideoError::NoFrames));
                if hooked {
                    assert_eq!(*hook_seen.lock().unwrap(), expected);
                }
                if recorded {
                    // 没有同步订阅时，MJPG 入库前只检查过文件头和结束标记。
                    let stored: Vec<_> = expected
                        .iter()
                        .map(|&(seq, integrity)| match integrity {
                            StrictDecoded if !hooked => (seq, HeaderAndEndMarker),
                            other => (seq, other),
                        })
                        .collect();
                    assert_eq!(*tap.0.lock().unwrap(), stored);
                }
                drop((hook, tap_guard));
            }
        }
    }
}

/// 未解码的 MJPG 在元数据里只能是“检查过文件头和结束标记”，解码失败后不留下它的状态。
#[test]
fn pending_metadata_never_claims_a_strict_decode() {
    let bench = Bench::new();
    let hub = &bench.hub;
    let at = |ms| bench.base + Duration::from_millis(ms);
    let meta = |ms| {
        let meta = hub.latest_meta_at(1, at(ms)).unwrap();
        (meta.frame_seq, meta.integrity)
    };
    let CapturedPixels::Raw(pixels) = raw(PixelFormat::Nv12) else {
        unreachable!()
    };
    let Captured::Raw(frame) = CapturedPixels::Raw(pixels).into_captured("bench", 1, 1, 1) else {
        unreachable!()
    };
    hub.publish_raw_at(frame, at(1)).unwrap();
    assert_eq!(meta(1), (1, FrameIntegrity::Unverified));
    bench.publish(2, hollow());
    assert_eq!(meta(2), (2, FrameIntegrity::HeaderAndEndMarker));
    assert_eq!(hub.latest_at(1, at(2)).unwrap().frame_seq, 1);
    assert_eq!(meta(2), (1, FrameIntegrity::Unverified));
    bench.publish(3, good());
    assert_eq!(meta(3), (3, FrameIntegrity::HeaderAndEndMarker));
    hub.latest_at(1, at(3)).unwrap();
    assert_eq!(meta(3), (3, FrameIntegrity::StrictDecoded));
}

/// 采集线程退出前才上报的残帧也要计入本代录像。
#[test]
fn rejections_reported_while_the_source_exits_are_counted() {
    struct Exiting(u64);
    impl CaptureSource for Exiting {
        fn next_frame(&mut self, _: u64) -> Result<Arc<RawFrame>, VideoError> {
            Err(VideoError::SourceLost)
        }
        fn take_incomplete_frames(&mut self) -> u64 {
            // 首次取数在读取返回之后，第二次是退出前的末次取数。
            self.0 += 1;
            if self.0 == 2 { 2 } else { 0 }
        }
        fn stop(&mut self, _: u64) -> Result<(), VideoError> {
            Ok(())
        }
    }
    let mut capture = VideoCapture::new(NonZeroUsize::MIN, 15, 80).unwrap();
    let hub = capture.hub();
    let recording = Recording::open("exit");
    let tap = hub.attach_recorder(1, &recording.recorder).unwrap();
    capture.start(Exiting(0), 5000).unwrap();
    // 先等故障生效，确认退出由源触发，再限时回收线程。
    let deadline = Instant::now() + LIMIT;
    while hub.hard_fault(1).is_none() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    capture.stop(5000).unwrap();
    assert_eq!(recording.incomplete(), 2);
    drop(tap);
    drop(recording.recorder);
    std::fs::remove_dir_all(&recording.dir).unwrap();
}
