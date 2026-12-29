//! PokoLoom 无头采集录制、本地模板标定与逐帧流式离线感知评估 CLI (`pokoloom-vision`)。

#![forbid(unsafe_code)]

use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufWriter, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use console_shutdown::ShutdownHandle;

use video_hub::{
    ActionKind, BoundedRecorder, CaptureSource, CaptureStatus, EvalPartition, FreezeWindow,
    InputRoute, RecordingLimits, RecordingManifest, RecordingReader, RecordingWarning, SuiteTier,
    SystemVideoClock, VideoCapture,
    recording::read_manifest,
    synthetic::{Fault, SyntheticSource},
};
use vision_eval::{
    calibration::{LoadedCalibration, LocalCalibrationCropSpec, RectCfg, extract_with_mask},
    evaluator::{evaluate_sessions_with_sink, resolve_freeze_windows_streaming},
};
use vision_ops::pixel::{ImageView, PixelFormat, Plane, Rect, RgbaImage, decode_image};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let result = match args[0].as_str() {
        "devices" => cmd_devices(),
        "record" => cmd_record(&args[1..]),
        "calibrate" => cmd_calibrate(&args[1..]),
        "eval" => cmd_eval(&args[1..]),
        other => Err(format!("未知子命令: {other}（使用 --help 查看帮助）").into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("错误: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "pokoloom-vision — PokoLoom 有界采集录制与逐帧流式离线感知评估工具

用法:
  pokoloom-vision devices
      列出本机可用 Windows 采集设备（MSMF / DirectShow）与 OBS 窗口（WGC）。

  pokoloom-vision record --out <DIR> [选项]
      使用 video_hub 内部有界录制出口采集原始流，支持交互式实时标注动作时刻。
      选项:
        --backend <msmf|dshow|wgc|synthetic>  采集后端（默认 msmf）
        --device <ID>                         设备路径或窗口句柄（缺省取首个可用设备）
        --session-id <ID>                     独立会话标识（默认 session-1）
        --route <gamepad|mouse>               输入路线（默认 gamepad）
        --partition <tuning|holdout>          调参/留出分集（默认 holdout）
        --tier <must-pass|exploratory>        测试集分层（默认 must-pass）
        --width <N> --height <N> --fps <N>    可选请求采集分辨率与帧率
        --max-frames-buf <N>                  有界队列最大帧数（默认 64）
        --max-bytes-buf-mb <N>                有界队列最大内存 MiB（默认 32）
        --duration-secs <N>                   自动停止时长（秒；缺省交互输入 q 停止）
      录制中标准输入每行命令（使用 VideoClock 统一单调时钟打标）:
        m [备注]  标注 Move 动作
        p [备注]  标注 Place 动作
        c [备注]  标注 CameraShift 动作
        q         停止录制并落盘
      按 Ctrl+C 或关闭控制台窗口也会停止采集并正常收尾落盘（关闭窗口等待有上限）。

  pokoloom-vision calibrate --out <LOCAL_DIR> (--image <PNG> | --recording <DIR> [--frame-seq <N>]) [矩形参数] [--locator-mask <PNG>]
      从本机单帧画面裁取局部标定模板并写入本地忽略目录（严禁提交入仓）。
      必需矩形参数 (格式 x,y,w,h):
        --search-roi, --locator-crop, --build-mode-crop, --material-crop,
        --anchor-crop, --dialog-roi, --empty-cell-crop, --occlusion-watch-roi
      可选: --route <gamepad|mouse>

  pokoloom-vision eval --recording <DIR> [--recording <DIR2> ...] [选项]
      逐帧流式读取录制包并运行 5 项基础感知判定与量化指标汇总。
      选项:
        --calibration <FILE>                         本地 calibration.json（缺省则以未标定失败安全模式运行）
        --labels <FILE>                              可选外部 labels.jsonl（缺省读各录制目录下的 labels.jsonl）
        --freeze-window <START_MS:END_MS>            注入绝对时间冻结窗（可重复）
        --freeze-after-action <EVENT_ID:OFF:DUR_MS>  按动作事件 ID 注入冻结窗（可重复，流式解析）
        --events-out <EVENTS_JSONL>                  可选流式事件明细 JSONL 输出路径
        --out <REPORT_JSON>                          保存 JSON 汇总报告路径"
    );
}

fn cmd_devices() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        println!("=== Media Foundation (msmf) ===");
        match video_hub::msmf::enumerate_devices(5_000) {
            Ok(devs) if devs.is_empty() => println!("  (无设备)"),
            Ok(devs) => {
                for (i, d) in devs.iter().enumerate() {
                    println!("  [{i}] {}  id={}", d.name, d.id);
                }
            }
            Err(e) => println!("  枚举失败: {e}"),
        }

        println!("=== DirectShow (dshow) ===");
        match video_hub::dshow::enumerate_devices(5_000) {
            Ok(devs) if devs.is_empty() => println!("  (无设备)"),
            Ok(devs) => {
                for (i, d) in devs.iter().enumerate() {
                    println!("  [{i}] {}  id={}", d.name, d.id);
                }
            }
            Err(e) => println!("  枚举失败: {e}"),
        }

        println!("=== Windows Graphics Capture (wgc) ===");
        match video_hub::wgc::enumerate_windows() {
            Ok(wins) if wins.is_empty() => println!("  (无匹配 OBS 窗口)"),
            Ok(wins) => {
                for (i, w) in wins.iter().enumerate() {
                    println!(
                        "  [{i}] {}  hwnd={} (pid={})",
                        w.title, w.hwnd, w.process_id
                    );
                }
            }
            Err(e) => println!("  枚举失败: {e}"),
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        println!("非 Windows 平台仅支持 synthetic 后端。");
        Ok(())
    }
}

