#![forbid(unsafe_code)]

use input_port::{
    cli::{
        CONNECTION_VALUE_FLAGS, ConnectionConfig, FAILED, Interrupt, USAGE, list_available_ports,
        number, parse_connection_config, policy_error_text, port_device_path, port_short_name,
    },
    easycon::sim::SimEasyCon,
    port::{ConnectOptions, DeviceKind, InputPort},
    sim::SimLink,
};
use pokoloom_record::{
    CommandSource, FINALIZE_TIMEOUT_MS, FIRST_FRAME_TIMEOUT_MS, SLOW_DISK_DROP_THRESHOLD,
    SessionConfig, export_action, export_window, run_session,
};
use std::{
    collections::HashMap,
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use video_hub::{
    BoundedRecorder, CaptureSource, RecordingLimits,
    synthetic::{Fault as VideoFault, SyntheticSource},
};

const HELP: &str = "\
用法：
  pokoloom-record ports
  pokoloom-record devices
  pokoloom-record record [连接与录制选项] <六项上限>
  pokoloom-record export --recording <DIR> (--action <ID> | --from-ms <MS> --to-ms <MS>) [选项]

连接选项（默认使用模拟器）：
  --sim                                使用模拟器
  --port <串口> --confirm-real-device  操作真实设备，两项缺一不可
  --device <twinjoy|easycon>           开发板类型，默认 twinjoy；easycon 只支持 controller

六项上限（全部必填，没有默认值，与 pokoloom-input 一致）：
  --route <controller|mouse>    路线
  --place-button <A|R|L>        放置键：controller 用 A，mouse 用 R 或 L
  --place-hold-ms <毫秒>        放置按住时长，最长 150，easycon 最短 45
  --max-move-ms <毫秒>          单次移动最长时间，easycon 不能小于 45
  --max-axis <1..1500>          摇杆最大幅度
  --max-nudge <单位>            单次最大位移
  --mouse-gain <10..1000>       鼠标增益

录制选项：
  --out <DIR>                           输出目录（默认 recordings/ 下新建不冲突目录）
  --video|--source <synthetic|msmf|dshow|wgc>  视频来源（默认 synthetic）
  --video-device <ID|HWND>              真实采集设备 ID 或 WGC 窗口句柄
  --width <N> --height <N> --fps <N>    可选请求尺寸与帧率（synthetic/msmf/dshow）
  --command <CMD>                       脚本命令（可重复；缺省从标准输入读取）

导出选项：
  --recording <DIR>   录制目录
  --action <ID>       按动作编号导出（与 --from-ms/--to-ms 二选一）
  --before-ms <MS>    动作前窗口毫秒（默认 1000）
  --after-ms <MS>     动作后窗口毫秒（默认 1000）
  --from-ms <MS>      起始单调毫秒
  --to-ms <MS>        结束单调毫秒
  --out <DIR>         导出目录（拒绝覆盖已有目录）

退出码：0 正常，1 失败，2 用法错误，3 未确认松键";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VideoBackend {
    Synthetic,
    Msmf,
    Dshow,
    Wgc,
}

impl VideoBackend {
    fn as_str(self) -> &'static str {
        match self {
            Self::Synthetic => "synthetic",
            Self::Msmf => "msmf",
            Self::Dshow => "dshow",
            Self::Wgc => "wgc",
        }
    }
}

#[derive(Debug)]
struct RecordArgs {
    out: Option<PathBuf>,
    connection: ConnectionConfig,
    video: VideoBackend,
    video_device: Option<String>,
    requested_video: Option<(u32, u32, u32)>,
    commands: Vec<String>,
}

#[derive(Debug)]
struct ExportArgs {
    recording: PathBuf,
    output: PathBuf,
    action: Option<u64>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    before_ms: u64,
    after_ms: u64,
}

fn main() -> ExitCode {
    ExitCode::from(run())
}

