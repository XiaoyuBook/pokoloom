use std::{
    io,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::Frame;

/// 每次协议交换的最大读写预算，单位毫秒。
pub const SERIAL_TIMEOUT: Duration = Duration::from_millis(200);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteCommit {
    Rejected,
    Submitted,
}

/// 单个连接的字节传输。由同一个串口线程依次调用，一个实例按打开、读写、关闭的顺序使用。
/// 各方法须遵守共享单调时钟 `Instant` 的绝对截止时间，发生超时应返回 `TimedOut`。
/// 写失败可能已提交部分字节，不重发旧帧。通道仍可写时仅尝试换行、松键与归中。
pub trait SerialTransport: Send + 'static {
    /// 打开端口。`port` 为设备名，`baud_rate` 单位位/秒，采用 8N1、无流控。
    /// 成功后可收发，失败后实例会先关闭，才会重新打开。
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()>;

    /// 在截止时间前提交完整字节序列。成功只证明串口写入，设备应答须另读。
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()>;
    fn write_if(
        &mut self,
        frame: Frame,
        deadline: Instant,
        allow: &dyn Fn() -> bool,
    ) -> io::Result<WriteCommit> {
        if !allow() {
            return Ok(WriteCommit::Rejected);
        }
        self.write_all(frame, deadline)
            .map(|()| WriteCommit::Submitted)
    }

    /// 读最多 `buffer.len()` 字节，在截止时间前返回已读数据，`0` 表示流结束。
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize>;

    /// 仅在刚打开端口后清空，不能吞掉在途回复。
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()>;

    /// 空闲时快速查询当前句柄，不收发字节。返回 false 使连接失效；不支持探测时沿用读写判错。
    fn is_connected(&self) -> bool {
        true
    }

    /// 关闭当前端口并丢弃残留数据。可在打开失败后调用。应尽快返回，但系统归还句柄可能要几秒
    /// 甚至不返回：连接结束时的结果在调用它之前就已确定，不受它耗时的影响。
    /// 句柄归还之前，对同一端口的 `open` 必须失败（真实串口返回 `ResourceBusy`），不得当作空闲端口。
    fn close(&mut self);
}

/// 本进程正占着句柄的串口名。系统归还句柄可能要几秒，其间连接的结果已经报告，
/// 所以要靠这份登记挡住对同一端口的再次打开：不去试探系统，直接说端口正忙。
static CLAIMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 一个端口名的占用，从打开之前到句柄归还之后。
struct Claim(String);
impl Claim {
    /// 端口已被本进程占着时返回 `None`。
    fn take(port: &str) -> Option<Self> {
        // 同一个端口的不同写法算同一个。
        let key = if cfg!(windows) {
            let name = port.strip_prefix(r"\\.\").unwrap_or(port);
            name.to_ascii_uppercase()
        } else {
            port.to_owned()
        };
        let mut claimed = CLAIMED.lock().unwrap_or_else(PoisonError::into_inner);
        if claimed.contains(&key) {
            return None;
        }
        claimed.push(key.clone());
        Some(Self(key))
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut claimed = CLAIMED.lock().unwrap_or_else(PoisonError::into_inner);
        claimed.retain(|name| *name != self.0);
    }
}

/// 句柄连同它的占用。字段按声明顺序析构：先把句柄还给系统，多久都等，然后才解除占用。
struct Held<P> {
    port: P,
    _claim: Claim,
}

/// 打开端口之前：先把这个传输自己手里的句柄还掉（可能正是同一个端口，否则会被自己的占用挡住），
/// 再登记占用。本进程别处还占着这个端口的句柄（多半是上一次连接的，系统还没收回去）时不碰它。
fn reserve<P>(held: &mut Option<Held<P>>, port: &str) -> io::Result<Claim> {
    *held = None;
    Claim::take(port).ok_or(io::ErrorKind::ResourceBusy.into())
}

/// 基于系统驱动的真实串口传输。实例初始未打开，从首选波特率开始握手。
#[derive(Default)]
pub struct SystemSerialTransport {
    port: Option<Held<Box<dyn serialport::SerialPort>>>,
}

impl SystemSerialTransport {
    /// 创建未打开的真实串口传输，不枚举端口，也不发送字节。
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步枚举原生串口名。Windows 仅返回 `COM` 设备，枚举失败返回错误。
    pub fn available_ports() -> io::Result<Vec<String>> {
        let mut ports: Vec<_> = serialport::available_ports()
            .map_err(serial_error)?
            .into_iter()
            .map(|port| port.port_name)
            .filter(|name| {
                !cfg!(windows)
                    || name
                        .get(..3)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("COM"))
            })
            .collect();
        ports.sort_unstable();
        ports.dedup();
        Ok(ports)
    }