fn cmd_record(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut out_dir: Option<PathBuf> = None;
    let mut backend = "msmf".to_string();
    let mut device_id: Option<String> = None;
    let mut session_id = "session-1".to_string();
    let mut route = InputRoute::Gamepad;
    let mut partition = EvalPartition::Holdout;
    let mut tier = SuiteTier::MustPass;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut fps: Option<u32> = None;
    let mut max_frames_buf: usize = 64;
    let mut max_bytes_mb: usize = 32;
    let mut duration_secs: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<String, Box<dyn std::error::Error>> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("参数 {flag} 缺少值").into())
        };
        match flag {
            "--out" => out_dir = Some(PathBuf::from(next(&mut i)?)),
            "--backend" => backend = next(&mut i)?,
            "--device" => device_id = Some(next(&mut i)?),
            "--session-id" => session_id = next(&mut i)?,
            "--route" => route = parse_route(&next(&mut i)?)?,
            "--partition" => partition = parse_partition(&next(&mut i)?)?,
            "--tier" => tier = parse_tier(&next(&mut i)?)?,
            "--width" => width = Some(next(&mut i)?.parse()?),
            "--height" => height = Some(next(&mut i)?.parse()?),
            "--fps" => fps = Some(next(&mut i)?.parse()?),
            "--max-frames-buf" => max_frames_buf = next(&mut i)?.parse()?,
            "--max-bytes-buf-mb" => max_bytes_mb = next(&mut i)?.parse()?,
            "--duration-secs" => duration_secs = Some(next(&mut i)?.parse()?),
            other => return Err(format!("record 未知参数: {other}").into()),
        }
        i += 1;
    }

    let out_dir = out_dir.ok_or("record 必须提供 --out <DIR>")?;
    let shutdown_guard =
        console_shutdown::install(|_, _| {}).map_err(|e| format!("无法接管停止信号: {e}"))?;
    let shutdown = shutdown_guard.handle();
    if shutdown.is_triggered() {
        return Err("已收到停止信号，未开始录制".into());
    }
    let limits = RecordingLimits {
        max_buffered_frames: max_frames_buf,
        max_buffered_bytes: max_bytes_mb.saturating_mul(1024 * 1024),
    };

    let capture = VideoCapture::new(NonZeroUsize::new(4).unwrap(), 15, 80)?;
    let hub = capture.hub();
    let generation = hub.generation();
    let source: Box<dyn CaptureSource> = open_capture_source(
        &backend,
        device_id.as_deref(),
        generation,
        width,
        height,
        fps,
    )?;

    let manifest =
        RecordingManifest::new(&session_id, &backend, route, tier).with_partition(partition);
    let recorder = BoundedRecorder::open_dir(
        &out_dir,
        manifest,
        limits,
        Some(Arc::new(|warning| match warning {
            RecordingWarning::BackpressureDrop {
                frame_seq,
                buffered_bytes,
                max_buffered_bytes,
                dropped_total,
            } => {
                eprintln!(
                    "[告警] 录制缓冲背压丢帧: frame_seq={frame_seq} buffered={buffered_bytes}/{max_buffered_bytes}B dropped_total={dropped_total}"
                );
            }
            RecordingWarning::DiskIoError { frame_seq, message } => {
                eprintln!("[告警] 录制写盘异常: frame_seq={frame_seq} error={message}");
            }
        })),
    )?;
    let _ = writeln!(
        io::stderr(),
        "准备录制 -> {} (backend={backend}, session={session_id}, route={route:?}, tier={tier:?})",
        out_dir.display()
    );
    let _ = io::stderr().flush();
    let res = run_record(capture, source, recorder, duration_secs, shutdown);
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    drop(shutdown_guard);
    res
}