fn run() -> u8 {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .unwrap_or_else(|| "<非 UTF-8 参数>".into())
        })
        .collect();
    let Some(command) = args.first().map(String::as_str) else {
        let _ = writeln!(io::stdout(), "{HELP}");
        return USAGE;
    };
    match command {
        "-h" | "--help" | "help" => {
            let _ = writeln!(io::stdout(), "{HELP}");
            0
        }
        "ports" => cmd_ports(),
        "devices" => cmd_devices(),
        "record" => match parse_record_args(&args[1..]) {
            Ok(parsed) => cmd_record(parsed),
            Err(message) => {
                let _ = writeln!(io::stderr(), "{message}\n使用 --help 查看用法");
                USAGE
            }
        },
        "export" => match parse_export_args(&args[1..]) {
            Ok(parsed) => cmd_export(parsed),
            Err(message) => {
                let _ = writeln!(io::stderr(), "{message}\n使用 --help 查看用法");
                USAGE
            }
        },
        _ => {
            let _ = writeln!(
                io::stderr(),
                "未知子命令（应为 record / export / ports / devices）"
            );
            USAGE
        }
    }
}

fn cmd_ports() -> u8 {
    match list_available_ports() {
        Ok(ports) if ports.is_empty() => {
            let _ = writeln!(io::stdout(), "没有找到串口");
            0
        }
        Ok(ports) => {
            let _ = writeln!(io::stdout(), "{}", ports.join("\n"));
            0
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "无法列出串口（{}）", error.kind());
            FAILED
        }
    }
}

fn cmd_devices() -> u8 {
    #[cfg(windows)]
    {
        let _ = writeln!(io::stdout(), "=== Media Foundation (msmf) ===");
        match video_hub::msmf::enumerate_devices(5_000) {
            Ok(devs) if devs.is_empty() => {
                let _ = writeln!(io::stdout(), "  (无设备)");
            }
            Ok(devs) => {
                for (i, d) in devs.iter().enumerate() {
                    let _ = writeln!(io::stdout(), "  [{i}] {}  id={}", d.name, d.id);
                }
            }
            Err(e) => {
                let _ = writeln!(io::stdout(), "  枚举失败: {e}");
            }
        }
        let _ = writeln!(io::stdout(), "=== DirectShow (dshow) ===");
        match video_hub::dshow::enumerate_devices(5_000) {
            Ok(devs) if devs.is_empty() => {
                let _ = writeln!(io::stdout(), "  (无设备)");
            }
            Ok(devs) => {
                for (i, d) in devs.iter().enumerate() {
                    let _ = writeln!(io::stdout(), "  [{i}] {}  id={}", d.name, d.id);
                }
            }
            Err(e) => {
                let _ = writeln!(io::stdout(), "  枚举失败: {e}");
            }
        }
        let _ = writeln!(io::stdout(), "=== Windows Graphics Capture (wgc) ===");
        match video_hub::wgc::enumerate_windows() {
            Ok(wins) if wins.is_empty() => {
                let _ = writeln!(io::stdout(), "  (无匹配 OBS 窗口)");
            }
            Ok(wins) => {
                for (i, w) in wins.iter().enumerate() {
                    let _ = writeln!(
                        io::stdout(),
                        "  [{i}] {}  hwnd={} (pid={})",
                        w.title,
                        w.hwnd,
                        w.process_id
                    );
                }
            }
            Err(e) => {
                let _ = writeln!(io::stdout(), "  枚举失败: {e}");
            }
        }
        0
    }
    #[cfg(not(windows))]
    {
        let _ = writeln!(io::stdout(), "非 Windows 平台仅支持 synthetic 后端。");
        0
    }
}