    fn port(&mut self, deadline: Instant) -> io::Result<&mut dyn serialport::SerialPort> {
        let held = self.port.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let port = held.port.as_mut();
        let timeout = remaining(deadline)?;
        // Windows 串口库的配置接口只保留错误种类和本地化描述。对已打开端口设置有效超时失败时，
        // 将端口视为不可继续使用，避免拔线发生在配置阶段时丢失原生错误码所代表的掉线语义。
        port.set_timeout(timeout).map_err(|error| {
            if cfg!(windows) {
                io::Error::from(io::ErrorKind::NotConnected)
            } else {
                serial_error(error)
            }
        })?;
        Ok(port)
    }
}

impl SystemSerialTransport {
    fn write_loop(
        &mut self,
        frame: Frame,
        deadline: Instant,
        allow: &dyn Fn() -> bool,
    ) -> io::Result<WriteCommit> {
        write_loop_with(
            &frame.0,
            allow,
            |bytes| {
                let port = self.port(deadline)?;
                if !allow() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                port.write(bytes)
            },
            cfg!(windows),
        )
    }
}

impl SerialTransport for SystemSerialTransport {
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        let claim = reserve(&mut self.port, port)?;
        let mut port = serialport::new(port, baud_rate)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(remaining(deadline)?)
            .open()
            .map_err(serial_error)?;
        // Windows 上 serialport 4.10.1 的 open() 已用一次 SetCommState 同时撤掉 RTS 和 DTR。
        // 这里再明确写一次，不依赖该库的默认值。实际线路上的变化尚待实机核实。
        port.write_request_to_send(false).map_err(serial_error)?;
        port.write_data_terminal_ready(false)
            .map_err(serial_error)?;
        self.port = Some(Held {
            port,
            _claim: claim,
        });
        Ok(())
    }

    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        match self.write_loop(frame, deadline, &|| true)? {
            WriteCommit::Submitted => Ok(()),
            WriteCommit::Rejected => Err(io::ErrorKind::Interrupted.into()),
        }
    }

    fn write_if(
        &mut self,
        frame: Frame,
        deadline: Instant,
        allow: &dyn Fn() -> bool,
    ) -> io::Result<WriteCommit> {
        self.write_loop(frame, deadline, allow)
    }

    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        loop {
            match self.port(deadline)?.read(buffer) {
                Err(error)
                    if error.kind() == io::ErrorKind::Interrupted
                        && error.raw_os_error() != Some(995) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }

    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.port(deadline)?
            .clear(serialport::ClearBuffer::Input)
            .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))
    }

    fn is_connected(&self) -> bool {
        // Windows 通过 ClearCommError 查询原句柄，空队列有效，同名端口重插不能替代旧句柄。
        self.port
            .as_ref()
            .is_some_and(|held| held.port.bytes_to_read().is_ok())
    }

    fn close(&mut self) {
        self.port = None;
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        // Windows 网关的原生字段以整毫秒计，向上取整防止亚毫秒变为 0 的特殊值。
        Ok(Duration::from_millis(
            left.as_nanos().div_ceil(1_000_000).min(200) as u64,
        ))
    }
}

fn serial_error(error: serialport::Error) -> io::Error {
    match error.kind() {
        serialport::ErrorKind::NoDevice => io::Error::from(io::ErrorKind::NotConnected),
        serialport::ErrorKind::InvalidInput => io::ErrorKind::InvalidInput.into(),
        serialport::ErrorKind::Io(kind) => kind.into(),
        _ => io::ErrorKind::Other.into(),
    }
}

