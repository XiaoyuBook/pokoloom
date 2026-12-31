//! 伊机控模拟板。它没有固件松键回报：松键只到“已写出”，还要画面连续两帧停住才算松开。
//! 画面须有纹理才判得出位移，所以这里的画面都在上半部加了色块。
use super::*;
use input_port::{
    easycon::sim::{Injection as Fault, Observed as Seen, Report, SimEasyCon},
    port::{DeviceKind, SharedOptions},
};

type Board = SimLink<SimEasyCon>;
fn board() -> Board {
    SimLink::realtime_with(SimEasyCon::new(115_200, Duration::from_millis(8)))
}
/// 识别用的界面之外加一片色块；`dx` 不同就是背景平移了。
fn textured(view: View, dx: usize) -> Arc<Vec<u8>> {
    let mut bytes = (*pixels(view)).clone();
    for i in 0..40 {
        let (x, y) = (300 + i * 211 % 1200 + dx, 100 + i * 97 % 340);
        for row in y..y + 40 {
            let p = (row * 1920 + x) * 4;
            bytes[p..p + 240].fill((40 + i * 37 % 150) as u8);
        }
    }
    Arc::new(bytes)
}
/// `moving` 为真时每帧背景都在平移，否则画面不动。
fn scenery(view: View, moving: Arc<AtomicBool>) -> impl FnMut() -> Result<RawFrame, VideoError> {
    let still = textured(view, 0);
    let mut n = 0;
    move || {
        if !moving.load(Ordering::Acquire) {
            return Ok(frame(still.clone(), 0));
        }
        n += 1;
        Ok(frame(textured(view, n * 24 % 240), 0))
    }
}
fn open(
    link: &Board,
    interrupt: &Interrupt,
    next: impl FnMut() -> Result<RawFrame, VideoError> + Send + 'static,
) -> Result<(Pad, Eye), String> {
    let mut capture = VideoCapture::new(NonZeroUsize::new(4).unwrap(), 1, 60).unwrap();
    capture.start(Source { seq: 0, next }, 5000).unwrap();
    let mut eye = Eye::from_capture(capture);
    eye.now().unwrap();
    let options = SharedOptions {
        device: DeviceKind::EasyCon,
        port: "sim".into(),
        automation: None,
    };
    let pair = InputPort::connect_shared_with(options, link.transport(), link.clone()).unwrap();
    Pad::from_port(pair, &mut eye, interrupt.clone()).map(|pad| (pad, eye))
}
fn job(pad: Pad, eye: Eye) -> Job {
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
    Job {
        site,
        record,
        log,
        film: None,
    }
}
fn report(link: &Board) -> Report {
    link.with_device(SimEasyCon::report)
}
/// 模拟板实际采纳过的按键位，连续相同的算一次。
fn taps(link: &Board) -> Vec<u16> {
    link.with_device(|d| {
        let mut keys = vec![];
        let mut prev = 0;
        for (_, seen) in d.trace() {
            if let Seen::Applied(r) = seen {
                assert_eq!((r.left, r.right), ((128, 128), (128, 128)), "意外推杆");
                if r.buttons != prev && r.buttons != 0 {
                    keys.push(r.buttons);
                }
                prev = r.buttons;
            }
        }
        keys
    })
}
fn release_of(watch: &input_port::port::StatusWatch) -> StopResult {
    match watch.get().link {
        LinkState::Ended { release, .. } => release,
        other => panic!("连接还没结束：{other:?}"),
    }
}
const A: u16 = 4;
const B: u16 = 2;

/// 正常按键：键与归中都送到；松键如实只报“已写出”，看到画面停住才算成功。
/// 反例：把“已写出”当成“已松开”的实现，不看画面的 `close` 也会成功。
#[test]
fn easycon_presses_and_never_claims_a_firmware_release() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for look in [true, false] {
        let link = board();
        let (pad, mut eye) = open(
            &link,
            &Interrupt::default(),
            scenery(View::Human, Arc::default()),
        )
        .unwrap();
        assert_eq!(report(&link), Report::NEUTRAL);
        pad.hold(press(PadButton::A), 80).unwrap();
        assert_eq!(taps(&link), [A]);
        assert_eq!(report(&link), Report::NEUTRAL);
        let watch = pad.port.as_ref().unwrap().status();
        if look {
            pad.close_seen(&mut eye).unwrap();
        } else {
            let err = pad.close().unwrap_err();
            assert!(err.contains("未确认松键") && err.contains("画面"), "{err}");
        }
        assert_eq!(release_of(&watch), StopResult::HostWritten);
        assert_eq!(report(&link), Report::NEUTRAL);
        eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
    }
}

/// 松键写出了、板子也确实归中了，但画面还在动：未确认，记停机，不留断点。
/// 画面不动时同一流程成功并留断点。反例：只看写出结果的实现两种都会成功。
#[test]
fn easycon_release_written_but_picture_moving_is_unconfirmed() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for drifting in [true, false] {
        let link = board();
        let moving = Arc::new(AtomicBool::new(false));
        let (pad, eye) = open(
            &link,
            &Interrupt::default(),
            scenery(View::Human, moving.clone()),
        )
        .unwrap();
        let j = job(pad, eye);
        j.site.pad.hold(press(PadButton::A), 80).unwrap();
        let watch = j.site.pad.port.as_ref().unwrap().status();
        moving.store(drifting, Ordering::Release);
        let (result, _) = j.finish(false, Ok(()), !drifting);
        assert_eq!(release_of(&watch), StopResult::HostWritten);
        assert_eq!(report(&link), Report::NEUTRAL);
        if drifting {
            let err = result.unwrap_err();
            assert!(err.contains("未确认松键") && err.contains("停住"), "{err}");
        } else {
            result.unwrap();
        }
    }
}