fn parse_record_args(args: &[String]) -> Result<RecordArgs, String> {
    let mut connection_values = HashMap::new();
    let (mut sim, mut confirmed) = (false, false);
    let mut out = None;
    let mut video = VideoBackend::Synthetic;
    let mut video_device = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut fps: Option<u32> = None;
    let mut commands = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<&str, String> {
            *idx += 1;
            args.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| format!("{flag} 缺少数值"))
        };
        match flag {
            "--sim" => sim = true,
            "--confirm-real-device" => confirmed = true,
            _ if CONNECTION_VALUE_FLAGS.contains(&flag) => {
                let value = next(&mut i)?;
                if connection_values.insert(flag, value).is_some() {
                    return Err(format!("{flag} 重复"));
                }
            }
            "--out" => {
                if out.replace(PathBuf::from(next(&mut i)?)).is_some() {
                    return Err("--out 重复".into());
                }
            }
            "--video" | "--source" => {
                video = match next(&mut i)? {
                    "synthetic" => VideoBackend::Synthetic,
                    "msmf" => VideoBackend::Msmf,
                    "dshow" => VideoBackend::Dshow,
                    "wgc" => VideoBackend::Wgc,
                    _ => return Err("--video 仅支持 synthetic / msmf / dshow / wgc".into()),
                };
            }
            "--video-device" => {
                if video_device.replace(next(&mut i)?.to_owned()).is_some() {
                    return Err("--video-device 重复".into());
                }
            }
            "--width" => {
                let val: u32 = number("--width", next(&mut i)?)?;
                if val == 0 {
                    return Err("--width 必须大于 0".into());
                }
                width = Some(val);
            }
            "--height" => {
                let val: u32 = number("--height", next(&mut i)?)?;
                if val == 0 {
                    return Err("--height 必须大于 0".into());
                }
                height = Some(val);
            }
            "--fps" => {
                let val: u32 = number("--fps", next(&mut i)?)?;
                if !(1..=1000).contains(&val) {
                    return Err("--fps 须在 1..=1000 之间".into());
                }
                fps = Some(val);
            }
            "--command" => commands.push(next(&mut i)?.to_owned()),
            _ => return Err("未知选项".into()),
        }
        i += 1;
    }

    let connection = parse_connection_config(&connection_values, sim, confirmed)?;
    connection
        .device
        .check_automation(connection.route, connection.limits)
        .map_err(policy_error_text)?;

    if !cfg!(windows) && video != VideoBackend::Synthetic {
        return Err("当前平台仅支持 synthetic 视频来源".into());
    }
    if video == VideoBackend::Synthetic && video_device.is_some() {
        return Err("synthetic 视频来源不使用 --video-device".into());
    }
    if video != VideoBackend::Synthetic && video_device.is_none() {
        return Err("真实视频来源必须指定 --video-device".into());
    }

    let requested_video = match video {
        VideoBackend::Synthetic => {
            Some((width.unwrap_or(64), height.unwrap_or(48), fps.unwrap_or(30)))
        }
        VideoBackend::Msmf | VideoBackend::Dshow => match (width, height, fps) {
            (None, None, None) => None,
            (Some(w), Some(h), Some(f)) => Some((w, h, f)),
            _ => return Err("--width / --height / --fps 须同时指定或同时省略".into()),
        },
        VideoBackend::Wgc => {
            if width.is_some() || height.is_some() || fps.is_some() {
                return Err("wgc 窗口采集不支持指定 --width / --height / --fps".into());
            }
            None
        }
    };

    Ok(RecordArgs {
        out,
        connection,
        video,
        video_device,
        requested_video,
        commands,
    })
}

fn parse_export_args(args: &[String]) -> Result<ExportArgs, String> {
    let mut recording = None;
    let mut output = None;
    let mut action = None;
    let mut from_ms = None;
    let mut to_ms = None;
    let mut before_ms = 1000;
    let mut after_ms = 1000;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize| -> Result<&str, String> {
            *idx += 1;
            args.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| format!("{flag} 缺少数值"))
        };
        match flag {
            "--recording" => recording = Some(PathBuf::from(next(&mut i)?)),
            "--out" => output = Some(PathBuf::from(next(&mut i)?)),
            "--action" => action = Some(number("--action", next(&mut i)?)?),
            "--from-ms" => from_ms = Some(number("--from-ms", next(&mut i)?)?),
            "--to-ms" => to_ms = Some(number("--to-ms", next(&mut i)?)?),
            "--before-ms" => before_ms = number("--before-ms", next(&mut i)?)?,
            "--after-ms" => after_ms = number("--after-ms", next(&mut i)?)?,
            _ => return Err("未知导出选项".into()),
        }
        i += 1;
    }
    let recording = recording.ok_or_else(|| "缺少 --recording".to_owned())?;
    if action.is_some() == (from_ms.is_some() || to_ms.is_some()) {
        return Err("--action 与 --from-ms/--to-ms 须二选一".into());
    }
    if action.is_none() && (from_ms.is_none() || to_ms.is_none()) {
        return Err("按时间导出须同时提供 --from-ms 与 --to-ms".into());
    }
    let output = output.unwrap_or_else(|| {
        recording
            .parent()
            .unwrap_or(Path::new("."))
            .join(format!("export-{}", action.unwrap_or(0)))
    });
    Ok(ExportArgs {
        recording,
        output,
        action,
        from_ms,
        to_ms,
        before_ms,
        after_ms,
    })
}