const CLOSE_TEARDOWN_BUDGET_MS: u64 = 4_200;
const CLOSE_CAPTURE_STOP_CAP_MS: u64 = 500;
const CLOSE_MANIFEST_RESERVE_MS: u64 = 300;
const CLOSE_FINALIZE_DRAIN_CAP_MS: u64 = 2_000;

fn run_record(
    mut capture: VideoCapture,
    source: Box<dyn CaptureSource>,
    recorder: BoundedRecorder,
    duration_secs: Option<u64>,
    shutdown: ShutdownHandle,
) -> Result<(), Box<dyn std::error::Error>> {
    let hub = capture.hub();
    let generation = hub.generation();
    let mut guard = None;
    let run = (|| -> Result<(), Box<dyn std::error::Error>> {
        guard = Some(hub.attach_recorder(generation, &recorder)?);
        if shutdown.is_triggered() {
            return Ok(());
        }
        capture.start(source, 5000)?;
        if let Some(secs) = duration_secs {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(secs) {
                if shutdown.is_triggered() {
                    break;
                }
                if let CaptureStatus::Failed(error) = hub.status(generation)? {
                    return Err(error.into());
                }
                if recorder.stats().last_error.is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        } else {
            let _ = writeln!(
                io::stderr(),
                "交互标注已就绪：输入 m=Move / p=Place / c=CameraShift / q=停止录制"
            );
            let _ = io::stderr().flush();
            let clock = SystemVideoClock;
            let (tx, rx) = mpsc::channel::<io::Result<String>>();
            thread::spawn(move || {
                let stdin = io::stdin();
                for line in stdin.lock().lines() {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
            loop {
                if shutdown.is_triggered() {
                    break;
                }
                if let CaptureStatus::Failed(error) = hub.status(generation)? {
                    return Err(error.into());
                }
                if recorder.stats().last_error.is_some() {
                    break;
                }
                let line = match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ok(line)) => line,
                    Ok(Err(err)) => {
                        if shutdown.is_triggered() {
                            break;
                        }
                        return Err(err.into());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if shutdown.is_triggered() {
                    break;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut parts = trimmed.splitn(2, char::is_whitespace);
                let cmd = parts.next().unwrap_or("");
                let note = parts
                    .next()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                match cmd {
                    "q" | "quit" | "exit" => break,
                    "m" | "move" => {
                        let ev = recorder.record_action(ActionKind::Move, &clock, note)?;
                        let _ = writeln!(
                            io::stderr(),
                            "已标注 Move: event_id={} at_ms={}",
                            ev.event_id,
                            ev.at_ms
                        );
                    }
                    "p" | "place" => {
                        let ev = recorder.record_action(ActionKind::Place, &clock, note)?;
                        let _ = writeln!(
                            io::stderr(),
                            "已标注 Place: event_id={} at_ms={}",
                            ev.event_id,
                            ev.at_ms
                        );
                    }
                    "c" | "camera" => {
                        let ev = recorder.record_action(ActionKind::CameraShift, &clock, note)?;
                        let _ = writeln!(
                            io::stderr(),
                            "已标注 CameraShift: event_id={} at_ms={}",
                            ev.event_id,
                            ev.at_ms
                        );
                    }
                    other => {
                        let ev = recorder.record_action(
                            ActionKind::Custom(other.into()),
                            &clock,
                            note,
                        )?;
                        let _ = writeln!(
                            io::stderr(),
                            "已标注 Custom({other}): event_id={} at_ms={}",
                            ev.event_id,
                            ev.at_ms
                        );
                    }
                }
            }
        }

        Ok(())
    })();
    if let Err(err) = run {
        recorder.mark_failed(err.to_string());
    }
    // stop 会换代，必须先读本代末态。故障、中断与正常退出均走同一排空路径。
    let status = hub.status(generation);
    if !matches!(status, Ok(CaptureStatus::Live)) {
        recorder.mark_failed(format!("录制结束时采集不可用: {status:?}"));
    }
    let stop_timeout_ms = match shutdown.close_started_at() {
        Some(close_at) => {
            let pre_manifest =
                Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS - CLOSE_MANIFEST_RESERVE_MS)
                    .saturating_sub(Instant::now().saturating_duration_since(close_at));
            pre_manifest
                .min(Duration::from_millis(CLOSE_CAPTURE_STOP_CAP_MS))
                .as_millis()
                .min(u128::from(u64::MAX)) as u64
        }
        None => 2000,
    };
    if let Err(err) = capture.stop(stop_timeout_ms) {
        recorder.mark_failed(err.to_string());
    }
    drop(guard);
    let stats = match shutdown.close_started_at() {
        Some(close_at) => {
            let pre_manifest =
                Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS - CLOSE_MANIFEST_RESERVE_MS)
                    .saturating_sub(Instant::now().saturating_duration_since(close_at));
            let drain = pre_manifest.min(Duration::from_millis(CLOSE_FINALIZE_DRAIN_CAP_MS));
            let deadline = close_at + Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS);
            recorder.finish_bounded_with_deadline(drain, Some(deadline), |_| {})?
        }
        None => recorder.finish()?,
    };
    let summary = serde_json::to_string_pretty(&stats)?;
    let _ = writeln!(io::stdout(), "{summary}");
    let _ = io::stdout().flush();
    for notice in stats.integrity_notices() {
        let _ = writeln!(io::stderr(), "{notice}");
    }
    if let Some(error) = stats.last_error {
        return Err(error.into());
    }
    Ok(())
}

fn open_capture_source(
    backend: &str,
    // 仅 Windows 采集后端读取设备标识。
    #[cfg_attr(not(windows), allow(unused_variables))] device_id: Option<&str>,
    generation: u64,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
) -> Result<Box<dyn CaptureSource>, Box<dyn std::error::Error>> {
    match backend {
        "synthetic" => {
            let w = width.unwrap_or(640);
            let h = height.unwrap_or(360);
            let f = fps.unwrap_or(30);
            Ok(Box::new(SyntheticSource::color_bars(
                "synthetic-bars",
                generation,
                w,
                h,
                f,
                Fault::None,
            )?))
        }
        #[cfg(windows)]
        "msmf" => {
            let id = match device_id {
                Some(id) => id.to_string(),
                None => {
                    video_hub::msmf::enumerate_devices(5_000)?
                        .into_iter()
                        .next()
                        .ok_or("未找到可用 MSMF 采集设备")?
                        .id
                }
            };
            let mode = match (width, height, fps) {
                (Some(w), Some(h), Some(f)) => Some(video_hub::DeviceMode {
                    width: w,
                    height: h,
                    fps_numerator: f,
                    fps_denominator: 1,
                }),
                _ => None,
            };
            Ok(Box::new(video_hub::msmf::open(
                id, mode, generation, 5_000,
            )?))
        }
        #[cfg(windows)]
        "dshow" => {
            let id = match device_id {
                Some(id) => id.to_string(),
                None => {
                    video_hub::dshow::enumerate_devices(5_000)?
                        .into_iter()
                        .next()
                        .ok_or("未找到可用 DirectShow 采集设备")?
                        .id
                }
            };
            let mode = match (width, height, fps) {
                (Some(w), Some(h), Some(f)) => Some(video_hub::DeviceMode {
                    width: w,
                    height: h,
                    fps_numerator: f,
                    fps_denominator: 1,
                }),
                _ => None,
            };
            Ok(Box::new(video_hub::dshow::open(
                id, mode, generation, 5_000,
            )?))
        }
        #[cfg(windows)]
        "wgc" => {
            let windows = video_hub::wgc::enumerate_windows()?;
            let window = match device_id {
                Some(id) => {
                    let want_hwnd: isize = id.parse()?;
                    windows
                        .into_iter()
                        .find(|w| w.hwnd == want_hwnd)
                        .ok_or_else(|| format!("未找到 hwnd={want_hwnd} 的匹配 OBS 窗口"))?
                }
                None => windows
                    .into_iter()
                    .next()
                    .ok_or("未找到可用 WGC OBS 窗口")?,
            };
            Ok(Box::new(video_hub::wgc::open(window, generation, 5_000)?))
        }
        other => Err(format!("不支持的采集后端: {other}").into()),
    }
}

fn cmd_calibrate(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut out_dir: Option<PathBuf> = None;
    let mut image_path: Option<PathBuf> = None;
    let mut locator_mask: Option<PathBuf> = None;
    let mut recording_dir: Option<PathBuf> = None;
    let mut frame_seq: Option<u64> = None;
    let mut route = InputRoute::Gamepad;
    let mut search_roi: Option<RectCfg> = None;
    let mut locator_crop: Option<RectCfg> = None;
    let mut build_mode_crop: Option<RectCfg> = None;
    let mut material_crop: Option<RectCfg> = None;
    let mut anchor_crop: Option<RectCfg> = None;
    let mut dialog_roi: Option<RectCfg> = None;
    let mut empty_cell_crop: Option<RectCfg> = None;
    let mut occlusion_watch_roi: Option<RectCfg> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<String, Box<dyn std::error::Error>> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("参数 {flag} 缺少值").into())
        };
        match flag {
            "--out" => out_dir = Some(PathBuf::from(next(&mut i)?)),
            "--image" => image_path = Some(PathBuf::from(next(&mut i)?)),
            "--recording" => recording_dir = Some(PathBuf::from(next(&mut i)?)),
            "--frame-seq" => frame_seq = Some(next(&mut i)?.parse()?),
            "--route" => route = parse_route(&next(&mut i)?)?,
            "--search-roi" => search_roi = Some(parse_rect(&next(&mut i)?)?),
            "--locator-mask" => locator_mask = Some(PathBuf::from(next(&mut i)?)),
            "--locator-crop" => locator_crop = Some(parse_rect(&next(&mut i)?)?),
            "--build-mode-crop" => build_mode_crop = Some(parse_rect(&next(&mut i)?)?),
            "--material-crop" => material_crop = Some(parse_rect(&next(&mut i)?)?),
            "--anchor-crop" => anchor_crop = Some(parse_rect(&next(&mut i)?)?),
            "--dialog-roi" => dialog_roi = Some(parse_rect(&next(&mut i)?)?),
            "--empty-cell-crop" => empty_cell_crop = Some(parse_rect(&next(&mut i)?)?),
            "--occlusion-watch-roi" => occlusion_watch_roi = Some(parse_rect(&next(&mut i)?)?),
            other => return Err(format!("calibrate 未知参数: {other}").into()),
        }
        i += 1;
    }

    let out_dir = out_dir.ok_or("calibrate 必须提供 --out <LOCAL_DIR>")?;
    let frame: RgbaImage = if let Some(path) = image_path {
        let bytes = fs::read(path)?;
        decode_image(&bytes)?
    } else if let Some(rec_dir) = recording_dir {
        read_single_frame_rgba(&rec_dir, frame_seq)?
    } else {
        return Err("calibrate 必须提供 --image 或 --recording".into());
    };

    let spec = LocalCalibrationCropSpec {
        input_route: route,
        search_roi: search_roi.ok_or("缺少 --search-roi")?,
        locator_crop: locator_crop.ok_or("缺少 --locator-crop")?,
        build_mode_crop: build_mode_crop.ok_or("缺少 --build-mode-crop")?,
        material_crop: material_crop.ok_or("缺少 --material-crop")?,
        anchor_crop: anchor_crop.ok_or("缺少 --anchor-crop")?,
        dialog_roi: dialog_roi.ok_or("缺少 --dialog-roi")?,
        empty_cell_crop: empty_cell_crop.ok_or("缺少 --empty-cell-crop")?,
        occlusion_watch_roi: occlusion_watch_roi.ok_or("缺少 --occlusion-watch-roi")?,
    };
    let cfg_path = extract_with_mask(&frame, &spec, &out_dir, locator_mask.as_deref())?;
    println!(
        "已生成本地标定配置（仅存本地，严禁入仓）: {}",
        cfg_path.display()
    );
    Ok(())
}

