use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use split_core::SplitError;

use crate::protocol::{RpcRequest, RpcResponse, DEFAULT_SOCKET_PATH, MAX_FRAME_BYTES};

fn read_line_bounded(stream: &UnixStream) -> Result<Vec<u8>, SplitError> {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(4096);
    let bytes_read = reader
        .read_until(b'\n', &mut buf)
        .map_err(|e| SplitError::Io(format!("读取本地 Socket 失败：{e}")))?;
    if bytes_read > MAX_FRAME_BYTES {
        return Err(SplitError::Validation("RPC 请求超过最大长度限制。".to_string()));
    }
    if let Some(&b'\n') = buf.last() {
        buf.pop();
    }
    if let Some(&b'\r') = buf.last() {
        buf.pop();
    }
    Ok(buf)
}

fn write_line(stream: &mut UnixStream, payload: &[u8]) -> Result<(), SplitError> {
    stream
        .write_all(payload)
        .and_then(|_| stream.write_all(b"\n"))
        .and_then(|_| stream.flush())
        .map_err(|e| SplitError::Io(format!("写入本地 Socket 失败：{e}")))
}

pub struct UnixSocketServer {
    socket_path: PathBuf,
}

impl UnixSocketServer {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: path.into(),
        }
    }

    pub fn default_service() -> Self {
        Self::new(DEFAULT_SOCKET_PATH)
    }

    pub fn run<F>(&self, stop_flag: Arc<AtomicBool>, handler: F) -> Result<(), SplitError>
    where
        F: Fn(RpcRequest) -> RpcResponse + Send + Sync + 'static,
    {
        if let Some(parent) = self.socket_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if self.socket_path.exists() {
            let _ = fs::remove_file(&self.socket_path);
        }

        let listener = UnixListener::bind(&self.socket_path)
            .map_err(|e| SplitError::Os(format!("绑定 Unix Socket 失败：{e}")))?;

        // Allow unprivileged desktop UI to connect to the root LaunchDaemon.
        // Security boundary: local-only Unix socket + strict allowlisted RPC enum.
        fs::set_permissions(&self.socket_path, fs::Permissions::from_mode(0o666))
            .map_err(|e| SplitError::Os(format!("设置 Socket 权限失败：{e}")))?;

        listener
            .set_nonblocking(true)
            .map_err(|e| SplitError::Os(format!("设置非阻塞 Socket 失败：{e}")))?;

        let handler = Arc::new(handler);
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                    let h = handler.clone();
                    std::thread::spawn(move || {
                        if let Ok(req_bytes) = read_line_bounded(&stream) {
                            if !req_bytes.is_empty() {
                                let resp = match serde_json::from_slice::<RpcRequest>(&req_bytes) {
                                    Ok(req) => h(req),
                                    Err(e) => RpcResponse::err(
                                        "INVALID_REQUEST",
                                        format!("非法 RPC 请求：{e}"),
                                    ),
                                };
                                if let Ok(resp_bytes) = serde_json::to_vec(&resp) {
                                    let _ = write_line(&mut stream, &resp_bytes);
                                }
                            }
                        }
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }

        let _ = fs::remove_file(&self.socket_path);
        Ok(())
    }
}

pub fn send_request(
    socket_path: impl AsRef<Path>,
    request: &RpcRequest,
    timeout: Duration,
) -> Result<RpcResponse, SplitError> {
    let mut stream = UnixStream::connect(socket_path.as_ref()).map_err(|_| {
        SplitError::ServiceUnavailable("无法连接到 NetSplit 后台服务，请确认服务已启动。".to_string())
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let payload = serde_json::to_vec(request)?;
    write_line(&mut stream, &payload)?;
    let resp_bytes = read_line_bounded(&stream)?;
    if resp_bytes.is_empty() {
        return Err(SplitError::ServiceUnavailable(
            "后台服务未返回有效响应。".to_string(),
        ));
    }
    let resp: RpcResponse = serde_json::from_slice(&resp_bytes)?;
    Ok(resp)
}