/// 开工前连接时写出的归中同样没有回报：画面在动就不开工，一个键也不发。
#[test]
fn easycon_does_not_start_while_the_picture_moves() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let moving = Arc::new(AtomicBool::new(true));
    let err = open(&link, &Interrupt::default(), scenery(View::Human, moving))
        .err()
        .unwrap();
    assert!(err.contains("未确认松键") && err.contains("停住"), "{err}");
    assert!(taps(&link).is_empty());
}

/// 按键途中拔线：板子会一直按着。不再接受新动作，结果是未确认，不留断点。
#[test]
fn easycon_unplugged_while_pressing_is_unconfirmed() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let (pad, eye) = open(
        &link,
        &Interrupt::default(),
        scenery(View::Human, Arc::default()),
    )
    .unwrap();
    let j = job(pad, eye);
    j.site.pad.begin(&[(press(PadButton::A), 15000)]).unwrap();
    wait(|| report(&link).buttons == A);
    link.inject(Fault::Unplug);
    wait(|| j.site.pad.check().is_err());
    assert!(j.site.pad.begin(&[(press(PadButton::B), 100)]).is_err());
    let watch = j.site.pad.port.as_ref().unwrap().status();
    let (result, reads) = j.finish(false, Err("业务停机".into()), false);
    let err = result.unwrap_err();
    assert!(
        err.contains("业务停机") && err.contains("未确认松键") && err.contains("Unconfirmed"),
        "{err}"
    );
    assert_eq!(release_of(&watch), StopResult::Unconfirmed);
    // 松键没写出去，画面再静也不能当证据，所以根本不去看。
    assert_eq!(reads, 0);
    assert_eq!(report(&link).buttons, A, "模拟板应仍按着");
    assert_eq!(taps(&link), [A]);
}

/// 松键回包收不到：归中其实写到了板子，但电脑听不到板子的任何回报，
/// 结果只能是未确认，不再接受新动作，不留断点。
#[test]
fn easycon_lost_release_replies_are_unconfirmed() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let (pad, eye) = open(
        &link,
        &Interrupt::default(),
        scenery(View::Human, Arc::default()),
    )
    .unwrap();
    let j = job(pad, eye);
    j.site.pad.begin(&[(press(PadButton::A), 15000)]).unwrap();
    wait(|| report(&link).buttons == A);
    link.inject(Fault::ReadFails);
    wait(|| j.site.pad.check().is_err());
    assert!(j.site.pad.begin(&[(press(PadButton::B), 100)]).is_err());
    let watch = j.site.pad.port.as_ref().unwrap().status();
    let (result, _) = j.finish(false, Err("业务停机".into()), false);
    let err = result.unwrap_err();
    assert!(
        err.contains("未确认松键") && err.contains("Unconfirmed"),
        "{err}"
    );
    assert_eq!(release_of(&watch), StopResult::Unconfirmed);
    assert_eq!(report(&link), Report::NEUTRAL);
    assert_eq!(taps(&link), [A]);
}

/// 只丢一个松键回包时驱动分辨不出来，仍报“已写出”：它本身从不算确认，
/// 不看画面就是未确认。
#[test]
fn easycon_one_dropped_release_reply_is_still_only_written() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let (pad, eye) = open(
        &link,
        &Interrupt::default(),
        scenery(View::Human, Arc::default()),
    )
    .unwrap();
    pad.hold(press(PadButton::A), 80).unwrap();
    let watch = pad.port.as_ref().unwrap().status();
    link.inject(Fault::DropReply);
    let err = pad.close().unwrap_err();
    assert!(err.contains("未确认松键"), "{err}");
    assert_eq!(release_of(&watch), StopResult::HostWritten);
    eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
}

/// 与 TwinJoy 的 `held_slot_lags_active_slot` 同一段收工流程：收起方块、解除变身、
/// 确认弹窗，按键序列与结果一致，并留下断点。
#[test]
fn easycon_lands_like_twinjoy() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let observer = link.clone();
    let images = [View::Held, View::Empty, View::Dialog, View::Human].map(|v| textured(v, 0));
    let mut stowing = 0;
    let (pad, eye) = open(&link, &Interrupt::default(), move || {
        let mut phase = taps(&observer).len();
        if phase == 1 && stowing < 12 {
            stowing += 1;
            phase = 0;
        }
        Ok(frame(images[phase].clone(), 0))
    })
    .unwrap();
    let j = job(pad, eye);
    let shared = j.site.pad.shared.clone();
    let (result, _) = j.finish(true, Ok(()), true);
    assert!(shared.script.lock().unwrap().landing);
    result.unwrap();
    assert_eq!(taps(&link), [B, B, A]);
}
