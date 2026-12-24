use std::{
    io,
    time::{Duration, Instant},
};

use crate::{Frame, ReceivedLine};

/// 每次协议交换的最大读写预算，单位毫秒。
pub const SERIAL_TIMEOUT: Duration = Duration::from_millis(200);

/// Whether a frame crossed the transport's submission boundary.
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

    /// Recheck an external commit gate immediately before submission. The
    /// default keeps existing transports source-compatible; system transports
    /// override it to check again after configuring the OS handle.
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

    /// 超时保留半行。不得把旧行跨连接传递。
    fn read_line_deadline(&mut self, deadline: Instant) -> io::Result<ReceivedLine>;

    /// 仅在新连接握手前清空，不能吞掉在途回复。
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()>;

    /// 空闲时快速查询当前句柄，不收发字节。返回 false 使连接失效；不支持探测时沿用读写判错。
    fn is_connected(&self) -> bool {
        true
    }

    /// 关闭当前端口并丢弃残留数据。可在打开失败后调用，须能在短时间内完成。
    fn close(&mut self);
}

/// 基于系统驱动的真实串口传输。实例初始未打开，从首选波特率开始握手。
#[derive(Default)]
pub struct SystemSerialTransport {
    port: Option<Box<dyn serialport::SerialPort>>,
    line: LineBuffer,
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
        let port = self
            .port
            .as_deref_mut()
            .ok_or(io::ErrorKind::NotConnected)?;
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

impl SerialTransport for SystemSerialTransport {
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        self.close();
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
        self.port = Some(port);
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

    fn read_line_deadline(&mut self, deadline: Instant) -> io::Result<ReceivedLine> {
        let mut line = std::mem::take(&mut self.line);
        let result = line.read_with(|buf| self.read(buf, deadline));
        self.line = line;
        result
    }

    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.line.0.clear();
        self.port(deadline)?
            .clear(serialport::ClearBuffer::Input)
            .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))
    }

    fn is_connected(&self) -> bool {
        // Windows 通过 ClearCommError 查询原句柄，空队列有效，同名端口重插不能替代旧句柄。
        self.port
            .as_ref()
            .is_some_and(|port| port.bytes_to_read().is_ok())
    }

    fn close(&mut self) {
        self.line.0.clear();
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

#[derive(Default)]
pub(crate) struct LineBuffer(pub(crate) Vec<u8>);
impl LineBuffer {
    pub(crate) fn read_with(
        &mut self,
        mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<ReceivedLine> {
        let mut byte = [0];
        loop {
            if read(&mut byte)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if byte[0] == b'\n' {
                return Ok(ReceivedLine(std::mem::take(&mut self.0)));
            }
            if self.0.len() >= 4096 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.0.push(byte[0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn timeout_preserves_every_split() {
        let line = b"HID-K muted=1\n";
        for split in 0..line.len() {
            let mut buffer = LineBuffer::default();
            let mut data = line.iter().enumerate().peekable();
            let mut timeout = true;
            let mut read = |out: &mut [u8]| {
                if timeout && data.peek().unwrap().0 == split {
                    timeout = false;
                    return Err(io::ErrorKind::TimedOut.into());
                }
                out[0] = *data.next().unwrap().1;
                Ok(1)
            };
            assert!(
                matches!(buffer.read_with(&mut read),Err(e) if e.kind()==io::ErrorKind::TimedOut)
            );
            assert_eq!(buffer.read_with(read).unwrap().0, b"HID-K muted=1");
        }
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
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::WriteZero));
        assert_eq!(calls.get(), 1);
    }
    #[test]
    fn gate_rejection_before_submission_is_distinct() {
        let result = write_loop_with(b"D 0\n", &|| false, |_| Ok(0), false);
        assert_eq!(result.unwrap(), WriteCommit::Rejected);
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
                    Err(io::Error::from(io::ErrorKind::Interrupted))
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
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::TimedOut));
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