fn read_single_frame_rgba(
    recording_dir: &Path,
    target_seq: Option<u64>,
) -> Result<RgbaImage, Box<dyn std::error::Error>> {
    let mut reader = RecordingReader::open_dir(recording_dir)?;
    while let Some(item) = reader.next_frame() {
        let sf = item?;
        if target_seq.is_none_or(|want| sf.frame_seq == want) {
            let raw = sf.decode_raw("calibrate")?;
            let format = match raw.pixel_format {
                video_hub::PixelFormat::Bgra8 => PixelFormat::Bgra8,
                video_hub::PixelFormat::Rgba8 => PixelFormat::Rgba8,
                video_hub::PixelFormat::Gray8 => PixelFormat::Gray8,
                video_hub::PixelFormat::Yuy2 => PixelFormat::Yuy2,
                video_hub::PixelFormat::Nv12 => PixelFormat::Nv12,
            };
            let first = raw.planes[0];
            let uv = raw.planes.get(1).map(|p| Plane {
                offset: p.offset,
                stride: p.stride,
            });
            let view = ImageView::new(
                &raw.bytes,
                raw.width,
                raw.height,
                format,
                Plane {
                    offset: first.offset,
                    stride: first.stride,
                },
                uv,
            )?;
            return Ok(view.crop_rgba(Rect::full(raw.width, raw.height))?);
        }
    }
    Err("未在录制包中找到目标帧".into())
}

