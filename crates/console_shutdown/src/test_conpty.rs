//! Isolated headless ConPTY child-process harness for Windows integration tests.
//!
//! Spawns target processes inside a fresh `CreatePseudoConsole` with redirected
//! stdio pipes restricted via `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`. No visible
//! window is ever shown, foreground focus is never taken, keyboard input is
//! never synthesized, and the test runner's own console is never touched.

use std::{
    env,
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    path::Path,
    ptr, thread,
    time::Duration,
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

pub struct ConPtyChild {
    process: HANDLE,
    hpc: Option<HPCON>,
    pty_in_write: Option<File>,
    pty_drain: Option<thread::JoinHandle<()>>,
    close_thread: Option<thread::JoinHandle<()>>,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}

impl ConPtyChild {
    pub fn spawn(exe: &Path, args: &[&str], envs: &[(&str, &str)]) -> io::Result<Self> {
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
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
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
                stdout: Some(File::from_raw_handle(stdout_r)),
                stderr: Some(File::from_raw_handle(stderr_r)),
            })
        }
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
        drop(self.stdout.take());
        drop(self.stderr.take());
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
