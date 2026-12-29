use std::{
    io::{self, Cursor, Write},
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use video_hub::{
    ActionKind, BoundedRecorder, FrameEncoding, FrameHub, FreezeInjectingReader, FreezeWindow,
    InputRoute, LatestFrameHub, PixelFormat, PlaneLayout, RawFrame, RecordedFrame, RecordedPayload,
    RecordingError, RecordingLimits, RecordingManifest, RecordingReader, RecordingTap,
    RecordingWarning, SuiteTier, VideoClock, VirtualVideoClock,
    recording::{read_actions, read_manifest, write_frame_record, write_stream_header},
};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_video_hub_{name}_{}_{}",
        std::process::id(),
        video_hub::monotonic_us()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn raw_rgba_frame(generation: u64, seq: u64, at_ms: u64, fill: u8) -> Arc<RawFrame> {
    let w = 16u32;
    let h = 12u32;
    let mut bytes = vec![0u8; (w * h * 4) as usize];
    for (i, px) in bytes.chunks_exact_mut(4).enumerate() {
        px[0] = fill;
        px[1] = fill.wrapping_add((i % 37) as u8);
        px[2] = 255u8.wrapping_sub(fill);
        px[3] = 255;
    }
    Arc::new(RawFrame {
        source_id: "test-raw".into(),
        frame_id: seq,
        frame_seq: seq,
        video_generation: generation,
        captured_at_ms: at_ms,
        width: w,
        height: h,
        pixel_format: PixelFormat::Rgba8,
        integrity: video_hub::FrameIntegrity::Generated,
        planes: vec![PlaneLayout {
            offset: 0,
            stride: w as usize * 4,
        }],
        bytes: Arc::new(bytes),
    })
}

#[test]
fn hundred_pending_mjpg_frames_persist_in_short_window_with_zero_decodes() {
    let dir = temp_dir("mjpg_100_zero_decode");
    let expected_jpegs: Vec<Arc<[u8]>> = (1..=100u64)
        .map(|seq| LatestFrameHub::encode_test_jpeg(64, 48, seq as u8))
        .collect();

    // 使用可控单调时刻锚定总线起点与每帧接收时刻：100 帧逻辑跨度固定为 200ms (< 250ms SPEC-06 探查周期)，
    // 不依赖真实墙钟耗时，避免高负载下因调度抖动误触发存活探查解码。
    let start = Instant::now();
    let hub = LatestFrameHub::new_at_for_test(NonZeroUsize::new(4).unwrap(), start);
    let generation = hub.generation();

    // 显式给足 100 帧以上缓冲预算，确保无背压且零队列锁争用。
    let limits = RecordingLimits {
        max_buffered_frames: 256,
        max_buffered_bytes: 32 * 1024 * 1024,
    };
    let manifest = RecordingManifest::new(
        "sess-mjpg-100",
        "test-mjpg",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    let recorder = BoundedRecorder::open_dir(&dir, manifest, limits, None).unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();

    let decode_counter = Arc::new(AtomicU64::new(0));
    for (idx, jpeg) in expected_jpegs.iter().enumerate() {
        let seq = (idx + 1) as u64;
        let offset_ms = seq * 2;
        hub.publish_pending_jpeg_at_for_test(
            generation,
            seq,
            1000 + offset_ms,
            start + Duration::from_millis(offset_ms),
            64,
            48,
            jpeg.clone(),
            Some(decode_counter.clone()),
        )
        .unwrap();
    }

    drop(guard);
    let stats = recorder.finish().unwrap();

    assert_eq!(
        decode_counter.load(Ordering::Acquire),
        0,
        "录制出口绝不得触发 PendingJpeg 同步全解码"
    );
    assert_eq!(stats.enqueued_frames, 100);
    assert_eq!(stats.written_frames, 100);
    assert_eq!(stats.dropped_backpressure, 0);
    assert_eq!(stats.dropped_io_error, 0);

    let saved_manifest = read_manifest(&dir).unwrap();
    assert_eq!(saved_manifest.session_id, "sess-mjpg-100");
    assert_eq!(saved_manifest.stats.unwrap().written_frames, 100);

    // 逐帧流式读回并验证原始字节、序号和按需解码完全一致。
    let mut reader = RecordingReader::open_dir(&dir).unwrap();
    let mut count = 0u64;
    while let Some(item) = reader.next_frame() {
        let frame = item.unwrap();
        count += 1;
        assert_eq!(frame.video_generation, generation);
        assert_eq!(frame.frame_seq, count);
        assert_eq!(frame.encoding, FrameEncoding::Mjpg);
        assert_eq!(frame.width, 64);
        assert_eq!(frame.height, 48);
        assert_eq!(
            frame.payload.as_slice(),
            expected_jpegs[(count - 1) as usize].as_ref()
        );
        let decoded = frame.decode_raw("replay").unwrap();
        assert_eq!(decoded.width, 64);
        assert_eq!(decoded.height, 48);
        assert_eq!(decoded.pixel_format, PixelFormat::Rgba8);
    }
    assert_eq!(count, 100);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_mjpg_liveness_probe_respects_controlled_250ms_boundary() {
    let start = Instant::now();
    let hub = LatestFrameHub::new_at_for_test(NonZeroUsize::new(2).unwrap(), start);
    let generation = hub.generation();
    let decode_counter = Arc::new(AtomicU64::new(0));
    let jpeg = LatestFrameHub::encode_test_jpeg(32, 24, 7);

    // 249ms 仍在短窗内：不触发存活探查解码。
    hub.publish_pending_jpeg_at_for_test(
        generation,
        1,
        1000,
        start + Duration::from_millis(100),
        32,
        24,
        jpeg.clone(),
        Some(decode_counter.clone()),
    )
    .unwrap();
    hub.publish_pending_jpeg_at_for_test(
        generation,
        2,
        1249,
        start + Duration::from_millis(249),
        32,
        24,
        jpeg.clone(),
        Some(decode_counter.clone()),
    )
    .unwrap();
    assert_eq!(decode_counter.load(Ordering::Acquire), 0);

    // 到达 250ms 边界：触发一次 SPEC-06 存活探查解码（证明受控时钟走真实探查逻辑）。
    hub.publish_pending_jpeg_at_for_test(
        generation,
        3,
        1250,
        start + Duration::from_millis(250),
        32,
        24,
        jpeg,
        Some(decode_counter.clone()),
    )
    .unwrap();
    assert_eq!(decode_counter.load(Ordering::Acquire), 1);
}

#[test]
fn new_generation_tap_attach_waits_for_blocking_old_callback_without_interleaving() {
    struct BlockingTap {
        entered: mpsc::Sender<()>,
        gate: Mutex<mpsc::Receiver<()>>,
        seen: Mutex<Vec<(u64, u64)>>,
    }

    impl RecordingTap for BlockingTap {
        fn on_frame(&self, frame: RecordedFrame) {
            if frame.frame_seq == 1 {
                let _ = self.entered.send(());
                let _ = self
                    .gate
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
            }
            self.seen
                .lock()
                .unwrap()
                .push((frame.video_generation, frame.frame_seq));
        }
    }

    struct CollectTap(Mutex<Vec<(u64, u64)>>);
    impl RecordingTap for CollectTap {
        fn on_frame(&self, frame: RecordedFrame) {
            self.0
                .lock()
                .unwrap()
                .push((frame.video_generation, frame.frame_seq));
        }
    }

    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let old_tap = Arc::new(BlockingTap {
        entered: entered_tx,
        gate: Mutex::new(release_rx),
        seen: Mutex::new(Vec::new()),
    });
    let new_tap = Arc::new(CollectTap(Mutex::new(Vec::new())));
    let decode_counter = Arc::new(AtomicU64::new(0));

    let old_guard = hub.attach_recording_tap(1, old_tap.clone()).unwrap();
    let jpeg = LatestFrameHub::encode_test_jpeg(32, 24, 9);

    thread::scope(|scope| {
        let h1 = &hub;
        let j1 = jpeg.clone();
        let dc = decode_counter.clone();
        let publisher = scope.spawn(move || {
            h1.publish_pending_jpeg_for_test(1, 1, 32, 24, j1, Some(dc))
                .unwrap();
        });

        // 等待旧代回调确实阻塞在 on_frame 内部。
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // 快照仍无锁可读（不触发首帧物化解码）。
        assert_eq!(hub.generation(), 1);

        // 切至新代，并在另一线程发起新代挂载（此时应等待旧回调完成）。
        let gen2 = hub.advance_generation();
        assert_eq!(gen2, 2);

        let (attaching_tx, attaching_rx) = mpsc::channel();
        let (attached_tx, attached_rx) = mpsc::channel();
        let h2 = &hub;
        let nt = new_tap.clone();
        let attacher = scope.spawn(move || {
            attaching_tx.send(()).unwrap();
            let guard2 = h2.attach_recording_tap(gen2, nt).unwrap();
            attached_tx.send(()).unwrap();
            guard2
        });

        attaching_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // 旧回调尚未放行，新代挂载不能抢先完成。
        assert!(attached_rx.recv_timeout(Duration::from_millis(40)).is_err());

        // 释放旧回调并等待双方完成。
        release_tx.send(()).unwrap();
        publisher.join().unwrap();
        attached_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let guard2 = attacher.join().unwrap();

        // 新代发布只进入 new_tap，且旧 guard drop 不会清掉新代挂载。
        drop(old_guard);
        hub.publish_pending_jpeg_for_test(gen2, 1, 32, 24, jpeg, Some(decode_counter.clone()))
            .unwrap();
        drop(guard2);
    });

    assert_eq!(decode_counter.load(Ordering::Acquire), 0);
    assert_eq!(*old_tap.seen.lock().unwrap(), vec![(1, 1)]);
    assert_eq!(*new_tap.0.lock().unwrap(), vec![(2, 1)]);
}

#[test]
fn bounded_backpressure_drops_overflow_alerts_and_never_blocks_capture() {
    struct SlowWriter {
        delay: Duration,
        writes: Arc<AtomicUsize>,
    }

    impl Write for SlowWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            // 每帧写 2 次（header + payload），只在 payload 阶段慢写。
            if buf.len() > 64 {
                thread::sleep(self.delay);
                self.writes.fetch_add(1, Ordering::Relaxed);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let sample = raw_rgba_frame(generation, 1, 10, 1);
    let frame_bytes = sample.bytes.len();
    let max_bytes = frame_bytes * 2;

    let warnings = Arc::new(Mutex::new(Vec::<RecordingWarning>::new()));
    let w_cb = warnings.clone();
    let slow_writes = Arc::new(AtomicUsize::new(0));
    let recorder = BoundedRecorder::with_writer(
        Box::new(SlowWriter {
            delay: Duration::from_millis(20),
            writes: slow_writes,
        }),
        RecordingLimits {
            max_buffered_frames: 2,
            max_buffered_bytes: max_bytes,
        },
        Some(Arc::new(move |w| {
            w_cb.lock().unwrap().push(w);
        })),
    )
    .unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();

    let started = Instant::now();
    for seq in 1..=30u64 {
        hub.publish(raw_rgba_frame(generation, seq, seq * 16, seq as u8))
            .unwrap();
    }
    let publish_elapsed = started.elapsed();

    drop(guard);
    let stats = recorder.finish().unwrap();

    // 30 帧 * 20ms = 600ms，采集线程绝不能被慢盘阻塞。
    assert!(
        publish_elapsed < Duration::from_millis(200),
        "publish thread blocked for {:?}",
        publish_elapsed
    );
    assert!(stats.peak_buffered_bytes <= max_bytes);
    assert!(stats.dropped_backpressure > 0);
    assert_eq!(
        stats.enqueued_frames + stats.dropped_backpressure,
        30,
        "every published frame is accounted for"
    );
    assert!(
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, RecordingWarning::BackpressureDrop { .. }))
    );
}

#[test]
fn disk_io_error_drops_safely_and_emits_explicit_warning() {
    struct FailingWriter {
        remaining_ok_writes: usize,
    }
    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.remaining_ok_writes > 0 {
                self.remaining_ok_writes -= 1;
                Ok(buf.len())
            } else {
                Err(io::Error::other("simulated disk full"))
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let warnings = Arc::new(Mutex::new(Vec::<RecordingWarning>::new()));
    let w_cb = warnings.clone();
    // 1 次 header 写成功 + 1 帧 (2 writes) 成功，后续磁盘满。
    let recorder = BoundedRecorder::with_writer(
        Box::new(FailingWriter {
            remaining_ok_writes: 3,
        }),
        RecordingLimits::default(),
        Some(Arc::new(move |w| {
            w_cb.lock().unwrap().push(w);
        })),
    )
    .unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();
    for seq in 1..=10u64 {
        hub.publish(raw_rgba_frame(generation, seq, seq * 16, seq as u8))
            .unwrap();
    }
    drop(guard);
    let stats = recorder.finish().unwrap();

    assert_eq!(stats.written_frames, 1);
    assert!(stats.dropped_io_error >= 1);
    assert!(
        stats
            .last_error
            .as_deref()
            .is_some_and(|m| m.contains("simulated disk full"))
    );
    assert!(
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, RecordingWarning::DiskIoError { .. }))
    );
}

#[test]
fn streaming_reader_detects_corruption_truncation_bad_jpeg_and_seq_regression() {
    // 1) 损坏校验和 & 截断帧
    let mut stream = Vec::new();
    write_stream_header(&mut stream).unwrap();
    let mut pack = Vec::new();
    let f1 = RecordedFrame {
        source_id: "s".into(),
        video_generation: 1,
        frame_id: 1,
        frame_seq: 1,
        captured_at_ms: 100,
        width: 16,
        height: 12,
        integrity: video_hub::FrameIntegrity::HeaderAndEndMarker,
        payload: RecordedPayload::Raw(raw_rgba_frame(1, 1, 100, 10)),
    };
    write_frame_record(&mut stream, &f1, &mut pack).unwrap();

    let mut bad_crc = stream.clone();
    let last = bad_crc.len() - 1;
    bad_crc[last] ^= 0xFF;
    let mut reader = RecordingReader::from_reader(Cursor::new(bad_crc)).unwrap();
    assert!(matches!(
        reader.next_frame(),
        Some(Err(RecordingError::ChecksumMismatch { frame_seq: 1, .. }))
    ));

    let truncated = stream[..stream.len() - 5].to_vec();
    let mut reader = RecordingReader::from_reader(Cursor::new(truncated)).unwrap();
    assert!(matches!(
        reader.next_frame(),
        Some(Err(RecordingError::TruncatedFrame { .. }))
    ));

    // 2) CRC 合法但 MJPG 载荷损坏 -> decode_raw 必须显式报错
    let mut bad_jpg_stream = Vec::new();
    write_stream_header(&mut bad_jpg_stream).unwrap();
    let bad_jpg = RecordedFrame {
        source_id: "s".into(),
        video_generation: 1,
        frame_id: 1,
        frame_seq: 1,
        captured_at_ms: 100,
        width: 16,
        height: 12,
        integrity: video_hub::FrameIntegrity::HeaderAndEndMarker,
        payload: RecordedPayload::Mjpg(Arc::from(vec![0xDE, 0xAD, 0xBE, 0xEF])),
    };
    write_frame_record(&mut bad_jpg_stream, &bad_jpg, &mut pack).unwrap();
    let mut reader = RecordingReader::from_reader(Cursor::new(bad_jpg_stream)).unwrap();
    let sf = reader.next_frame().unwrap().unwrap();
    assert!(matches!(
        sf.decode_raw("s"),
        Err(RecordingError::CorruptFrame { .. })
    ));

    // 3) 同代 frame_seq 回退必须被显式检出
    let mut regressed = Vec::new();
    write_stream_header(&mut regressed).unwrap();
    let f_seq5 = RecordedFrame {
        source_id: "s".into(),
        video_generation: 1,
        frame_id: 5,
        frame_seq: 5,
        captured_at_ms: 200,
        width: 16,
        height: 12,
        integrity: video_hub::FrameIntegrity::HeaderAndEndMarker,
        payload: RecordedPayload::Raw(raw_rgba_frame(1, 5, 200, 20)),
    };
    let f_seq4 = RecordedFrame {
        source_id: "s".into(),
        video_generation: 1,
        frame_id: 4,
        frame_seq: 4,
        captured_at_ms: 220,
        width: 16,
        height: 12,
        integrity: video_hub::FrameIntegrity::HeaderAndEndMarker,
        payload: RecordedPayload::Raw(raw_rgba_frame(1, 4, 220, 30)),
    };
    write_frame_record(&mut regressed, &f_seq5, &mut pack).unwrap();
    write_frame_record(&mut regressed, &f_seq4, &mut pack).unwrap();
    let mut reader = RecordingReader::from_reader(Cursor::new(regressed)).unwrap();
    assert_eq!(reader.next_frame().unwrap().unwrap().frame_seq, 5);
    assert!(matches!(
        reader.next_frame(),
        Some(Err(RecordingError::FrameSeqRegression {
            video_generation: 1,
            previous_seq: 5,
            current_seq: 4,
        }))
    ));
}

#[test]
fn action_annotations_and_freeze_injection_replay_preserve_advancing_seq_with_frozen_pixels() {
    let dir = temp_dir("freeze_inject");
    let clock = VirtualVideoClock::new(1000);
    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let manifest = RecordingManifest::new(
        "sess-freeze",
        "test-raw",
        InputRoute::Mouse,
        SuiteTier::MustPass,
    );
    let recorder =
        BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();

    // 录制 10 帧（每 20ms 一帧，像素随 seq 递增变化），并在 t=1040ms 标注 Move 动作。
    for seq in 1..=10u64 {
        let t = clock.now_ms();
        hub.publish(raw_rgba_frame(generation, seq, t, (seq * 20) as u8))
            .unwrap();
        if seq == 3 {
            recorder
                .record_action(ActionKind::Move, &clock, Some("step right".into()))
                .unwrap();
        }
        clock.advance_ms(20);
    }
    drop(guard);
    let stats = recorder.finish().unwrap();
    assert_eq!(stats.written_frames, 10);

    let actions = read_actions(&dir).unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].action, ActionKind::Move);
    assert_eq!(actions[0].at_ms, 1040);

    // 在 Move 动作时刻后注入 80ms 冻结窗 [1040, 1120)：覆盖 seq=3,4,5,6 (t=1040,1060,1080,1100)。
    let window = FreezeWindow::after_action(&actions, actions[0].event_id, 0, 80).unwrap();
    assert_eq!(
        window,
        FreezeWindow {
            start_at_ms: 1040,
            end_at_ms: 1120
        }
    );

    let reader = RecordingReader::open_dir(&dir).unwrap();
    let mut injector = FreezeInjectingReader::new(reader, vec![window]);
    let mut observed = Vec::new();
    while let Some(item) = injector.next_frame() {
        let sf = item.unwrap();
        observed.push((sf.frame_seq, sf.captured_at_ms, sf.payload[0]));
    }
    assert_eq!(observed.len(), 10);
    // seq=1,2 正常 (20, 40)；seq=3..=6 冻结为窗前末帧 (40) 但帧号和时间戳持续推进；seq=7..=10 恢复实时 (140..200)。
    assert_eq!(observed[0], (1, 1000, 20));
    assert_eq!(observed[1], (2, 1020, 40));
    assert_eq!(observed[2], (3, 1040, 40));
    assert_eq!(observed[3], (4, 1060, 40));
    assert_eq!(observed[4], (5, 1080, 40));
    assert_eq!(observed[5], (6, 1100, 40));
    assert_eq!(observed[6], (7, 1120, 140));
    assert_eq!(observed[9], (10, 1180, 200));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn on_publish_coexistence_still_persists_raw_mjpg_without_double_recording() {
    let dir = temp_dir("on_publish_coexist_mjpg");
    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let manifest = RecordingManifest::new(
        "sess-coexist",
        "test-mjpg",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    let recorder =
        BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
    let tap_guard = hub.attach_recorder(generation, &recorder).unwrap();
    let hook_seen = Arc::new(AtomicU64::new(0));
    let hs = hook_seen.clone();
    let hook_guard = hub
        .on_publish(
            generation,
            Box::new(move |_| {
                hs.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap()
        .unwrap();

    let jpegs: Vec<Arc<[u8]>> = (1..=5u64)
        .map(|s| LatestFrameHub::encode_test_jpeg(32, 24, s as u8))
        .collect();
    for (idx, jpeg) in jpegs.iter().enumerate() {
        hub.publish_pending_jpeg_for_test(generation, (idx + 1) as u64, 32, 24, jpeg.clone(), None)
            .unwrap();
    }

    drop(hook_guard);
    drop(tap_guard);
    let stats = recorder.finish().unwrap();
    assert_eq!(hook_seen.load(Ordering::Acquire), 5);
    assert_eq!(stats.written_frames, 5);

    let mut reader = RecordingReader::open_dir(&dir).unwrap();
    let mut count = 0;
    while let Some(item) = reader.next_frame() {
        let sf = item.unwrap();
        assert_eq!(sf.encoding, FrameEncoding::Mjpg);
        assert_eq!(sf.payload.as_slice(), jpegs[count].as_ref());
        count += 1;
    }
    assert_eq!(count, 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn eof_completeness_checks_reject_incomplete_and_boundary_truncated_sessions() {
    let dir = temp_dir("eof_completeness");
    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let manifest = RecordingManifest::new(
        "sess-eof",
        "test-raw",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    let recorder =
        BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();

    // 录制未完成前 status == Recording，open_dir 必须拒绝。
    assert!(matches!(
        RecordingReader::open_dir(&dir),
        Err(RecordingError::IncompleteSession { .. })
    ));

    for seq in 1..=5u64 {
        hub.publish(raw_rgba_frame(generation, seq, 100 + seq * 20, seq as u8))
            .unwrap();
    }
    drop(guard);
    let stats = recorder.finish().unwrap();
    assert_eq!(stats.written_frames, 5);

    // 整齐截断最后 1 条完整记录（保留前 4 条记录）-> 读完第 4 条在 EOF 时必须报 TruncatedSession！
    let frames_path = dir.join("frames.bin");
    let bytes = std::fs::read(&frames_path).unwrap();
    let one_record_len = (bytes.len() - 16) / 5;
    std::fs::write(&frames_path, &bytes[..bytes.len() - one_record_len]).unwrap();

    let mut reader = RecordingReader::open_dir(&dir).unwrap();
    for expected_seq in 1..=4u64 {
        assert_eq!(
            reader.next_frame().unwrap().unwrap().frame_seq,
            expected_seq
        );
    }
    assert!(matches!(
        reader.next_frame(),
        Some(Err(RecordingError::TruncatedSession {
            expected_frames: 5,
            actual_frames: 4,
            ..
        }))
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_bug3_open_dir_must_refuse_overwrite_and_preserve_existing_bundle_files() {
    let dir = temp_dir("refuse_overwrite");
    let clock = VirtualVideoClock::new(500);
    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let generation = hub.generation();
    let manifest = RecordingManifest::new(
        "sess-orig",
        "test-raw",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    let recorder =
        BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
    let guard = hub.attach_recorder(generation, &recorder).unwrap();
    for seq in 1..=3u64 {
        hub.publish(raw_rgba_frame(
            generation,
            seq,
            clock.now_ms(),
            seq as u8 * 10,
        ))
        .unwrap();
        if seq == 2 {
            recorder
                .record_action(ActionKind::Move, &clock, Some("orig".into()))
                .unwrap();
        }
        clock.advance_ms(20);
    }
    drop(guard);
    let stats = recorder.finish().unwrap();
    assert_eq!(stats.written_frames, 3);

    let orig_manifest = std::fs::read(dir.join("manifest.json")).unwrap();
    let orig_frames = std::fs::read(dir.join("frames.bin")).unwrap();
    let orig_actions = std::fs::read(dir.join("actions.jsonl")).unwrap();

    // 重复向同一目录打开录制器必须被拒绝，且绝不得破坏旧目录中的任何文件！
    let second_manifest = RecordingManifest::new(
        "sess-overwrite-attempt",
        "test-raw",
        InputRoute::Mouse,
        SuiteTier::Exploratory,
    );
    let reopen = BoundedRecorder::open_dir(&dir, second_manifest, RecordingLimits::default(), None);
    assert!(
        reopen.is_err(),
        "reopening an existing recording dir must fail"
    );
    assert_eq!(
        std::fs::read(dir.join("manifest.json")).unwrap(),
        orig_manifest
    );
    assert_eq!(std::fs::read(dir.join("frames.bin")).unwrap(), orig_frames);
    assert_eq!(
        std::fs::read(dir.join("actions.jsonl")).unwrap(),
        orig_actions
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zero_frames_cannot_complete() {
    let dir = temp_dir("zero");
    let recorder = BoundedRecorder::open_dir(
        &dir,
        RecordingManifest::new("zero", "test", InputRoute::Mouse, SuiteTier::MustPass),
        RecordingLimits::default(),
        None,
    )
    .unwrap();
    let _ = recorder.finish().unwrap();
    let m = read_manifest(&dir).unwrap();
    assert_eq!(m.status, video_hub::SessionStatus::Failed);
    assert!(m.error.is_some());
}
#[test]
fn failed_manifest_commit_leaves_incomplete_package() {
    let dir = temp_dir("manifest");
    let recorder = BoundedRecorder::open_dir(
        &dir,
        RecordingManifest::new("m", "test", InputRoute::Mouse, SuiteTier::MustPass),
        RecordingLimits::default(),
        None,
    )
    .unwrap();
    let hub = LatestFrameHub::new(NonZeroUsize::new(1).unwrap());
    let guard = hub.attach_recorder(1, &recorder).unwrap();
    hub.publish(raw_rgba_frame(1, 1, 1, 1)).unwrap();
    drop(guard);
    std::fs::create_dir(dir.join("manifest.json.tmp")).unwrap();
    assert!(recorder.finish().is_err());
    assert_eq!(
        read_manifest(&dir).unwrap().status,
        video_hub::SessionStatus::Recording
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finish_preserves_specific_error_reason_for_vision_callers() {
    let dir = temp_dir("preserve_reason");
    let recorder = BoundedRecorder::open_dir(
        &dir,
        RecordingManifest::new("r", "test", InputRoute::Mouse, SuiteTier::MustPass),
        RecordingLimits::default(),
        None,
    )
    .unwrap();
    recorder.mark_failed("采集故障: SourceLost");
    let stats = recorder.finish().unwrap();
    let manifest = read_manifest(&dir).unwrap();
    assert_eq!(manifest.status, video_hub::SessionStatus::Failed);
    assert_eq!(manifest.error.as_deref(), Some("采集故障: SourceLost"));
    assert_eq!(stats.last_error.as_deref(), Some("采集故障: SourceLost"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn monitor_stats_and_observed_video_remain_responsive_while_writer_stalls() {
    struct BlockingWriter {
        inner: std::fs::File,
        writes: usize,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }
    impl Write for BlockingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.writes == 2 {
                let (lock, cv) = &*self.release;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
            }
            self.inner.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    let dir = temp_dir("stalled_monitor");
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let writer_release = release.clone();
    let recorder = BoundedRecorder::open_dir_with_writer(
        &dir,
        RecordingManifest::new("stall", "test", InputRoute::Gamepad, SuiteTier::MustPass),
        RecordingLimits {
            max_buffered_frames: 2,
            max_buffered_bytes: 1024 * 1024,
        },
        None,
        move |file| {
            Box::new(BlockingWriter {
                inner: file,
                writes: 0,
                release: writer_release,
            })
        },
    )
    .unwrap();
    let monitor = recorder.monitor();
    let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
    let guard = hub.attach_recorder(1, &recorder).unwrap();

    for seq in 1..=20u64 {
        hub.publish(raw_rgba_frame(1, seq, 1000 + (seq - 1) * 20, seq as u8))
            .unwrap();
    }

    // Writer is completely blocked inside write(), yet monitor.stats() must
    // immediately observe backpressure drops without blocking.
    let stats = monitor.stats();
    assert!(
        stats.dropped_backpressure >= 10,
        "expected backpressure drops while stalled, got {stats:?}"
    );
    let observed = monitor.observed_video();
    assert_eq!(observed.observed_frames, 20);
    assert_eq!(observed.frame_width, Some(16));
    assert_eq!(observed.frame_height, Some(12));
    assert_eq!(observed.observed_fps_x100, Some(5000)); // 50.00 fps (20 ms period)

    drop(guard);
    // Bounded finalize must time out promptly while writer is still blocked.
    let started = Instant::now();
    let finish_stats = recorder
        .finish_bounded(Duration::from_millis(120), |_| {})
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(finish_stats.last_error.as_deref(), Some("FINALIZE_TIMEOUT"));
    assert_eq!(
        read_manifest(&dir).unwrap().status,
        video_hub::SessionStatus::Failed
    );

    // Unblock detached writer thread before cleaning up temp directory.
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    thread::sleep(Duration::from_millis(50));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Minimal counterexample for #49 Defect 2:
/// 1) A leftover regular `manifest.json.tmp` file must not prevent committing
///    the final manifest state (`Complete`/`Failed`).
/// 2) When manifest commit fails permanently (e.g. target locked on Windows
///    without `FILE_SHARE_DELETE`), `manifest.json.tmp` must be cleaned up
///    instead of being leaked on disk.
#[test]
fn repro_defect2_stale_tmp_file_recovers_and_failed_rename_cleans_tmp() {
    // Part 1: leftover regular `manifest.json.tmp` must not leave manifest stuck at `Recording`.
    {
        let dir = temp_dir("defect2_stale_tmp");
        let recorder = BoundedRecorder::open_dir(
            &dir,
            RecordingManifest::new("stale", "test", InputRoute::Gamepad, SuiteTier::MustPass),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let hub = LatestFrameHub::new(NonZeroUsize::new(1).unwrap());
        let guard = hub.attach_recorder(1, &recorder).unwrap();
        hub.publish(raw_rgba_frame(1, 1, 10, 1)).unwrap();
        drop(guard);

        // Simulate a leftover temp file from an earlier aborted commit.
        std::fs::write(dir.join("manifest.json.tmp"), b"stale partial").unwrap();

        let stats = recorder
            .finish_bounded(Duration::from_secs(2), |_| {})
            .expect("stale regular manifest.json.tmp must not block commit");
        assert_eq!(stats.written_frames, 1);
        assert_eq!(
            read_manifest(&dir).unwrap().status,
            video_hub::SessionStatus::Complete
        );
        assert!(!dir.join("manifest.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Part 2 (Windows): holding `manifest.json` open without `FILE_SHARE_DELETE`
    // (like AV/indexer/non-delete-sharing readers) blocks `MoveFileExW`.
    // Permanent lock must return Err AND clean up `manifest.json.tmp`.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        let dir = temp_dir("defect2_win_lock");
        let recorder = BoundedRecorder::open_dir(
            &dir,
            RecordingManifest::new("winlock", "test", InputRoute::Gamepad, SuiteTier::MustPass),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let hub = LatestFrameHub::new(NonZeroUsize::new(1).unwrap());
        let guard = hub.attach_recorder(1, &recorder).unwrap();
        hub.publish(raw_rgba_frame(1, 1, 10, 1)).unwrap();
        drop(guard);

        // Hold manifest.json open without FILE_SHARE_DELETE.
        let lock_handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(dir.join("manifest.json"))
            .unwrap();

        let res = recorder.finish_bounded(Duration::from_secs(2), |_| {});
        drop(lock_handle);

        assert!(
            res.is_err(),
            "permanent Windows lock on manifest.json must return Err"
        );
        assert!(
            !dir.join("manifest.json.tmp").exists(),
            "failed rename must clean up manifest.json.tmp"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
