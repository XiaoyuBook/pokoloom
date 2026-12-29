//! 软件与 `tests/raw_input.rs` 共用的 Tauri 起点。不放进库里：库和其他测试不链接 WebView。

pub fn builder() -> tauri::Builder<tauri::Wry> {
    // 不能删（议题 #66）：默认设置下窗口层会为本进程登记原始键盘输入，本进程的窗口在前台时，
    // 手柄的键盘钩子收不到按键，一打开就被判为失联。`Always` 表示撤销登记。
    tauri::Builder::default().device_event_filter(tauri::DeviceEventFilter::Always)
}
