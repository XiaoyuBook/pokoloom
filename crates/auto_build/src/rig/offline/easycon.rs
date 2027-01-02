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
    // 与 `offline::open` 一致：正式构造出来的是真实时钟，测试台里前态的年龄只算手柄脚本
    // 规定的时长。等画面停住（`Eye::still`）仍按真实时钟走，不受这里影响。
    assert!(matches!(eye.clock, Clock::Real));
    eye.elapse(Some(0));
    first_picture(&mut eye);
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

/// 实机：有宝可梦走动、下雨时画面一直在变，按“两帧几乎相同”永远等不到停住。镜头连着几帧停在
/// 同一处就算停住；镜头在慢慢挪的不算，哪怕相邻两帧之间看不出来。反例：只同上一帧比位移的
/// 实现，慢慢挪也会算成停住。
#[test]
fn easycon_rain_is_not_a_moving_camera_but_a_slow_drift_is() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for step in [0, 3] {
        let link = board();
        let busy = Arc::new(AtomicBool::new(false));
        let on = busy.clone();
        let mut n = 0;
        let (pad, mut eye) = open(&link, &Interrupt::default(), move || {
            if !on.load(Ordering::Acquire) {
                return Ok(frame(textured(View::Human, 0), 0));
            }
            n += 1;
            let mut bytes = (*textured(View::Human, n * step)).clone();
            // 每帧都不一样的雨丝。
            for i in 0..60 {
                let (x, y) = ((i * 271 + n * 613) % 1880, 60 + (i * 89 + n * 157) % 600);
                for row in y..y + 90 {
                    let p = (row * 1920 + x) * 4;
                    bytes[p..p + 64].fill(235);
                }
            }
            Ok(frame(Arc::new(bytes), 0))
        })
        .unwrap();
        pad.hold(press(PadButton::A), 80).unwrap();
        busy.store(true, Ordering::Release);
        let done = pad.close_seen(&mut eye);
        if step == 0 {
            done.unwrap();
        } else {
            let err = done.unwrap_err();
            assert!(err.contains("未确认松键") && err.contains("停住"), "{err}");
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

/// 伊机控把摇杆量化成 8 位：半推 500 在板子上是 503。核对“已写出”时须按板子表达得出的
/// 位置比较，否则半推永远对不上。各方向、两种幅度、左右摇杆和按住 ZL 推杆都要过。
/// 反例：拿未量化的值直接比较的实现，推右和推远的 500 会报“未观察到完整按键或松键”。
#[test]
fn easycon_sticks_are_compared_as_the_board_expresses_them() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let zl = press(PadButton::Zl);
    let mut cases = vec![];
    for size in [500, 1000] {
        for (x, y) in [(size, 0), (-size, 0), (0, size), (0, -size)] {
            cases.push((format!("左 {x},{y}"), left(x, y)));
            cases.push((format!("右 {x},{y}"), right(x, y)));
            let both = PadState {
                left: left(x, y).left,
                ..zl
            };
            cases.push((format!("ZL+左 {x},{y}"), both));
        }
    }
    cases.push(("左 500,-500".into(), left(500, -500)));
    let mut failed = vec![];
    let mut rig = None;
    for (name, state) in cases {
        let (link, pad, eye) = rig.take().unwrap_or_else(|| {
            let link = board();
            let (pad, eye) = open(
                &link,
                &Interrupt::default(),
                scenery(View::Human, Arc::default()),
            )
            .unwrap();
            (link, pad, eye)
        });
        let before = link.with_device(|d| d.trace().len());
        match pad.hold(state, 120) {
            Ok(()) => {
                // 板子确实收到过非中立的摇杆，最后回到中立。
                let pushed = link.with_device(|d| {
                    d.trace()[before..].iter().any(|(_, seen)| {
                        matches!(seen, Seen::Applied(r)
                            if (r.left, r.right) != ((128, 128), (128, 128)))
                    })
                });
                assert!(pushed, "{name}");
                assert_eq!(report(&link), Report::NEUTRAL, "{name}");
                rig = Some((link, pad, eye));
            }
            Err(e) => {
                failed.push(format!("{name}：{e}"));
                drop(pad);
                eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    if let Some((_, pad, mut eye)) = rig {
        pad.close_seen(&mut eye).unwrap();
        eye.finish(Instant::now() + Duration::from_secs(1)).unwrap();
    }
}

/// 开工前等画面停住要 1.5 秒以上。这期间拔线或读不到回报，就不能开工：
/// 不返回可用的手柄，一个键也不发。反例：等完画面不再核对链路的实现会照常开工。
#[test]
fn easycon_does_not_start_when_the_link_is_lost_while_waiting() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    for fault in [Fault::Unplug, Fault::ReadFails] {
        let link = board();
        let cutter = link.clone();
        let cut = spawn(move || {
            wait(|| cutter.with_device(|d| d.trace().iter().any(|(_, s)| *s == Seen::Hello)));
            sleep(Duration::from_millis(400));
            cutter.inject(fault);
        });
        let opened = open(
            &link,
            &Interrupt::default(),
            scenery(View::Human, Arc::default()),
        );
        cut.join().unwrap();
        let err = opened
            .err()
            .unwrap_or_else(|| panic!("{fault:?}：仍然开工"));
        assert!(err.contains("未确认松键"), "{fault:?}: {err}");
        assert!(taps(&link).is_empty());
    }
}

/// 真实的正常形态施工路径用的伊机控现场：采集、续发、识别都是正式的，只有串口是模拟板。
/// `next` 按模拟板收到的输入给出画面。
pub(crate) fn with_site(
    mut next: impl FnMut(&Board) -> Arc<Vec<u8>> + Send + 'static,
    test: impl FnOnce(&mut Site, &Board),
) {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let link = board();
    let observer = link.clone();
    let (pad, mut eye) = open(&link, &Interrupt::default(), move || {
        Ok(frame(next(&observer), 0))
    })
    .unwrap();
    eye.shots.take();
    let log = path("steps");
    let mut site = Site::new(
        pad,
        eye,
        crate::target::tests::memory(),
        std::env::temp_dir(),
        File::create_new(&log).unwrap(),
        3,
        vec![13],
    );
    test(&mut site, &link);
    site.pad.close_seen(&mut site.eye).unwrap();
    site.eye
        .finish(Instant::now() + Duration::from_secs(2))
        .unwrap();
    fs::remove_file(log).unwrap();
}
/// 有纹理的静止画面；`turned` 为真时中间多一大块，相当于转身后的画面。
pub(crate) fn view(turned: bool) -> Arc<Vec<u8>> {
    let mut bytes = (*textured(View::Human, 0)).clone();
    if turned {
        for row in 320..800 {
            let p = (row * 1920 + 520) * 4;
            bytes[p..p + 800 * 4].fill(30);
        }
    }
    Arc::new(bytes)
}
/// 模拟板此刻的左摇杆是否被推着。
pub(crate) fn pushing(link: &Board) -> bool {
    report(link).left != (128, 128)
}
/// 模拟板收到过几次从中立推开左摇杆。
pub(crate) fn pushes(link: &Board) -> usize {
    link.with_device(|d| {
        let mut prev = false;
        d.trace()
            .iter()
            .filter(|(_, seen)| match seen {
                Seen::Applied(r) => {
                    let now = r.left != (128, 128);
                    !std::mem::replace(&mut prev, now) && now
                }
                _ => false,
            })
            .count()
    })
}
