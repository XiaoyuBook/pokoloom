//! 真正的控制台事件；串口为 TwinJoy 模拟器，不接触实机。
#![cfg(windows)]
use auto_build::film::Film;
use console_shutdown::test_conpty::ConPtyChild;
use input_port::{
    cli::Interrupt,
    manual::{Buttons, PadButton, Snapshot},
    port::{DeviceKind, InputPort, SharedOptions},
    session::StopResult,
    sim::SimLink,
};
use std::{
    env,
    io::{Cursor, Write},
    thread,
    time::{Duration, Instant},
};
const WAIT: Duration = Duration::from_secs(8);
#[test]
fn close_and_interrupt() {
    if env::var_os("POKOLOOM_TEST_CHILD").is_some() {
        let (interrupt, guard) = Interrupt::install().unwrap();
        let link = SimLink::realtime(Duration::from_millis(15));
        let (port, grant) = InputPort::connect_shared_with(
            SharedOptions {
                port: "sim".into(),
                device: DeviceKind::TwinJoy,
                automation: None,
            },
            link.transport(),
            link,
        )
        .unwrap();
        interrupt.attach(port.stop_handle());
        let lease = port.acquire_manual(&grant).unwrap();
        let mut film = Film::new(Cursor::new(Vec::new()), (1280, 720), 100).unwrap();
        let mut seq = 0;
        let start = Instant::now();
        while !interrupt.is_raised() && start.elapsed() < WAIT {
            seq += 1;
            let sent = lease.submit(&Snapshot {
                seq,
                buttons: Buttons::NONE.with(PadButton::A),
                ..Default::default()
            });
            if sent.is_err() {
                break;
            }
            film.push(seq * 100, &[0xff, 0xd8, 0xff, 0xd9]).unwrap();
            if seq == 4 {
                println!("active");
                std::io::stdout().flush().unwrap();
            }
            thread::sleep(Duration::from_millis(30));
        }
        assert!(interrupt.is_raised());
        let c = port.close();
        assert_eq!(c.release, StopResult::FirmwareProcessed);
        let avi = film.finish().unwrap().into_inner();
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
            &["--exact", "close_and_interrupt", "--nocapture"],
            &[("POKOLOOM_TEST_CHILD", "1")],
        )
        .unwrap();
        // 首次启动测试进程可能遇到防病毒扫描，归中计时从实际事件开始。
        child
            .wait_stdout_contains("active", Duration::from_secs(30))
            .unwrap();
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
