//! Isolated headless ConPTY child-process harness for Windows integration tests.
//!
//! Spawns target processes inside a fresh `CreatePseudoConsole` with redirected
//! stdio pipes restricted via `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`. No visible
//! window is ever shown, foreground focus is never taken, keyboard input is
//! never synthesized, and the test runner's own console is never touched.
//!
//! Both `stdout` and `stderr` are drained asynchronously so callers always wait
//! with strict timeouts and never deadlock on a full pipe or silent child.

use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    path::Path,
    ptr,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
        WAIT_OBJECT_0,
    },
    Security::SECURITY_ATTRIBUTES,
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON},
        Pipes::CreatePipe,
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

struct PipeCapture {
    buf: Arc<(Mutex<(String, bool)>, Condvar)>,
    reader: Option<thread::JoinHandle<()>>,
}

impl PipeCapture {
    fn spawn(mut file: File) -> Self {
        let buf = Arc::new((Mutex::new((String::new(), false)), Condvar::new()));
        let shared = buf.clone();
        let reader = thread::spawn(move || {
            let mut raw = [0u8; 4096];
            let mut pending = Vec::new();
            loop {
                match file.read(&mut raw) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&raw[..n]);
                        let valid_up_to = match std::str::from_utf8(&pending) {
                            Ok(_) => pending.len(),
                            Err(err) => err.valid_up_to(),
                        };
                        if valid_up_to > 0 {
                            let text = std::str::from_utf8(&pending[..valid_up_to])
                                .unwrap()
                                .to_owned();
                            pending.drain(..valid_up_to);
                            let (lock, cv) = &*shared;
                            let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
                            st.0.push_str(&text);
                            cv.notify_all();
                        }
                    }
                }
            }
            if !pending.is_empty() {
                let tail = String::from_utf8_lossy(&pending).into_owned();
                let (lock, _) = &*shared;
                let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
                st.0.push_str(&tail);
            }
            let (lock, cv) = &*shared;
            let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
            st.1 = true;
            cv.notify_all();
        });
        Self {
            buf,
            reader: Some(reader),
        }
    }

    fn wait_contains(&self, marker: &str, timeout: Duration) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &*self.buf;
        let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if st.0.contains(marker) {
                return Ok(st.0.clone());
            }
            if st.1 {
                return Err(format!("pipe closed before `{marker}`; got:\n{}", st.0));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(format!(
                    "timed out after {timeout:?} waiting for `{marker}`; got:\n{}",
                    st.0
                ));
            };
            if remaining.is_zero() {
                return Err(format!(
                    "timed out after {timeout:?} waiting for `{marker}`; got:\n{}",
                    st.0
                ));
            }
            st = cv
                .wait_timeout(st, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn snapshot(&self) -> String {
        let (lock, _) = &*self.buf;
        lock.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone()
    }

    fn finish(&mut self, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        let (lock, cv) = &*self.buf;
        let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while !st.1 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            st = cv
                .wait_timeout(st, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let text = st.0.clone();
        let eof = st.1;
        drop(st);
        if eof && let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        text
    }
}

pub struct ConPtyChild {
    process: HANDLE,
    hpc: Option<HPCON>,
    pty_in_write: Option<File>,
    pty_drain: Option<thread::JoinHandle<()>>,
    close_thread: Option<thread::JoinHandle<()>>,
    pub stdin: Option<File>,
    stdout: PipeCapture,
    stderr: PipeCapture,
}

impl ConPtyChild {
    pub fn spawn(exe: &Path, args: &[&str], envs: &[(&str, &str)]) -> io::Result<Self> {
        Self::spawn_with_flags(exe, args, envs, 0)
    }

    pub fn spawn_with_flags(
        exe: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        extra_creation_flags: u32,
    ) -> io::Result<Self> {
        // SAFETY: All handles are checked on creation and closed on both error
        // and drop paths; `attr_buf` outlives `CreateProcessW` and
        // `DeleteProcThreadAttributeList`.
        unsafe {
            let mut sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: ptr::null_mut(),
                bInheritHandle: 0,
            };
            let (mut pty_in_r, mut pty_in_w) = (INVALID_HANDLE_VALUE, INVALID_HANDLE_VALUE);
            let (mut pty_out_r, mut pty_out_w) = (INVALID_HANDLE_VALUE, INVALID_HANDLE_VALUE);
            if CreatePipe(&mut pty_in_r, &mut pty_in_w, &sa, 0) == 0 {
                return Err(io::Error::last_os_error());
            }
            if CreatePipe(&mut pty_out_r, &mut pty_out_w, &sa, 0) == 0 {
                CloseHandle(pty_in_r);
                CloseHandle(pty_in_w);
                return Err(io::Error::last_os_error());
            }

            let mut hpc: HPCON = 0;
            let hr = CreatePseudoConsole(COORD { X: 80, Y: 25 }, pty_in_r, pty_out_w, 0, &mut hpc);
            CloseHandle(pty_in_r);
            CloseHandle(pty_out_w);
            if hr != 0 {
                CloseHandle(pty_in_w);
                CloseHandle(pty_out_r);
                return Err(io::Error::from_raw_os_error(hr));
            }

            let mut pty_out_file = File::from_raw_handle(pty_out_r);
            let pty_drain = thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = pty_out_file.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                }
            });

            sa.bInheritHandle = 1;
            let (mut stdin_r, mut stdin_w) = (INVALID_HANDLE_VALUE, INVALID_HANDLE_VALUE);
            let (mut stdout_r, mut stdout_w) = (INVALID_HANDLE_VALUE, INVALID_HANDLE_VALUE);
            let (mut stderr_r, mut stderr_w) = (INVALID_HANDLE_VALUE, INVALID_HANDLE_VALUE);
            if CreatePipe(&mut stdin_r, &mut stdin_w, &sa, 0) == 0
                || CreatePipe(&mut stdout_r, &mut stdout_w, &sa, 0) == 0
                || CreatePipe(&mut stderr_r, &mut stderr_w, &sa, 0) == 0
            {
                let err = io::Error::last_os_error();
                for h in [stdin_r, stdin_w, stdout_r, stdout_w, stderr_r, stderr_w] {
                    if h != INVALID_HANDLE_VALUE {
                        CloseHandle(h);
                    }
                }
                ClosePseudoConsole(hpc);
                CloseHandle(pty_in_w);
                let _ = pty_drain.join();
                return Err(err);
            }
            SetHandleInformation(stdin_w, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(stdout_r, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(stderr_r, HANDLE_FLAG_INHERIT, 0);

            let mut attr_size: usize = 0;
            InitializeProcThreadAttributeList(ptr::null_mut(), 2, 0, &mut attr_size);
            let mut attr_buf = vec![0u64; attr_size.div_ceil(size_of::<u64>())];
            let attr_list = attr_buf.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(attr_list, 2, 0, &mut attr_size) == 0 {
                let err = io::Error::last_os_error();
                for h in [stdin_r, stdin_w, stdout_r, stdout_w, stderr_r, stderr_w] {
                    CloseHandle(h);
                }
                ClosePseudoConsole(hpc);
                CloseHandle(pty_in_w);
                let _ = pty_drain.join();
                return Err(err);
            }

            let mut inherit_handles: [HANDLE; 3] = [stdin_r, stdout_w, stderr_w];
            let ok_pty = UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const _,
                size_of::<HPCON>(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            let ok_handles = UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherit_handles.as_mut_ptr().cast(),
                size_of::<[HANDLE; 3]>(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            if ok_pty == 0 || ok_handles == 0 {
                let err = io::Error::last_os_error();
                DeleteProcThreadAttributeList(attr_list);
                for h in [stdin_r, stdin_w, stdout_r, stdout_w, stderr_r, stderr_w] {
                    CloseHandle(h);
                }
                ClosePseudoConsole(hpc);
                CloseHandle(pty_in_w);
                let _ = pty_drain.join();
                return Err(err);
            }

            let mut si: STARTUPINFOEXW = zeroed();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = stdin_r;
            si.StartupInfo.hStdOutput = stdout_w;
            si.StartupInfo.hStdError = stderr_w;
            si.lpAttributeList = attr_list;

            let cmdline = build_cmdline(exe, args);
            let mut cmd_wide: Vec<u16> = OsStr::new(&cmdline).encode_wide().chain([0]).collect();
            let env_wide = build_env_block(envs);

            let mut pi: PROCESS_INFORMATION = zeroed();
            let ok = CreateProcessW(
                ptr::null(),
                cmd_wide.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | extra_creation_flags,
                env_wide.as_ptr().cast(),
                ptr::null(),
                &si.StartupInfo,
                &mut pi,
            );
            let err = io::Error::last_os_error();

            DeleteProcThreadAttributeList(attr_list);
            CloseHandle(stdin_r);
            CloseHandle(stdout_w);
            CloseHandle(stderr_w);

            if ok == 0 {
                CloseHandle(stdin_w);
                CloseHandle(stdout_r);
                CloseHandle(stderr_r);
                ClosePseudoConsole(hpc);
                CloseHandle(pty_in_w);
                let _ = pty_drain.join();
                return Err(err);
            }

            CloseHandle(pi.hThread);
            Ok(Self {
                process: pi.hProcess,
                hpc: Some(hpc),
                pty_in_write: Some(File::from_raw_handle(pty_in_w)),
                pty_drain: Some(pty_drain),
                close_thread: None,
                stdin: Some(File::from_raw_handle(stdin_w)),
                stdout: PipeCapture::spawn(File::from_raw_handle(stdout_r)),
                stderr: PipeCapture::spawn(File::from_raw_handle(stderr_r)),
            })
        }
    }

    pub fn write_stdin(&mut self, data: &[u8]) -> io::Result<()> {
        if let Some(stdin) = self.stdin.as_mut() {
            stdin.write_all(data)?;
            stdin.flush()?;
        }
        Ok(())
    }

    pub fn wait_stdout_contains(&self, marker: &str, timeout: Duration) -> Result<String, String> {
        self.stdout.wait_contains(marker, timeout)
    }

    pub fn wait_stderr_contains(&self, marker: &str, timeout: Duration) -> Result<String, String> {
        self.stderr.wait_contains(marker, timeout)
    }

    pub fn stdout_snapshot(&self) -> String {
        self.stdout.snapshot()
    }

    pub fn stderr_snapshot(&self) -> String {
        self.stderr.snapshot()
    }

    /// Sends a real `CTRL_C_EVENT` to only the process(es) inside this ConPTY
    /// by writing ETX (`0x03`) to the pseudo-console input pipe.
    pub fn send_ctrl_c(&mut self) -> io::Result<()> {
        if let Some(pty_in) = self.pty_in_write.as_mut() {
            pty_in.write_all(&[0x03])?;
            pty_in.flush()?;
        }
        Ok(())
    }

    /// Triggers a real `CTRL_CLOSE_EVENT` on this isolated pseudo-console.
    pub fn trigger_console_close(&mut self) {
        if let Some(hpc) = self.hpc.take() {
            self.close_thread = Some(thread::spawn(move || unsafe {
                ClosePseudoConsole(hpc);
            }));
        }
    }

    pub fn wait_exit(&mut self, timeout: Duration) -> Option<u32> {
        let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        let rc = unsafe { WaitForSingleObject(self.process, ms) };
        if rc == WAIT_OBJECT_0 {
            let mut code: u32 = 0;
            unsafe { GetExitCodeProcess(self.process, &mut code) };
            Some(code)
        } else {
            None
        }
    }

    /// Waits for process exit within `timeout`, then drains buffered stdout and
    /// stderr (bounded) and returns `(exit_code, stdout, stderr)`.
    pub fn wait_exit_and_collect(&mut self, timeout: Duration) -> (Option<u32>, String, String) {
        let code = self.wait_exit(timeout);
        let drain_budget = if code.is_some() {
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
        let out = self.stdout.finish(drain_budget);
        let err = self.stderr.finish(drain_budget);
        (code, out, err)
    }
}

impl Drop for ConPtyChild {
    fn drop(&mut self) {
        if self.wait_exit(Duration::ZERO).is_none() {
            unsafe {
                TerminateProcess(self.process, 1);
                WaitForSingleObject(self.process, 5_000);
            }
        }
        drop(self.stdin.take());
        let _ = self.stdout.finish(Duration::from_secs(1));
        let _ = self.stderr.finish(Duration::from_secs(1));
        if let Some(hpc) = self.hpc.take() {
            unsafe { ClosePseudoConsole(hpc) };
        }
        if let Some(t) = self.close_thread.take() {
            let _ = t.join();
        }
        drop(self.pty_in_write.take());
        if let Some(t) = self.pty_drain.take() {
            let _ = t.join();
        }
        unsafe { CloseHandle(self.process) };
    }
}

fn build_cmdline(exe: &Path, args: &[&str]) -> String {
    let mut out = format!("\"{}\"", exe.display());
    for arg in args {
        out.push(' ');
        if arg.is_empty() || arg.contains([' ', '\t', '"']) {
            out.push('"');
            let mut backslashes = 0usize;
            for ch in arg.chars() {
                if ch == '\\' {
                    backslashes += 1;
                } else if ch == '"' {
                    for _ in 0..backslashes * 2 + 1 {
                        out.push('\\');
                    }
                    out.push('"');
                    backslashes = 0;
                } else {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(ch);
                }
            }
            for _ in 0..backslashes * 2 {
                out.push('\\');
            }
            out.push('"');
        } else {
            out.push_str(arg);
        }
    }
    out
}

fn build_env_block(envs: &[(&str, &str)]) -> Vec<u16> {
    let mut env_map: Vec<(String, String)> = env::vars()
        .filter(|(k, _)| !envs.iter().any(|(ek, _)| k.eq_ignore_ascii_case(ek)))
        .collect();
    for (k, v) in envs {
        env_map.push(((*k).to_owned(), (*v).to_owned()));
    }
    env_map.sort_by_key(|a| a.0.to_ascii_uppercase());
    let mut wide = Vec::new();
    for (k, v) in &env_map {
        wide.extend(OsStr::new(k).encode_wide());
        wide.push(b'=' as u16);
        wide.extend(OsStr::new(v).encode_wide());
        wide.push(0);
    }
    wide.push(0);
    wide
}