fn cmd_eval(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut recordings: Vec<PathBuf> = Vec::new();
    let mut calibration_path: Option<PathBuf> = None;
    let mut labels_path: Option<PathBuf> = None;
    let mut raw_windows: Vec<FreezeWindow> = Vec::new();
    let mut action_windows: Vec<(u64, u64, u64)> = Vec::new();
    let mut events_out: Option<PathBuf> = None;
    let mut out_report: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<String, Box<dyn std::error::Error>> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("参数 {flag} 缺少值").into())
        };
        match flag {
            "--recording" => recordings.push(PathBuf::from(next(&mut i)?)),
            "--calibration" => calibration_path = Some(PathBuf::from(next(&mut i)?)),
            "--labels" => labels_path = Some(PathBuf::from(next(&mut i)?)),
            "--freeze-window" => raw_windows.push(parse_freeze_window(&next(&mut i)?)?),
            "--freeze-after-action" => {
                action_windows.push(parse_freeze_after_action(&next(&mut i)?)?)
            }
            "--events-out" => events_out = Some(PathBuf::from(next(&mut i)?)),
            "--out" => out_report = Some(PathBuf::from(next(&mut i)?)),
            other => return Err(format!("eval 未知参数: {other}").into()),
        }
        i += 1;
    }

    if recordings.is_empty() {
        return Err("eval 至少需要提供一个 --recording <DIR>".into());
    }

    if recordings.len() > 1 && labels_path.is_some() {
        return Err("多个 --recording 不可共用 --labels，请在各录制目录提供 labels.jsonl".into());
    }
    let calibration = calibration_path.map(LoadedCalibration::load).transpose()?;

    let mut windows_per_session = Vec::with_capacity(recordings.len());
    for rec in &recordings {
        let mut session_windows = raw_windows.clone();
        if !action_windows.is_empty() {
            let manifest = read_manifest(rec)?;
            let resolved = resolve_freeze_windows_streaming(
                rec.join(&manifest.actions_file),
                &action_windows,
            )?;
            session_windows.extend(resolved);
        }
        windows_per_session.push(session_windows);
    }

    let labels_slice: Vec<Option<&Path>> =
        recordings.iter().map(|_| labels_path.as_deref()).collect();
    let mut events_writer = match &events_out {
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            Some(BufWriter::new(File::create(path)?))
        }
        None => None,
    };
    let report = evaluate_sessions_with_sink(
        &recordings,
        calibration,
        &windows_per_session,
        &labels_slice,
        events_writer.as_mut().map(|w| w as &mut dyn Write),
    )?;
    if let Some(mut w) = events_writer {
        w.flush()?;
    }
    let json = serde_json::to_string_pretty(&report)?;
    if let Some(out) = out_report {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&out, &json)?;
        eprintln!("评估报告已写入: {}", out.display());
    }
    println!("{json}");
    for session in &report.sessions {
        match session.unverified_frames {
            Some(0) => {}
            Some(n) => eprintln!("[提示] {}: {n} 帧无法确认传输是否完整", session.session_id),
            None => eprintln!("[提示] {}: 录制时未检查画面完整性", session.session_id),
        }
    }
    if !report.valid {
        return Err(format!(
            "评估有效性门禁未通过: {}",
            report.validity_issues.join("; ")
        )
        .into());
    }
    Ok(())
}