fn write_loop_with(
    mut bytes: &[u8],
    allow: &dyn Fn() -> bool,
    mut write: impl FnMut(&[u8]) -> io::Result<usize>,
    windows: bool,
) -> io::Result<WriteCommit> {
    if !allow() {
        return Ok(WriteCommit::Rejected);
    }
    let mut submitted = false;
    while !bytes.is_empty() {
        if !allow() {
            return if submitted {
                Err(io::ErrorKind::WriteZero.into())
            } else {
                Ok(WriteCommit::Rejected)
            };
        }
        match write(bytes) {
            Ok(0) => {
                return Err(if windows {
                    io::ErrorKind::TimedOut
                } else {
                    io::ErrorKind::WriteZero
                }
                .into());
            }
            Ok(count) => {
                submitted = true;
                bytes = &bytes[count..];
            }
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    && error.raw_os_error() != Some(995) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(WriteCommit::Submitted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::mpsc, thread};

    /// 归还要等测试放行的句柄。
    struct SlowHandle(mpsc::Receiver<()>, mpsc::Sender<()>);
    impl Drop for SlowHandle {
        fn drop(&mut self) {
            self.1.send(()).unwrap();
            let _ = self.0.recv();
        }
    }
    #[test]
    fn a_port_stays_claimed_until_its_handle_is_back() {
        let name = "claim-test-slow";
        let (release, gate) = mpsc::channel();
        let (dropping, reached) = mpsc::channel();
        let held = Held {
            port: SlowHandle(gate, dropping),
            _claim: Claim::take(name).unwrap(),
        };
        assert!(Claim::take(name).is_none());
        let closing = thread::spawn(move || drop(held));
        // 句柄正在归还，还没还完：端口仍然占着，真实传输不去碰它。
        reached.recv().unwrap();
        assert!(Claim::take(name).is_none());
        let error = SystemSerialTransport::new()
            .open(name, 115_200, Instant::now() + SERIAL_TIMEOUT)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ResourceBusy);
        release.send(()).unwrap();
        closing.join().unwrap();
        assert!(Claim::take(name).is_some());
    }
    /// 同一个传输不先关闭就重开自己正占着的端口：先还掉自己的句柄，不会被自己挡住。
    #[test]
    fn reopening_its_own_port_gives_the_old_handle_back_first() {
        let name = "claim-test-reopen";
        let mut held = Some(Held {
            port: (),
            _claim: Claim::take(name).unwrap(),
        });
        let claim = reserve(&mut held, name).expect("its own handle is in the way");
        assert!(held.is_none());
        // 别人占着的照旧拒绝。
        let mut other: Option<Held<()>> = None;
        let refused = reserve(&mut other, name).map(drop).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy);
        drop(claim);
        assert!(reserve(&mut other, name).is_ok());
    }
    /// 只为占住传输里的句柄位置：除了被丢弃，什么都不该发生在它身上。
    struct FakeHandle(mpsc::Sender<()>);
    impl Drop for FakeHandle {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    impl io::Read for FakeHandle {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            unreachable!()
        }
    }
    impl io::Write for FakeHandle {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            unreachable!()
        }
        fn flush(&mut self) -> io::Result<()> {
            unreachable!()
        }
    }
    impl serialport::SerialPort for FakeHandle {
        fn name(&self) -> Option<String> {
            unreachable!()
        }
        fn baud_rate(&self) -> serialport::Result<u32> {
            unreachable!()
        }
        fn data_bits(&self) -> serialport::Result<serialport::DataBits> {
            unreachable!()
        }
        fn flow_control(&self) -> serialport::Result<serialport::FlowControl> {
            unreachable!()
        }
        fn parity(&self) -> serialport::Result<serialport::Parity> {
            unreachable!()
        }
        fn stop_bits(&self) -> serialport::Result<serialport::StopBits> {
            unreachable!()
        }
        fn timeout(&self) -> Duration {
            unreachable!()
        }
        fn set_baud_rate(&mut self, _: u32) -> serialport::Result<()> {
            unreachable!()
        }
        fn set_data_bits(&mut self, _: serialport::DataBits) -> serialport::Result<()> {
            unreachable!()
        }
        fn set_flow_control(&mut self, _: serialport::FlowControl) -> serialport::Result<()> {
            unreachable!()
        }
        fn set_parity(&mut self, _: serialport::Parity) -> serialport::Result<()> {
            unreachable!()
        }
        fn set_stop_bits(&mut self, _: serialport::StopBits) -> serialport::Result<()> {
            unreachable!()
        }
        fn set_timeout(&mut self, _: Duration) -> serialport::Result<()> {
            unreachable!()
        }
        fn write_request_to_send(&mut self, _: bool) -> serialport::Result<()> {
            unreachable!()
        }
        fn write_data_terminal_ready(&mut self, _: bool) -> serialport::Result<()> {
            unreachable!()
        }
        fn read_clear_to_send(&mut self) -> serialport::Result<bool> {
            unreachable!()
        }
        fn read_data_set_ready(&mut self) -> serialport::Result<bool> {
            unreachable!()
        }
        fn read_ring_indicator(&mut self) -> serialport::Result<bool> {
            unreachable!()
        }
        fn read_carrier_detect(&mut self) -> serialport::Result<bool> {
            unreachable!()
        }
        fn bytes_to_read(&self) -> serialport::Result<u32> {
            unreachable!()
        }
        fn bytes_to_write(&self) -> serialport::Result<u32> {
            unreachable!()
        }
        fn clear(&self, _: serialport::ClearBuffer) -> serialport::Result<()> {
            unreachable!()
        }
        fn try_clone(&self) -> serialport::Result<Box<dyn serialport::SerialPort>> {
            unreachable!()
        }
        fn set_break(&self) -> serialport::Result<()> {
            unreachable!()
        }
        fn clear_break(&self) -> serialport::Result<()> {
            unreachable!()
        }
    }
    /// 真实传输的 `open` 把自己手里的句柄交给 `reserve`：不先关闭就重开自己占着的端口，
    /// 旧句柄先还掉，也不会被自己的占用登记挡成“端口忙”。期限已过，所以系统不会被问到。
    #[test]
    fn the_real_transport_gives_its_own_handle_back_when_it_reopens() {
        let name = "claim-test-own";
        let (dropped, seen) = mpsc::channel();
        let mut transport = SystemSerialTransport::new();
        transport.port = Some(Held {
            port: Box::new(FakeHandle(dropped)),
            _claim: Claim::take(name).unwrap(),
        });
        let error = transport.open(name, 115_200, Instant::now()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut, "refused by itself");
        seen.try_recv().expect("the old handle was not given back");
        assert!(transport.port.is_none());
        // 没打开成，占用也不留下。
        assert!(Claim::take(name).is_some());
    }
    #[test]
    fn a_claim_is_for_one_port_and_ends_when_dropped() {
        let first = Claim::take("claim-test-a").unwrap();
        assert!(Claim::take("claim-test-a").is_none());
        assert!(Claim::take("claim-test-b").is_some());
        drop(first);
        assert!(Claim::take("claim-test-a").is_some());
    }
    #[cfg(windows)]
    #[test]
    fn spellings_of_one_port_are_one_port() {
        let _held = Claim::take(r"\\.\claim-test-Spelling9").unwrap();
        assert!(Claim::take("CLAIM-TEST-SPELLING9").is_none());
        assert!(Claim::take("claim-test-spelling9").is_none());
        assert!(Claim::take("claim-test-spelling90").is_some());
    }
    #[test]
    fn gate_rejects_before_first_byte_and_reports_partial_after_latch() {
        let allowed = Cell::new(true);
        let calls = Cell::new(0);
        let result = write_loop_with(
            b"D 55\n",
            &|| allowed.get(),
            |bytes| {
                calls.set(calls.get() + 1);
                allowed.set(false);
                Ok(bytes.len().min(2))
            },
            false,
        );
        assert!(matches!(result, Err(error) if error.kind()==io::ErrorKind::WriteZero));
        assert_eq!(calls.get(), 1);
    }
    #[test]
    fn gate_rejection_before_submission_is_distinct() {
        assert_eq!(
            write_loop_with(b"D 0\n", &|| false, |_| Ok(0), false).unwrap(),
            WriteCommit::Rejected
        );
    }
    #[test]
    fn interrupted_write_retries_under_the_gate() {
        let mut calls = 0;
        let result = write_loop_with(
            b"OK",
            &|| true,
            |bytes| {
                calls += 1;
                if calls == 1 {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(bytes.len())
                }
            },
            false,
        );
        assert_eq!(result.unwrap(), WriteCommit::Submitted);
        assert_eq!(calls, 2);
    }
    #[test]
    fn windows_zero_after_a_prefix_remains_a_timeout() {
        let mut calls = 0;
        let result = write_loop_with(
            b"FRAME",
            &|| true,
            |bytes| {
                calls += 1;
                if calls == 1 {
                    Ok(bytes.len().min(2))
                } else {
                    Ok(0)
                }
            },
            true,
        );
        assert!(matches!(result,Err(error) if error.kind()==io::ErrorKind::TimedOut));
    }
    #[test]
    fn windows_abort_code_is_not_retried() {
        let mut calls = 0;
        let result = write_loop_with(
            b"FRAME",
            &|| true,
            |_| {
                calls += 1;
                Err(io::Error::from_raw_os_error(995))
            },
            false,
        );
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
