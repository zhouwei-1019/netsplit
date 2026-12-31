pub mod protocol;
#[cfg(unix)]
pub mod transport_unix;
#[cfg(windows)]
pub mod transport_win;

pub use protocol::{RpcRequest, RpcResponse, DEFAULT_ENDPOINT, DEFAULT_PIPE_NAME, DEFAULT_SOCKET_PATH};
#[cfg(unix)]
pub use transport_unix::{send_request, UnixSocketServer};
#[cfg(windows)]
pub use transport_win::{send_request, NamedPipeServer};