fn parse_route(s: &str) -> Result<InputRoute, Box<dyn std::error::Error>> {
    match s.to_ascii_lowercase().as_str() {
        "gamepad" => Ok(InputRoute::Gamepad),
        "mouse" => Ok(InputRoute::Mouse),
        _ => Err(format!("无效 --route: {s}（应为 gamepad 或 mouse）").into()),
    }
}

fn parse_partition(s: &str) -> Result<EvalPartition, Box<dyn std::error::Error>> {
    match s.to_ascii_lowercase().as_str() {
        "tuning" => Ok(EvalPartition::Tuning),
        "holdout" => Ok(EvalPartition::Holdout),
        _ => Err(format!("无效 --partition: {s}（应为 tuning 或 holdout）").into()),
    }
}

fn parse_tier(s: &str) -> Result<SuiteTier, Box<dyn std::error::Error>> {
    match s.to_ascii_lowercase().as_str() {
        "must-pass" | "must_pass" => Ok(SuiteTier::MustPass),
        "exploratory" => Ok(SuiteTier::Exploratory),
        _ => Err(format!("无效 --tier: {s}（应为 must-pass 或 exploratory）").into()),
    }
}

fn parse_rect(s: &str) -> Result<RectCfg, Box<dyn std::error::Error>> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("矩形格式错误: {s}（应为 x,y,w,h）").into());
    }
    Ok(RectCfg {
        x: parts[0].parse()?,
        y: parts[1].parse()?,
        width: parts[2].parse()?,
        height: parts[3].parse()?,
    })
}

