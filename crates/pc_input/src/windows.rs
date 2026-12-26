//! Windows 低级键鼠钩子。
//!
//! 系统在安装钩子的线程里回调，所以单独用一个线程，不受界面和串口的影响。只在需要时安装：
//! 暂停后两个都卸掉，鼠标钩子只在鼠标归主机时才有。进程退出时由系统撤掉，不改动任何系统设置。

use crate::watch::{Pair, Sight, Watch};
use crate::{Input, Key, Listener, Loss, MouseInput, Wants};
use std::cell::RefCell;
use std::io;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{E_ACCESSDENIED, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_IO,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, LASTINPUTINFO, MAPVK_VK_TO_VSC_EX, MOUSEEVENTF_MOVE, MOUSEINPUT,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_PACKET, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    KillTimer, LLKHF_EXTENDED, LLKHF_UP, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, RegisterClassW, SetCursorPos, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOW_STYLE,
    WINDOWS_HOOK_ID, WM_APP, WM_CLOSE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER,
    WM_WTSSESSION_CHANGE, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WTS_CONSOLE_DISCONNECT,
    WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
};
use windows::core::{BOOL, Owned, PCWSTR, w};

/// 自检事件的标记。自己发出、自己拦下，不会到达任何程序。
const PROBE: usize = 0x504B_4C4D;
/// 没有分配给任何键，而且只发松开，漏出去也没有作用。
const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// 每隔这么久检查一次，下一次还没看到上一次的自检事件就是失联。
const CHECK_MS: u32 = 250;
/// 要重新问一次 [`Listener::wants`]。
const ASK: u32 = WM_APP;
/// 用户锁了屏，或断开了远程桌面。
const LEFT: u32 = WM_APP + 1;

/// 钩子线程。丢弃时卸掉钩子并等线程结束。
pub struct Hooks {
    thread: u32,
    join: Option<JoinHandle<()>>,
}
impl Hooks {
    /// 装什么、何时装，由 [`Listener::wants`] 决定。
    pub fn start(listener: Arc<dyn Listener>) -> io::Result<Self> {
        Self::start_for(listener, None)
    }
    /// `only` 不为空时，只理会带这个标记的注入事件，真实的键鼠一律放行。
    fn start_for(listener: Arc<dyn Listener>, only: Option<usize>) -> io::Result<Self> {
        let (ready, started) = mpsc::channel();
        let join = thread::Builder::new()
            .name("pc-input".into())
            .spawn(move || run(listener, only, &ready))?;
        let thread = started.recv().map_err(io::Error::other)?;
        Ok(Self {
            thread,
            join: Some(join),
        })
    }
    /// `wants` 的答案变了，马上重新问一次。
    pub fn wake(&self) {
        post(self.thread, ASK);
    }
}
impl Drop for Hooks {
    fn drop(&mut self) {
        post(self.thread, WM_QUIT);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
fn post(thread: u32, message: u32) {
    // SAFETY: 只传递数值。线程已经结束时返回错误，没有别的影响。
    let _ = unsafe { PostThreadMessageW(thread, message, WPARAM(0), LPARAM(0)) };
}

/// 一个已安装的钩子。
struct Hook(HHOOK);
type Handler = unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT;
impl Hook {
    fn install(kind: WINDOWS_HOOK_ID, handler: Handler) -> windows::core::Result<Self> {
        // SAFETY: 回调是本模块里的函数，和进程一样长寿；线程编号 0 表示整个桌面。
        unsafe {
            let module = GetModuleHandleW(None)?;
            SetWindowsHookExW(kind, Some(handler), Some(module.into()), 0).map(Self)
        }
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: 句柄由 `install` 得到，只卸一次。系统已经撤掉时返回错误，不必处理。
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// 收锁屏通知的窗口，从不显示。
///
/// 锁屏时系统先在原来的桌面上盖一层画面，这期间钩子和自检都照常，只有这个通知说得准。
struct SessionWindow(HWND);
impl SessionWindow {
    fn open() -> windows::core::Result<Self> {
        const CLASS: PCWSTR = w!("PokoLoomSession");
        // SAFETY: 传入的指针在调用期间都有效；回调是本模块里的函数，和进程一样长寿。
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            // 以前打开过就已经注册了，返回的错误不必处理。
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_session),
                hInstance: module,
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            });
            let window = Self(CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS,
                PCWSTR::null(),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module),
                None,
            )?);
            WTSRegisterSessionNotification(window.0, NOTIFY_FOR_THIS_SESSION)?;
            Ok(window)
        }
    }
}
impl Drop for SessionWindow {
    fn drop(&mut self) {
        // SAFETY: 窗口由本线程创建，只在这里销毁。没有登记成功时返回错误，不必处理。
        unsafe {
            let _ = WTSUnRegisterSessionNotification(self.0);
            let _ = DestroyWindow(self.0);
        }
    }
}
unsafe extern "system" fn on_session(
    window: HWND,
    message: u32,
    what: WPARAM,
    data: LPARAM,
) -> LRESULT {
    const GONE: [u32; 3] = [
        WTS_SESSION_LOCK,
        WTS_CONSOLE_DISCONNECT,
        WTS_REMOTE_DISCONNECT,
    ];
    match message {
        // 可能正在处理别的事，回到消息循环再做。
        // SAFETY: 没有参数，返回当前线程的编号。
        WM_WTSSESSION_CHANGE if GONE.contains(&(what.0 as u32)) => {
            post(unsafe { GetCurrentThreadId() }, LEFT);
            LRESULT(0)
        }
        // 要求程序关闭的消息会发给每个窗口，由主窗口处理。
        WM_CLOSE => LRESULT(0),
        // SAFETY: 原样交给系统处理。
        _ => unsafe { DefWindowProcW(window, message, what, data) },
    }
}

