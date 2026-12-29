//! 议题 #66：窗口层（tao）默认为本进程登记原始键盘输入，登记之后本进程的窗口在前台时，
//! 手柄的键盘钩子收不到按键。用真实的事件循环核对软件没有登记；不建窗口，不注入输入。
//!
//! 登记是整个进程的，所以这个文件里只放这一个测试。

#![cfg(windows)]

#[path = "../src/builder.rs"]
mod builder;

use tauri::test::{mock_context, noop_assets};
use windows::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};

/// 本进程有没有登记键盘（usage page 1，usage 6）。
fn keyboard_registered() -> bool {
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    let mut devices = [RAWINPUTDEVICE::default(); 16];
    let mut count = devices.len() as u32;
    // SAFETY: 缓冲区在调用期间有效，个数和大小如实。
    let got = unsafe { GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, size) };
    assert_ne!(got, u32::MAX, "{}", windows::core::Error::from_thread());
    devices[..got as usize]
        .iter()
        .any(|d| (d.usUsagePage, d.usUsage) == (1, 6))
}

/// 建好事件循环、应用完设置以后看一次。
fn registers_keyboard(builder: tauri::Builder<tauri::Wry>) -> bool {
    let app = builder
        .any_thread()
        .build(mock_context(noop_assets()))
        .unwrap();
    let registered = keyboard_registered();
    drop(app);
    registered
}

#[test]
fn the_app_does_not_register_for_raw_keyboard_input() {
    assert!(!keyboard_registered(), "还没有建事件循环");
    assert!(!registers_keyboard(builder::builder()), "软件的设置丢了");
    // 阳性对照：同一种查法能看到默认设置的登记。
    assert!(registers_keyboard(tauri::Builder::default()));
}