fn parse_freeze_window(s: &str) -> Result<FreezeWindow, Box<dyn std::error::Error>> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 {
        return Err(format!("冻结窗格式错误: {s}（应为 start_ms:end_ms）").into());
    }
    let start_at_ms: u64 = parts[0].parse()?;
    let end_at_ms: u64 = parts[1].parse()?;
    if start_at_ms >= end_at_ms {
        return Err(
            format!("冻结窗无效: start_ms({start_at_ms}) 必须小于 end_ms({end_at_ms})").into(),
        );
    }
    Ok(FreezeWindow {
        start_at_ms,
        end_at_ms,
    })
}

fn parse_freeze_after_action(s: &str) -> Result<(u64, u64, u64), Box<dyn std::error::Error>> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return Err(format!("动作冻结格式错误: {s}（应为 event_id:offset_ms:duration_ms）").into());
    }
    Ok((parts[0].parse()?, parts[1].parse()?, parts[2].parse()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timed_recording_checks_disconnect_and_terminal_status() {
        for (fault, secs) in [
            (Fault::DisconnectAfter(3), 30),
            (Fault::NoFramesAfter(3), 2),
        ] {
            let capture = VideoCapture::new(NonZeroUsize::MIN, 15, 80).unwrap();
            let source = SyntheticSource::color_bars("test", 1, 80, 48, 30, fault).unwrap();
            let dir = env::temp_dir().join(format!(
                "pokoloom_timed_{}_{}",
                std::process::id(),
                video_hub::monotonic_us()
            ));
            let recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new("timed", "test", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            let start = Instant::now();
            assert!(
                run_record(
                    capture,
                    Box::new(source),
                    recorder,
                    Some(secs),
                    ShutdownHandle::detached()
                )
                .is_err()
            );
            assert!(start.elapsed() < Duration::from_secs(8));
            let manifest = read_manifest(&dir).unwrap();
            assert_eq!(manifest.written_frames, 3);
            assert_eq!(manifest.status, video_hub::SessionStatus::Failed);
            assert!(manifest.error.is_some());
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn shutdown_handle_stops_timed_recording_cleanly_with_complete_manifest() {
        use console_shutdown::{Coordinator, ShutdownEvent};

        let capture = VideoCapture::new(NonZeroUsize::MIN, 15, 80).unwrap();
        let source = SyntheticSource::color_bars("test", 1, 80, 48, 30, Fault::None).unwrap();
        let dir = env::temp_dir().join(format!(
            "pokoloom_vision_shutdown_{}_{}",
            std::process::id(),
            video_hub::monotonic_us()
        ));
        let recorder = BoundedRecorder::open_dir(
            &dir,
            RecordingManifest::new("shut", "test", InputRoute::Gamepad, SuiteTier::MustPass),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let coord = Coordinator::new(Duration::from_secs(2), |_, _| {});
        let handle = ShutdownHandle::from_coordinator(coord.clone());
        let trigger_coord = coord.clone();
        let frames_path = dir.join("frames.bin");
        let trigger = thread::spawn(move || {
            let wait = Instant::now();
            while wait.elapsed() < Duration::from_secs(3) {
                if fs::metadata(&frames_path).is_ok_and(|m| m.len() > 128) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let _ = trigger_coord.handle_event(ShutdownEvent::Interrupt);
        });
        let started = Instant::now();
        run_record(capture, Box::new(source), recorder, Some(60), handle).unwrap();
        trigger.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        let manifest = read_manifest(&dir).unwrap();
        assert_eq!(manifest.status, video_hub::SessionStatus::Complete);
        assert!(manifest.written_frames > 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