struct State {
    listener: Arc<dyn Listener>,
    only: Option<usize>,
    applied: Wants,
    keyboard: Option<Hook>,
    mouse: Option<Hook>,
    /// 接管鼠标之前光标的位置。
    parked: Option<POINT>,
    watch: Watch,
}
thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn run(listener: Arc<dyn Listener>, only: Option<usize>, ready: &mpsc::Sender<u32>) {
    let mut message = MSG::default();
    // SAFETY: 都只作用于当前线程。先取一次消息，系统才会为线程建好消息队列。
    let timer = unsafe {
        use_physical_pixels();
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        SetTimer(None, 0, CHECK_MS, None)
    };
    STATE.set(Some(State::new(listener, only)));
    let session = SessionWindow::open();
    if let Err(error) = &session {
        eprintln!("锁屏时不能自动暂停：{error}");
    }
    // SAFETY: 没有参数，返回当前线程的编号。
    let _ = ready.send(unsafe { GetCurrentThreadId() });
    // 钩子的回调也在取消息时进行。返回 0 表示要求退出，负数表示出错。
    // SAFETY: `message` 在循环期间有效。
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if !message.hwnd.is_invalid() {
            // SAFETY: 消息刚刚取到，是发给 `session` 的。
            let _ = unsafe { DispatchMessageW(&message) };
            continue;
        }
        match message.message {
            ASK => sync(),
            LEFT => with(|state| state.fail(Loss::Away)),
            WM_TIMER => check(),
            _ => {}
        }
    }
    if let Some(mut state) = STATE.take() {
        state.apply(Wants::default());
    }
    // SAFETY: 定时器由本线程创建。
    let _ = unsafe { KillTimer(None, timer) };
}
/// 光标位置和钩子给出的坐标要用同一种单位，不能依赖所在进程的设置。
/// 系统进入钩子回调时会换回进程的设置，所以回调里要再调用一次。
unsafe fn use_physical_pixels() {
    // SAFETY: 只作用于当前线程，参数是系统预设的值。
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}
fn with<T: Default>(run: impl FnOnce(&mut State) -> T) -> T {
    // 系统万一在处理期间又回调进来，就放行那个事件，不能让整个程序崩溃。
    STATE.with(|state| match state.try_borrow_mut() {
        Ok(mut state) => state.as_mut().map(run).unwrap_or_default(),
        Err(_) => T::default(),
    })
}
fn sync() {
    with(|state| {
        let wants = state.listener.wants();
        if !state.apply(wants) {
            state.fail(Loss::Unheard);
        }
    });
}
/// 看一看系统还会不会把事件交给我们，拿不准时发自检事件来确认，见 [`Watch`]。
fn check() {
    let probes = with(|state| {
        let hooked = [state.keyboard.is_some(), state.mouse.is_some()];
        if hooked == Pair::default() {
            return hooked;
        }
        let probes = state.watch.check(Sight {
            hooked,
            reachable: desktop_is_active() && !front_is_elevated(),
            holding: state.listener.wants().check,
            last_input: last_input(),
        });
        probes.unwrap_or_else(|reason| {
            state.fail(reason);
            Pair::default()
        })
    });
    let events = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: UNASSIGNED,
                    dwFlags: KEYEVENTF_KEYUP,
                    dwExtraInfo: PROBE,
                    ..KEYBDINPUT::default()
                },
            },
        },
        // 位移为 0 的事件会被系统直接丢掉。
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 1,
                    dwFlags: MOUSEEVENTF_MOVE,
                    dwExtraInfo: PROBE,
                    ..MOUSEINPUT::default()
                },
            },
        },
    ];
    let events: Vec<_> = (events.into_iter().zip(probes))
        .filter_map(|(event, wanted)| wanted.then_some(event))
        .collect();
    if !events.is_empty() {
        // SAFETY: 事件和大小都来自同一个类型。发不出去时，下次检查会当作失联。
        unsafe { SendInput(&events, size_of::<INPUT>() as i32) };
        with(|state| state.watch.sent(last_input()));
    }
}
/// 电脑最后一次收到键鼠事件的时间。被我们拦下的也算。
fn last_input() -> u32 {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` 在调用期间有效，大小如实。失败时时间为 0，只会多自检一次。
    let _ = unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}
/// 权限提示、Ctrl+Alt+Del 和带密码的屏保会换到另一个桌面，那里的键鼠不经过我们。
fn desktop_is_active() -> bool {
    let mut active = BOOL::from(true);
    // SAFETY: `active` 在调用期间有效，大小如实。得到的桌面句柄不必关闭。
    // 问不出来时当作没有换，免得一直不能用；按着东西时还有自检。
    unsafe {
        if let Ok(desktop) = GetThreadDesktop(GetCurrentThreadId()) {
            let _ = GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_IO,
                Some((&raw mut active).cast()),
                size_of::<BOOL>() as u32,
                None,
            );
        }
    }
    active.as_bool()
}

impl State {
    fn new(listener: Arc<dyn Listener>, only: Option<usize>) -> Self {
        Self {
            listener,
            only,
            applied: Wants::default(),
            keyboard: None,
            mouse: None,
            parked: None,
            watch: Watch::default(),
        }
    }
    /// 没能装上钩子时返回 false。
    fn apply(&mut self, wants: Wants) -> bool {
        // 先放开光标，再卸钩子；先装钩子，再移动光标。
        if wants.cursor.is_none() {
            self.unpark();
        }
        let mut installed = true;
        let hooks = [
            (
                &mut self.keyboard,
                wants.keyboard,
                WH_KEYBOARD_LL,
                on_keyboard as Handler,
            ),
            (&mut self.mouse, wants.mouse, WH_MOUSE_LL, on_mouse),
        ];
        for (which, (hook, wanted, kind, handler)) in hooks.into_iter().enumerate() {
            if wanted == hook.is_some() {
                continue;
            }
            self.watch.settle(which);
            *hook = wanted.then(|| Hook::install(kind, handler).ok()).flatten();
            installed &= wanted == hook.is_some();
        }
        if let Some((x, y)) = wants.cursor.filter(|_| installed && self.parked.is_none()) {
            let mut before = POINT::default();
            // SAFETY: `before` 在调用期间有效，另一个只传数值。
            unsafe {
                if GetCursorPos(&mut before).is_ok() && SetCursorPos(x, y).is_ok() {
                    self.parked = Some(before);
                }
            }
        }
        self.applied = wants;
        installed
    }
    fn unpark(&mut self) {
        if let Some(POINT { x, y }) = self.parked.take() {
            // SAFETY: 只传数值。
            let _ = unsafe { SetCursorPos(x, y) };
        }
    }
    /// 前台窗口权限更高时，不管怎么发现的，原因都是它。
    fn fail(&mut self, reason: Loss) {
        self.listener.lost(match front_is_elevated() {
            true => Loss::Elevated,
            false => reason,
        });
        self.apply(self.listener.wants());
    }
    /// 事件交给监听的一方，返回要不要拦下。`tag` 是注入的一方附带的标记。
    fn event(&mut self, tag: usize, probe: usize, input: impl FnOnce() -> Option<Input>) -> bool {
        if tag == PROBE {
            self.watch.settle(probe);
            return true;
        }
        if self.only.is_some_and(|only| only != tag) {
            return false;
        }
        let taken = input().is_some_and(|input| self.listener.input(input));
        if self.listener.wants() != self.applied {
            // 不能在回调里装卸钩子，回到消息循环再做。
            // SAFETY: 没有参数，返回当前线程的编号。
            post(unsafe { GetCurrentThreadId() }, ASK);
        }
        taken
    }
}

/// 前台窗口的权限是不是比我们高。只看权限级别，不看是什么程序。
fn front_is_elevated() -> bool {
    let mut process = 0;
    // SAFETY: `process` 在调用期间有效。没有前台窗口时编号仍为 0。
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    is_elevated(process)
}
fn is_elevated(process: u32) -> bool {
    // SAFETY: 只传数值，得到的句柄交给 `Owned` 关闭。
    let other = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) };
    let other = other.and_then(|other| {
        // SAFETY: 句柄刚刚打开，只由这里关闭。
        let other = unsafe { Owned::new(other) };
        integrity(*other)
    });
    // SAFETY: 返回当前进程的伪句柄，不必关闭。
    let own = integrity(unsafe { GetCurrentProcess() });
    own.is_ok_and(|own| match other {
        Ok(other) => other > own,
        // 连看都不让看的，权限一定更高。其他错误多半是它刚好结束了，或者没有前台窗口。
        Err(error) => error.code() == E_ACCESSDENIED,
    })
}
fn integrity(process: HANDLE) -> windows::core::Result<u32> {
    let mut token = HANDLE::default();
    // 够放下标签和它指向的 SID，按指针对齐。
    let mut buffer = [0_usize; 16];
    let mut size = 0;
    // SAFETY: 传入的指针在调用期间都有效，大小如实；成功后缓冲区里是一个标签，SID 也在缓冲区里。
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        GetTokenInformation(
            *token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut size,
        )?;
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let last = u32::from(*GetSidSubAuthorityCount(label.Label.Sid)).saturating_sub(1);
        Ok(*GetSidSubAuthority(label.Label.Sid, last))
    }
}

unsafe extern "system" fn on_keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: 代码为 HC_ACTION 时，系统保证它指向有效的结构，直到回调返回。
        let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        if with(|state| state.event(event.dwExtraInfo, 0, || Some(key_input(event)))) {
            return LRESULT(1);
        }
    }
    // SAFETY: 原样交给下一个钩子。
    unsafe { CallNextHookEx(None, code, message, data) }
}
fn key_input(event: &KBDLLHOOKSTRUCT) -> Input {
    // SAFETY: 两个调用都只传数值。被拦下的键不会改变系统记录的状态，所以问到的是电脑看到的情况。
    let pressed = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    // 屏幕键盘、远程桌面等注入的事件可能只有虚拟键。
    let code = match event.scanCode {
        0 => unsafe { MapVirtualKeyW(event.vkCode, MAPVK_VK_TO_VSC_EX) },
        code => code & 0xFF,
    };
    let extended = event.flags.contains(LLKHF_EXTENDED) || code >> 8 == 0xE0;
    let down = !event.flags.contains(LLKHF_UP);
    // 语音输入、表情面板等直接送来的是文字，扫描码里放的是字符，不是哪个键。
    let is_text = event.vkCode == VK_PACKET.0.into();
    Input::Key {
        key: Key::scanned(code, extended).filter(|_| !is_text),
        down,
        held_by_pc: down && pressed(VIRTUAL_KEY(event.vkCode as u16)),
        shortcut: [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(pressed),
    }
}
unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: 代码为 HC_ACTION 时，系统保证它指向有效的结构，直到回调返回。
        let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
        let input = || mouse_input(message.0 as u32, event);
        if with(|state| state.event(event.dwExtraInfo, 1, input)) {
            return LRESULT(1);
        }
    }
    // SAFETY: 原样交给下一个钩子。
    unsafe { CallNextHookEx(None, code, message, data) }
}
fn mouse_input(message: u32, event: &MSLLHOOKSTRUCT) -> Option<Input> {
    let high = event.mouseData >> 16;
    let side = match high {
        1 => MouseInput::Back,
        _ => MouseInput::Forward,
    };
    let (button, down) = match message {
        WM_MOUSEMOVE => {
            // 拦下移动后光标留在原地，所以每次给出的位置减去光标位置，就是这一次的位移。
            let mut cursor = POINT::default();
            // SAFETY: `cursor` 在调用期间有效。
            unsafe {
                use_physical_pixels();
                GetCursorPos(&mut cursor)
            }
            .ok()?;
            return Some(Input::Move {
                dx: event.pt.x - cursor.x,
                dy: event.pt.y - cursor.y,
            });
        }
        WM_MOUSEWHEEL => return Some(Input::Wheel(i32::from(high as i16))),
        // 横向滚动没有用处，但鼠标归主机时也不能漏给电脑。
        WM_MOUSEHWHEEL => return Some(Input::Wheel(0)),
        WM_LBUTTONDOWN => (MouseInput::Left, true),
        WM_LBUTTONUP => (MouseInput::Left, false),
        WM_RBUTTONDOWN => (MouseInput::Right, true),
        WM_RBUTTONUP => (MouseInput::Right, false),
        WM_MBUTTONDOWN => (MouseInput::Middle, true),
        WM_MBUTTONUP => (MouseInput::Middle, false),
        WM_XBUTTONDOWN => (side, true),
        WM_XBUTTONUP => (side, false),
        _ => return None,
    };
    Some(Input::Button { button, down })
}

#[cfg(test)]
mod tests {
    //! 标为 `ignored` 的在当前桌面上用真的钩子。只理会自己注入、带标记的事件，全部拦下或本来就
    //! 没有作用，真实的键鼠照常可用。手动运行：`cargo test -p pc_input -- --ignored --test-threads=1`。

    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, CreateDesktopW, HDESK, SetThreadDesktop,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_SCANCODE, MOUSE_EVENT_FLAGS,
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
        MOUSEEVENTF_XUP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, PostMessageW, WTS_CONSOLE_CONNECT, WTS_REMOTE_CONNECT,
        WTS_SESSION_UNLOCK,
    };

    const TAG: usize = 0x5445_5354;

    #[derive(Default)]
    struct Recorder {
        seen: Mutex<Vec<Input>>,
        lost: AtomicU32,
        reason: Mutex<Option<Loss>>,
        /// 光标要停在哪里。
        cursor: Mutex<Option<(i32, i32)>>,
        /// 没有按着东西。
        idle: bool,
        /// 不装钩子。
        off: bool,
    }
    impl Listener for Recorder {
        fn input(&self, input: Input) -> bool {
            self.seen.lock().unwrap().push(input);
            !matches!(input, Input::Key { key: None, .. })
        }
        fn wants(&self) -> Wants {
            let on = !self.off && self.lost.load(Ordering::SeqCst) == 0;
            Wants {
                keyboard: on,
                mouse: on,
                cursor: *self.cursor.lock().unwrap(),
                check: on && !self.idle,
            }
        }
        fn lost(&self, reason: Loss) {
            *self.reason.lock().unwrap() = Some(reason);
            self.lost.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: TAG,
                },
            },
        }
    }
    fn mouse(dx: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy: 0,
                    mouseData: data as u32,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: TAG,
                },
            },
        }
    }
    fn send(events: &[INPUT]) {
        // SAFETY: 事件和大小都来自同一个类型。
        let sent = unsafe { SendInput(events, size_of::<INPUT>() as i32) };
        assert_eq!(sent as usize, events.len());
        thread::sleep(Duration::from_millis(60));
    }
    fn start() -> (Arc<Recorder>, Hooks) {
        assert!(
            !front_is_elevated(),
            "前台窗口权限更高，收不到任何事件，换个窗口再测"
        );
        let recorder = Arc::new(Recorder::default());
        let hooks = Hooks::start_for(recorder.clone(), Some(TAG)).unwrap();
        hooks.wake();
        thread::sleep(Duration::from_millis(60));
        (recorder, hooks)
    }
    fn pressed(vk: u16) -> bool {
        // SAFETY: 只传数值。
        let state = unsafe { GetAsyncKeyState(vk.into()) };
        state < 0
    }

    /// 语音输入、表情面板和文本扩展工具直接送来文字，扫描码里放的是字符。空格是 0x20，
    /// 正好是 D 键的扫描码，以前会在主机上把左摇杆向右推，字也打不出来。
    #[test]
    fn typed_text_is_never_a_key() {
        let key = |vk: VIRTUAL_KEY, code, flags| {
            let event = KBDLLHOOKSTRUCT {
                vkCode: vk.0.into(),
                scanCode: code,
                flags,
                ..KBDLLHOOKSTRUCT::default()
            };
            match key_input(&event) {
                Input::Key { key, .. } => key,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(key(VK_PACKET, 0x20, Default::default()), None);
        let d = VIRTUAL_KEY(b'D'.into());
        assert_eq!(key(d, 0x20, Default::default()), Key::named("KeyD"));
        for code in 0..=0xFFFF {
            for flags in [Default::default(), LLKHF_UP] {
                assert_eq!(key(VK_PACKET, code, flags), None, "{code:#x}");
            }
        }
    }

    /// 锁屏时先出现的画面还在原来的桌面上，钩子和自检都照常，所以要认系统的通知。
    /// 这里核对向系统登记过，再自己把通知投递给窗口，不会真的锁屏。
    #[test]
    fn leaving_the_session_counts_as_lost() {
        /// 线程的全部窗口，系统可能还附带建了别的。
        fn windows(thread: u32) -> Vec<HWND> {
            unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
                // SAFETY: 就是下面的 `list`，枚举期间一直有效，也只有这里在用。
                unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
                true.into()
            }
            let mut list = Vec::new();
            // SAFETY: 回调和 `list` 只在调用期间使用。
            let _ = unsafe { EnumThreadWindows(thread, Some(add), LPARAM(&raw mut list as isize)) };
            list
        }
        for left in [
            WTS_SESSION_LOCK,
            WTS_CONSOLE_DISCONNECT,
            WTS_REMOTE_DISCONNECT,
        ] {
            let recorder = Arc::new(Recorder {
                off: true,
                ..Recorder::default()
            });
            let lost = || recorder.lost.load(Ordering::SeqCst);
            let hooks = Hooks::start_for(recorder.clone(), Some(TAG)).unwrap();
            let windows = windows(hooks.thread);
            // SAFETY: 只传窗口句柄。没有登记过的会返回错误。
            let registered =
                |window: &&HWND| unsafe { WTSUnRegisterSessionNotification(**window).is_ok() };
            assert_eq!(windows.iter().filter(registered).count(), 1);
            // 前三个是回来，不算离开。
            for what in [
                WTS_SESSION_UNLOCK,
                WTS_CONSOLE_CONNECT,
                WTS_REMOTE_CONNECT,
                left,
            ] {
                let what = WPARAM(what as usize);
                for window in &windows {
                    // SAFETY: 窗口属于被测的线程，消息里只有数值。
                    unsafe {
                        PostMessageW(Some(*window), WM_WTSSESSION_CHANGE, what, LPARAM(0)).unwrap();
                    }
                }
            }
            let start = std::time::Instant::now();
            while lost() == 0 && start.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(1));
            }
            // 等线程处理完排在前面的消息才返回，多算的也会数进来。
            drop(hooks);
            assert_eq!(lost(), 1, "{left}");
            let reason = *recorder.reason.lock().unwrap();
            let expected = match front_is_elevated() {
                true => Loss::Elevated,
                false => Loss::Away,
            };
            assert_eq!(reason, Some(expected), "{left}");
        }
    }

    /// 前台窗口恰好关掉时也查不到它的权限，不能因此当成权限更高而暂停。
    #[test]
    fn only_a_higher_privilege_shuts_us_out() {
        assert!(is_elevated(4), "Windows 的系统进程");
        assert!(!is_elevated(std::process::id()));
        assert!(!is_elevated(0), "没有前台窗口");
        let mut ended = std::process::Command::new("cmd")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();
        ended.wait().unwrap();
        let process = ended.id();
        drop(ended);
        assert!(!is_elevated(process), "已经结束的进程");
    }

    /// 权限提示和 Ctrl+Alt+Del 会换到另一个桌面。这里反过来，让线程待在一个从不显示的桌面上。
    /// 看一次就要发现，不能等自检：闲着时不发自检事件。
    #[test]
    fn a_desktop_the_user_is_not_on_is_noticed() {
        let elsewhere = thread::spawn(|| {
            // SAFETY: 名称在调用期间有效；线程刚刚开始，还没有窗口和钩子。
            let desktop = unsafe {
                let name = w!("PokoLoomTest");
                let flags = Default::default();
                let desktop = CreateDesktopW(name, None, None, flags, GENERIC_ALL.0, None).unwrap();
                SetThreadDesktop(desktop).unwrap();
                desktop
            };
            let recorder = Arc::new(Recorder::default());
            STATE.set(Some(State::new(recorder.clone(), Some(TAG))));
            let lost = [sync, check].map(|act| {
                act();
                let reason = *recorder.reason.lock().unwrap();
                (recorder.lost.load(Ordering::SeqCst), reason)
            });
            STATE.set(None);
            (desktop.0 as usize, lost)
        });
        let (desktop, lost) = elsewhere.join().unwrap();
        // SAFETY: 用它的线程已经结束。
        unsafe { CloseDesktop(HDESK(desktop as _)).unwrap() };
        let away = (1, Some(Loss::Away));
        assert_eq!(lost, [(0, None), away], "钩子装得上，但用户不在这里");
    }

    #[test]
    #[ignore = "会向当前桌面注入带标记的键鼠事件"]
    fn events_are_translated_and_swallowed() {
        let (recorder, hooks) = start();
        let up = KEYEVENTF_KEYUP;
        send(&[
            key(0, 0x11, KEYEVENTF_SCANCODE),
            key(0, 0x4B, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY),
        ]);
        assert!(!pressed(0x57) && !pressed(0x25), "拦下的键不会到电脑");
        send(&[
            key(0, 0x11, KEYEVENTF_SCANCODE | up),
            key(0, 0x4B, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | up),
            // 只有虚拟键的左 Shift 和方向上键。
            key(0xA0, 0, KEYBD_EVENT_FLAGS(0)),
            key(0xA0, 0, up),
            key(0x26, 0, KEYEVENTF_EXTENDEDKEY),
            key(0x26, 0, KEYEVENTF_EXTENDEDKEY | up),
        ]);
        let named = |key: &str, down| Input::Key {
            key: Key::named(key),
            down,
            held_by_pc: false,
            shortcut: false,
        };
        let pair = |key| [named(key, true), named(key, false)];
        let seen = std::mem::take(&mut *recorder.seen.lock().unwrap());
        let mut expected = vec![named("KeyW", true), named("ArrowLeft", true)];
        expected.extend([named("KeyW", false), named("ArrowLeft", false)]);
        expected.extend(pair("ShiftLeft"));
        expected.extend(pair("ArrowUp"));
        assert_eq!(seen, expected);

        // 不认识的键放行。电脑认为它按着，之后的重复也标明归电脑。
        send(&[key(UNASSIGNED.0, 0, KEYBD_EVENT_FLAGS(0))]);
        assert!(pressed(UNASSIGNED.0));
        send(&[
            key(UNASSIGNED.0, 0, KEYBD_EVENT_FLAGS(0)),
            key(UNASSIGNED.0, 0, up),
        ]);
        assert!(!pressed(UNASSIGNED.0));
        let seen = std::mem::take(&mut *recorder.seen.lock().unwrap());
        let held: Vec<_> = seen
            .iter()
            .map(|input| match input {
                Input::Key {
                    key: None,
                    down,
                    held_by_pc,
                    ..
                } => (*down, *held_by_pc),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(held, [(true, false), (true, true), (false, false)]);

        for _ in 0..10 {
            send(&[mouse(12, 0, MOUSEEVENTF_MOVE)]);
        }
        send(&[
            mouse(0, 0, MOUSEEVENTF_LEFTDOWN),
            mouse(0, 0, MOUSEEVENTF_LEFTUP),
            mouse(0, 1, MOUSEEVENTF_XDOWN),
            mouse(0, 1, MOUSEEVENTF_XUP),
            mouse(0, -120, MOUSEEVENTF_WHEEL),
        ]);
        let seen = std::mem::take(&mut *recorder.seen.lock().unwrap());
        let (moves, rest) = seen.split_at(10);
        for step in moves {
            // 光标没有跟着走，位移才不会越积越大。
            assert!(
                matches!(
                    step,
                    Input::Move {
                        dx: 1..60,
                        dy: -2..=2
                    }
                ),
                "{moves:?}"
            );
        }
        let click = |button, down| Input::Button { button, down };
        assert_eq!(
            rest,
            [
                click(MouseInput::Left, true),
                click(MouseInput::Left, false),
                click(MouseInput::Back, true),
                click(MouseInput::Back, false),
                Input::Wheel(-120),
            ]
        );
        assert_eq!(recorder.lost.load(Ordering::SeqCst), 0, "自检没有误报");
        drop(hooks);
        send(&[key(UNASSIGNED.0, 0, up)]);
        assert!(recorder.seen.lock().unwrap().is_empty(), "钩子已经卸掉");
    }

    /// 停放期间移动照常算出位移，光标不动；挪动光标本身不能变成一次很大的位移。
    #[test]
    #[ignore = "会把光标移开不到一秒，期间不要动鼠标"]
    fn the_cursor_is_parked_and_put_back() {
        static JUMPS: AtomicU32 = AtomicU32::new(0);
        const AT: (i32, i32) = (333, 222);
        /// 数一数停到 `AT` 有没有产生不带标记的移动事件。
        unsafe extern "system" fn watch(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
            // SAFETY: 同 `on_mouse`。
            let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
            if code == HC_ACTION as i32 && (event.pt.x, event.pt.y) == AT && event.dwExtraInfo == 0
            {
                JUMPS.fetch_add(1, Ordering::SeqCst);
            }
            // SAFETY: 原样交给下一个钩子。
            unsafe { CallNextHookEx(None, code, message, data) }
        }
        fn cursor() -> (i32, i32) {
            let mut at = POINT::default();
            // SAFETY: `at` 在调用期间有效。
            unsafe {
                use_physical_pixels();
                GetCursorPos(&mut at).unwrap();
            }
            (at.x, at.y)
        }
        let (recorder, hooks) = start();
        let before = cursor();
        let watcher = thread::spawn(|| {
            let _watch = Hook::install(WH_MOUSE_LL, watch).unwrap();
            // SAFETY: 定时器属于本线程，到时后结束取消息的循环。
            unsafe { SetTimer(None, 0, 900, None) };
            let mut message = MSG::default();
            // SAFETY: `message` 在调用期间有效。
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                if message.message == WM_TIMER {
                    break;
                }
            }
        });
        thread::sleep(Duration::from_millis(100));
        *recorder.cursor.lock().unwrap() = Some(AT);
        hooks.wake();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(cursor(), AT);
        for _ in 0..5 {
            send(&[mouse(12, 0, MOUSEEVENTF_MOVE)]);
            assert_eq!(cursor(), AT, "停放期间不跟着走");
        }
        *recorder.cursor.lock().unwrap() = None;
        hooks.wake();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(cursor(), before, "放回原处");
        let seen = std::mem::take(&mut *recorder.seen.lock().unwrap());
        assert_eq!(seen.len(), 5, "{seen:?}");
        let small = |step: &Input| matches!(step, Input::Move { dx: 1..60, .. });
        assert!(seen.iter().all(small), "{seen:?}");
        watcher.join().unwrap();
        assert_eq!(JUMPS.load(Ordering::SeqCst), 0, "挪动光标不产生事件");
        // 卸掉钩子时如果还停着，也要放回去。
        *recorder.cursor.lock().unwrap() = Some(AT);
        hooks.wake();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(cursor(), AT);
        drop(hooks);
        assert_eq!(cursor(), before);
    }

    /// 不注入任何事件。结果取决于此刻的前台窗口，两种情况都要各跑一次：
    /// 普通窗口在前台时没有误报；以管理员身份运行的窗口在前台时，闲着也要发现。
    #[test]
    #[ignore = "要分别在普通窗口和管理员权限的窗口位于前台时运行"]
    fn an_elevated_window_in_front_is_noticed_even_when_idle() {
        let elevated = front_is_elevated();
        let recorder = Arc::new(Recorder {
            idle: true,
            ..Recorder::default()
        });
        let hooks = Hooks::start_for(recorder.clone(), Some(TAG)).unwrap();
        hooks.wake();
        thread::sleep(Duration::from_millis(700));
        assert_eq!(front_is_elevated(), elevated, "测试期间换了窗口，要重跑");
        println!("前台窗口权限更高：{elevated}");
        let reason = *recorder.reason.lock().unwrap();
        assert_eq!(reason, elevated.then_some(Loss::Elevated));
        assert_eq!(recorder.lost.load(Ordering::SeqCst), u32::from(elevated));
    }

    /// 后装的钩子先收到事件。让它吞掉自检事件，等于系统不再把事件交给我们。
    /// 按着东西时马上发现；闲着时不发自检事件，有人动过键鼠才发现。
    #[test]
    #[ignore = "会向当前桌面注入带标记的键鼠事件，期间不要动键鼠"]
    fn losing_the_hook_is_noticed() {
        static PROBES: AtomicU32 = AtomicU32::new(0);
        unsafe extern "system" fn thief(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
            // SAFETY: 同 `on_keyboard`。
            if code == HC_ACTION as i32
                && unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) }.dwExtraInfo == PROBE
            {
                PROBES.fetch_add(1, Ordering::SeqCst);
                return LRESULT(1);
            }
            // SAFETY: 原样交给下一个钩子。
            unsafe { CallNextHookEx(None, code, message, data) }
        }
        /// 本线程的钩子要靠取消息才会被调用。
        fn pump(time: Duration, until: impl Fn() -> bool) -> Duration {
            // SAFETY: 定时器属于本线程，只用来让下面的循环定期醒来。
            let timer = unsafe { SetTimer(None, 0, 20, None) };
            let start = std::time::Instant::now();
            let mut message = MSG::default();
            while start.elapsed() < time && !until() {
                // SAFETY: `message` 在调用期间有效。
                let _ = unsafe { GetMessageW(&mut message, None, 0, 0) };
            }
            // SAFETY: 定时器由本线程创建。
            let _ = unsafe { KillTimer(None, timer) };
            start.elapsed()
        }
        for idle in [false, true] {
            let recorder = Arc::new(Recorder {
                idle,
                ..Recorder::default()
            });
            let hooks = Hooks::start_for(recorder.clone(), Some(TAG)).unwrap();
            hooks.wake();
            let lost = || recorder.lost.load(Ordering::SeqCst);
            thread::sleep(Duration::from_millis(1000));
            assert_eq!(lost(), 0, "没有误报");
            let _thief = Hook::install(WH_KEYBOARD_LL, thief).unwrap();
            PROBES.store(0, Ordering::SeqCst);
            if idle {
                pump(Duration::from_millis(1000), || false);
                let probes = PROBES.load(Ordering::SeqCst);
                assert_eq!((probes, lost()), (0, 0), "没人动过就不发自检事件");
                // 没有作用的一次松开，代替有人动了键鼠。
                let up = key(UNASSIGNED.0, 0, KEYEVENTF_KEYUP);
                // SAFETY: 事件和大小都来自同一个类型。
                unsafe { SendInput(&[up], size_of::<INPUT>() as i32) };
            }
            let took = pump(Duration::from_secs(5), || lost() > 0);
            assert!(took < Duration::from_millis(800), "闲着={idle}：{took:?}");
            drop(hooks);
            assert_eq!(lost(), 1);
            assert_eq!(*recorder.reason.lock().unwrap(), Some(Loss::Unheard));
        }
    }
}
