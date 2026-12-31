use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use split_core::SplitError;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, DisconnectNamedPipe, WaitNamedPipeW, CreateNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use crate::protocol::{RpcRequest, RpcResponse, DEFAULT_PIPE_NAME, MAX_FRAME_BYTES};

/// Security Descriptor allowing:
/// - SYSTEM (SY): Full access
/// - Built-in Administrators (BA): Full access
/// - Authenticated Users (AU): Read/Write (so desktop tray UI needs no elevation)
/// Remote clients are additionally rejected via `PIPE_REJECT_REMOTE_CLIENTS`.
const PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)";

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

struct OwnedHandle(HANDLE);

unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OwnedSd(PSECURITY_DESCRIPTOR);

impl Drop for OwnedSd {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0 .0));
            }
        }
    }
}

fn create_pipe_instance(pipe_name: &str) -> Result<OwnedHandle, SplitError> {
    let name_w = to_wide(pipe_name);
    let sddl_w = to_wide(PIPE_SDDL);
    let mut sd = PSECURITY_DESCRIPTOR::default();

    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| SplitError::Os(format!("初始化命名管道安全描述符失败：{e}")))?;
    }
    let _sd_guard = OwnedSd(sd);

    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };

    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(name_w.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            5000,
            Some(&sa),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        return Err(SplitError::Os(format!("创建命名管道失败：{err}")));
    }
    Ok(OwnedHandle(handle))
}

fn read_line_bounded(handle: HANDLE) -> Result<Vec<u8>, SplitError> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let mut bytes_read = 0u32;
        let res = unsafe { ReadFile(handle, Some(&mut chunk), Some(&mut bytes_read), None) };
        if let Err(err) = res {
            let win_err = unsafe { GetLastError() };
            if win_err == ERROR_BROKEN_PIPE || win_err == ERROR_NO_DATA {
                break;
            }
            return Err(SplitError::Io(format!("读取命名管道失败：{err}")));
        }
        if bytes_read == 0 {
            break;
        }
        let slice = &chunk[..bytes_read as usize];
        if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&slice[..pos]);
            break;
        }
        buf.extend_from_slice(slice);
        if buf.len() > MAX_FRAME_BYTES {
            return Err(SplitError::Validation("RPC 请求超过最大长度限制。".to_string()));
        }
    }
    Ok(buf)
}

fn write_line(handle: HANDLE, payload: &[u8]) -> Result<(), SplitError> {
    let mut data = Vec::with_capacity(payload.len() + 1);
    data.extend_from_slice(payload);
    data.push(b'\n');

    let mut written_total = 0usize;
    while written_total < data.len() {
        let mut written = 0u32;
        unsafe {
            WriteFile(handle, Some(&data[written_total..]), Some(&mut written), None)
                .map_err(|e| SplitError::Io(format!("写入命名管道失败：{e}")))?;
        }
        if written == 0 {
            return Err(SplitError::Io("写入命名管道返回 0 字节。".to_string()));
        }
        written_total += written as usize;
    }
    unsafe {
        let _ = FlushFileBuffers(handle);
    }
    Ok(())
}

pub struct NamedPipeServer {
    pipe_name: String,
}

impl NamedPipeServer {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
        }
    }

    pub fn default_service() -> Self {
        Self::new(DEFAULT_PIPE_NAME)
    }

    /// Runs the blocking RPC accept loop until `stop_flag` is set to `true`.
    pub fn run<F>(&self, stop_flag: Arc<AtomicBool>, handler: F) -> Result<(), SplitError>
    where
        F: Fn(RpcRequest) -> RpcResponse + Send + Sync + 'static,
    {
        let handler = Arc::new(handler);
        while !stop_flag.load(Ordering::Relaxed) {
            let pipe = create_pipe_instance(&self.pipe_name)?;
            let connected = unsafe { ConnectNamedPipe(pipe.0, None) };
            if connected.is_err() {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    continue;
                }
            }
            if stop_flag.load(Ordering::Relaxed) {
                unsafe {
                    let _ = DisconnectNamedPipe(pipe.0);
                }
                break;
            }

            let h = handler.clone();
            std::thread::spawn(move || {
                let pipe = pipe;
                if let Ok(req_bytes) = read_line_bounded(pipe.0) {
                    if !req_bytes.is_empty() {
                        let resp = match serde_json::from_slice::<RpcRequest>(&req_bytes) {
                            Ok(req) => h(req),
                            Err(e) => RpcResponse::err("INVALID_REQUEST", format!("非法 RPC 请求：{e}")),
                        };
                        if let Ok(resp_bytes) = serde_json::to_vec(&resp) {
                            let _ = write_line(pipe.0, &resp_bytes);
                        }
                    }
                }
                unsafe {
                    let _ = DisconnectNamedPipe(pipe.0);
                }
            });
        }
        Ok(())
    }
}

/// Sends a single RPC request to a Windows Named Pipe with a connect timeout.
pub fn send_request(
    pipe_name: &str,
    request: &RpcRequest,
    timeout: Duration,
) -> Result<RpcResponse, SplitError> {
    let name_w = to_wide(pipe_name);
    let start = Instant::now();

    let handle = loop {
        let h = unsafe {
            CreateFileW(
                PCWSTR(name_w.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match h {
            Ok(valid) => break OwnedHandle(valid),
            Err(_) => {
                let last_err = unsafe { GetLastError() };
                if last_err == ERROR_PIPE_BUSY && start.elapsed() < timeout {
                    let remaining_ms = timeout
                        .saturating_sub(start.elapsed())
                        .as_millis()
                        .clamp(50, 2000) as u32;
                    unsafe {
                        let _ = WaitNamedPipeW(PCWSTR(name_w.as_ptr()), remaining_ms);
                    }
                    continue;
                }
                return Err(SplitError::ServiceUnavailable(
                    "无法连接到 NetSplit 后台服务，请确认服务已启动。".to_string(),
                ));
            }
        }
    };

    let payload = serde_json::to_vec(request)?;
    write_line(handle.0, &payload)?;
    let resp_bytes = read_line_bounded(handle.0)?;
    if resp_bytes.is_empty() {
        return Err(SplitError::ServiceUnavailable(
            "后台服务未返回有效响应。".to_string(),
        ));
    }
    let resp: RpcResponse = serde_json::from_slice(&resp_bytes)?;
    Ok(resp)
}