fn unique_recording_dir(parent: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for n in 0..1000u32 {
        let p = parent.join(format!("rec-{stamp}-{}-{n}", std::process::id()));
        if !p.exists() {
            return Ok(p);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "recording directory exhausted",
    ))
}

fn open_video_source(
    video: VideoBackend,
    device: Option<&str>,
    requested_video: Option<(u32, u32, u32)>,
    generation: u64,
) -> Result<Box<dyn CaptureSource>, String> {
    match video {
        VideoBackend::Synthetic => {
            let (w, h, fps) = requested_video.unwrap_or((64, 48, 30));
            SyntheticSource::color_bars("synthetic", generation, w, h, fps, VideoFault::None)
                .map(|source| Box::new(source) as Box<dyn CaptureSource>)
                .map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        VideoBackend::Msmf => {
            let id = device.ok_or_else(|| "缺少 MSMF 设备标识".to_owned())?;
            let mode = requested_video.map(|(width, height, fps)| video_hub::DeviceMode {
                width,
                height,
                fps_numerator: fps,
                fps_denominator: 1,
            });
            video_hub::msmf::open(id.to_owned(), mode, generation, FIRST_FRAME_TIMEOUT_MS)
                .map(|source| Box::new(source) as Box<dyn CaptureSource>)
                .map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        VideoBackend::Dshow => {
            let id = device.ok_or_else(|| "缺少 DirectShow 设备标识".to_owned())?;
            let mode = requested_video.map(|(width, height, fps)| video_hub::DeviceMode {
                width,
                height,
                fps_numerator: fps,
                fps_denominator: 1,
            });
            video_hub::dshow::open(id.to_owned(), mode, generation, FIRST_FRAME_TIMEOUT_MS)
                .map(|source| Box::new(source) as Box<dyn CaptureSource>)
                .map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        VideoBackend::Wgc => {
            let hwnd_str = device.ok_or_else(|| "缺少 WGC 窗口句柄".to_owned())?;
            let want_hwnd: isize = hwnd_str
                .parse()
                .map_err(|_| "WGC --video-device 须为有效窗口句柄".to_owned())?;
            let window = video_hub::wgc::enumerate_windows()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|w| w.hwnd == want_hwnd)
                .ok_or_else(|| "未找到匹配的 OBS 窗口".to_owned())?;
            video_hub::wgc::open(window, generation, FIRST_FRAME_TIMEOUT_MS)
                .map(|source| Box::new(source) as Box<dyn CaptureSource>)
                .map_err(|e| e.to_string())
        }
        #[cfg(not(windows))]
        _ => Err("当前平台仅支持 synthetic 视频来源".into()),
    }
}

fn input_backend_name(real: bool, device: DeviceKind) -> &'static str {
    match (real, device) {
        (true, DeviceKind::TwinJoy) => "twinjoy",
        (true, DeviceKind::EasyCon) => "easycon",
        (false, DeviceKind::TwinJoy) => "sim-twinjoy",
        (false, DeviceKind::EasyCon) => "sim-easycon",
    }
}

fn cmd_record(args: RecordArgs) -> u8 {
    let interrupt = Interrupt::default();
    let handler = interrupt.clone();
    if ctrlc::set_handler(move || handler.raise()).is_err() {
        let _ = writeln!(io::stderr(), "无法接管 Ctrl+C，已放弃连接");
        return FAILED;
    }

    let out = match args.out {
        Some(path) => path,
        None => match unique_recording_dir(Path::new("recordings")) {
            Ok(path) => path,
            Err(_) => {
                let _ = writeln!(io::stderr(), "无法创建默认录制目录");
                return FAILED;
            }
        },
    };

    let input_backend = input_backend_name(args.connection.real.is_some(), args.connection.device);
    let interactive = args.commands.is_empty() && io::stdin().is_terminal();
    let config = SessionConfig {
        out,
        route: args.connection.route,
        limits: args.connection.limits,
        input_backend,
        video_backend: args.video.as_str(),
        requested_video: args.requested_video,
        commit: option_env!("POKO_GIT_COMMIT").unwrap_or("unknown").into(),
        interactive,
        first_frame_timeout: Duration::from_millis(FIRST_FRAME_TIMEOUT_MS),
        slow_disk_drop_threshold: SLOW_DISK_DROP_THRESHOLD,
        finalize_timeout: Duration::from_millis(FINALIZE_TIMEOUT_MS),
        recording_limits: RecordingLimits::default(),
    };

    let video = args.video;
    let video_device = args.video_device.clone();
    let requested_video = args.requested_video;
    let open_video = move |generation| {
        open_video_source(video, video_device.as_deref(), requested_video, generation)
    };

    let period = Duration::from_millis(15);
    let device = args.connection.device;
    let real_port = args.connection.real;
    let route = args.connection.route;
    let limits = args.connection.limits;
    let connect_input = move || match (real_port, device) {
        (Some(port), _) => {
            let _ = writeln!(io::stdout(), "正在连接真实设备 {}", port_short_name(&port));
            InputPort::connect(ConnectOptions {
                device,
                port: port_device_path(&port),
                route,
                limits,
            })
        }
        (None, DeviceKind::TwinJoy) => {
            let _ = writeln!(io::stdout(), "正在连接模拟器，不会操作真实设备");
            let link = SimLink::realtime(period);
            InputPort::connect_with(
                ConnectOptions {
                    device,
                    port: "sim".into(),
                    route,
                    limits,
                },
                link.transport(),
                link,
            )
        }
        (None, DeviceKind::EasyCon) => {
            let _ = writeln!(io::stdout(), "正在连接模拟器，不会操作真实设备");
            let link = SimLink::realtime_with(SimEasyCon::new(115_200, period));
            InputPort::connect_with(
                ConnectOptions {
                    device,
                    port: "sim".into(),
                    route,
                    limits,
                },
                link.transport(),
                link,
            )
        }
    };

    let open_recorder =
        |dir: &Path, manifest, limits| BoundedRecorder::open_dir(dir, manifest, limits, None);
    let commands = if args.commands.is_empty() {
        CommandSource::Stdin
    } else {
        CommandSource::Commands(args.commands)
    };

    run_session(
        config,
        open_video,
        connect_input,
        open_recorder,
        commands,
        interrupt,
    )
}

fn cmd_export(args: ExportArgs) -> u8 {
    let result = if let Some(action_id) = args.action {
        export_action(
            &args.recording,
            action_id,
            args.before_ms,
            args.after_ms,
            &args.output,
        )
    } else {
        export_window(
            &args.recording,
            args.from_ms.expect("validated"),
            args.to_ms.expect("validated"),
            &args.output,
        )
    };
    match result {
        Ok(_) => 0,
        Err(err) => {
            let _ = writeln!(io::stderr(), "导出失败：{err}");
            if err.kind() == io::ErrorKind::AlreadyExists
                || err.kind() == io::ErrorKind::InvalidInput
            {
                USAGE
            } else {
                FAILED
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: &str = "--route controller --place-button A --place-hold-ms 45 \
        --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240";

    fn parse(text: &str) -> Result<RecordArgs, String> {
        let args: Vec<String> = text.split_whitespace().map(String::from).collect();
        parse_record_args(&args)
    }

    #[test]
    fn all_six_limits_are_required_without_defaults() {
        assert!(parse(LIMITS).is_ok());
        assert!(parse(&format!("--sim {LIMITS}")).is_ok());
        let words: Vec<_> = LIMITS.split_whitespace().collect();
        for missing in 0..words.len() / 2 {
            let mut rest = words.clone();
            rest.drain(missing * 2..missing * 2 + 2);
            assert!(
                parse(&rest.join(" ")).is_err(),
                "missing limit pair {missing} must fail"
            );
        }
    }

    #[test]
    fn out_of_range_limits_and_bad_buttons_are_rejected() {
        for bad in [
            "--route controller --place-button 9 --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--route controller --place-button R --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--route controller --place-button A --place-hold-ms 45 --max-move-ms 2000 --max-axis 65636 --max-nudge 10000 --mouse-gain 240",
            "--route controller --place-button A --place-hold-ms 45 --max-move-ms 2000 --max-axis 1501 --max-nudge 10000 --mouse-gain 240",
            "--route controller --place-button A --place-hold-ms 200 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--route controller --place-button A --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 5",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn device_flag_shares_parser_and_validates_easycon_policy() {
        let tj = parse(&format!("--device twinjoy {LIMITS}")).unwrap();
        assert_eq!(tj.connection.device, DeviceKind::TwinJoy);
        assert_eq!(
            input_backend_name(false, tj.connection.device),
            "sim-twinjoy"
        );
        assert_eq!(input_backend_name(true, tj.connection.device), "twinjoy");
        assert_eq!(input_backend_name(true, DeviceKind::EasyCon), "easycon");
        assert_eq!(
            input_backend_name(false, DeviceKind::EasyCon),
            "sim-easycon"
        );

        let ec_sim = parse(&format!("--sim --device easycon {LIMITS}")).unwrap();
        assert_eq!(ec_sim.connection.device, DeviceKind::EasyCon);
        assert!(ec_sim.connection.real.is_none());

        let exact_min = parse(
            "--device easycon --route controller --place-button A --place-hold-ms 45 \
             --max-move-ms 45 --max-axis 900 --max-nudge 10000 --mouse-gain 240",
        )
        .unwrap();
        assert_eq!(exact_min.connection.device, DeviceKind::EasyCon);

        let port = if cfg!(windows) { "COM42" } else { "ttyUSB42" };
        let ec_real = parse(&format!(
            "--port {port} --confirm-real-device --device easycon {LIMITS}"
        ))
        .unwrap();
        assert_eq!(ec_real.connection.device, DeviceKind::EasyCon);
        assert_eq!(ec_real.connection.real.as_deref(), Some(port));
        assert_eq!(
            input_backend_name(ec_real.connection.real.is_some(), ec_real.connection.device),
            "easycon"
        );

        for bad in [
            "--device easycon --route mouse --place-button R --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--device easycon --route mouse --place-button L --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--device easycon --route mouse --place-button A --place-hold-ms 45 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--device easycon --route controller --place-button A --place-hold-ms 44 --max-move-ms 2000 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--device easycon --route controller --place-button A --place-hold-ms 45 --max-move-ms 44 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
            "--device easycon --route controller --place-button A --place-hold-ms 44 --max-move-ms 44 --max-axis 100 --max-nudge 10000 --mouse-gain 240",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&format!("--device unknown {LIMITS}")).is_err());
    }

    #[test]
    fn video_mode_and_device_requirements_are_honest() {
        let syn = parse(LIMITS).unwrap();
        assert_eq!(syn.requested_video, Some((64, 48, 30)));
        assert!(parse(&format!("{LIMITS} --video-device foo")).is_err());
        if cfg!(windows) {
            let msmf = parse(&format!("{LIMITS} --video msmf --video-device dev0")).unwrap();
            assert_eq!(msmf.requested_video, None);
            assert!(parse(&format!("{LIMITS} --video msmf")).is_err());
            assert!(
                parse(&format!(
                    "{LIMITS} --video msmf --video-device dev0 --width 1280"
                ))
                .is_err()
            );
            let wgc = parse(&format!("{LIMITS} --video wgc --video-device 12345")).unwrap();
            assert_eq!(wgc.requested_video, None);
            assert!(parse(&format!("{LIMITS} --video wgc")).is_err());
            assert!(
                parse(&format!(
                    "{LIMITS} --video wgc --video-device 12345 --fps 60"
                ))
                .is_err()
            );
        }
    }
}
