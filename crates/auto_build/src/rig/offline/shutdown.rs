//! 真正的控制台事件；串口为 TwinJoy 模拟器，不接触实机。
//! 作为库单测运行，复用私有设备构造，不给外部调用者暴露发键入口。
use super::*;
use console_shutdown::test_conpty::ConPtyChild;
use std::{env, io::Write};
const WAIT: Duration = Duration::from_secs(8);
#[test]
fn close_and_interrupt() {
    let _rig = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    if env::var_os("POKOLOOM_TEST_CHILD").is_some() {
        let (interrupt, guard) = Interrupt::install().unwrap();
        let board = link();
        let disconnected = Arc::new(AtomicBool::new(false));
        let lost = disconnected.clone();
        let img = pixels(View::Held);
        let mut job = Job::new(&board, &interrupt, move || {
            if lost.load(Ordering::Acquire) {
                Err(VideoError::NoFrames)
            } else {
                Ok(frame(img.clone(), 0))
            }
        });
        let watch = job.site.pad.port.as_ref().unwrap().status();
        let path = path("shutdown.avi");
        job.film = Some(
            job.site
                .eye
                .film(File::create_new(&path).unwrap(), interrupt.clone())
                .unwrap(),
        );
        // 等实际 JPEG 写出，避免依赖编码器在测试机上的速度。
        let start = Instant::now();
        while fs::read(&path)
            .unwrap()
            .windows(2)
            .filter(|p| *p == [0xff, 0xd8])
            .count()
            < 4
        {
            assert!(start.elapsed() < Duration::from_secs(20));
            sleep(Duration::from_millis(50));
        }
        active(&job.site.pad, &board);
        println!("active");
        std::io::stdout().flush().unwrap();
        wait(|| interrupt.is_raised());
        disconnected.store(true, Ordering::Release);
        job.site.controlled = true;
        let (result, reads) = job.finish(true, Err("低能量".into()), false);
        let error = result.unwrap_err();
        assert!(
            error.contains("中断") && !error.contains("录像") && !error.contains("未确认松键"),
            "{error}"
        );
        assert_eq!(reads, 0);
        released(&watch);
        let avi = fs::read(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(&avi[..4], b"RIFF");
        let word = |i: usize| u32::from_le_bytes(avi[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(word(4) + 8, avi.len());
        let frames = word(48);
        assert!(frames >= 4);
        let idx = avi.len() - 16 * frames - 8;
        assert_eq!(&avi[idx..idx + 4], b"idx1");
        assert_eq!(word(idx + 4), 16 * frames);
        println!("neutral-avi-ok");
        std::io::stdout().flush().unwrap();
        guard.finish();
        return;
    }
    for close in [false, true] {
        let mut child = ConPtyChild::spawn(
            &env::current_exe().unwrap(),
            &[
                "--exact",
                "rig::offline::shutdown::close_and_interrupt",
                "--nocapture",
            ],
            &[("POKOLOOM_TEST_CHILD", "1")],
        )
        .unwrap();
        // 首次启动测试进程可能遇到防病毒扫描，归中计时从实际事件开始。
        if let Err(why) = child.wait_stdout_contains("active", Duration::from_secs(30)) {
            // 子进程自己的报错在另一条管道里，不带上就只剩“管道关了”。
            let (code, _, err) = child.wait_exit_and_collect(WAIT);
            panic!("子进程没走到按键就结束了（{code:?}）：{why}\n{err}");
        }
        let sent_at = Instant::now();
        if close {
            child.trigger_console_close();
        } else {
            child.send_ctrl_c().unwrap();
        }
        let (_, out, err) = child.wait_exit_and_collect(WAIT);
        assert!(sent_at.elapsed() < Duration::from_secs(5));
        assert!(out.contains("neutral-avi-ok"), "{out} {err}");
    }
}
