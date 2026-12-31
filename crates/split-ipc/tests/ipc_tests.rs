use split_ipc::{RpcRequest, RpcResponse};

#[test]
fn test_rpc_serialization_roundtrip() {
    let req = RpcRequest::RunDiagnostics {
        internal_targets: vec!["172.16.0.1:443".to_string()],
        external_targets: vec!["223.5.5.5:53".to_string()],
    };
    let json = serde_json::to_string(&req).unwrap();
    let decoded: RpcRequest = serde_json::from_str(&json).unwrap();
    match decoded {
        RpcRequest::RunDiagnostics {
            internal_targets,
            external_targets,
        } => {
            assert_eq!(internal_targets, vec!["172.16.0.1:443"]);
            assert_eq!(external_targets, vec!["223.5.5.5:53"]);
        }
        _ => panic!("unexpected variant"),
    }

    let ok_resp = RpcResponse::ok(serde_json::json!({ "pong": true }));
    let val: serde_json::Value = ok_resp.into_result().unwrap();
    assert_eq!(val["pong"], true);
}

#[cfg(windows)]
#[test]
fn test_named_pipe_loopback() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    let pipe_name = format!(r"\\.\pipe\NetSplitTest_{}", std::process::id());
    let server_pipe = pipe_name.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();

    let handle = std::thread::spawn(move || {
        let server = split_ipc::NamedPipeServer::new(server_pipe);
        let _ = server.run(stop_srv, |req| match req {
            RpcRequest::Ping => RpcResponse::ok(serde_json::json!({ "ok": true })),
            _ => RpcResponse::err("UNSUPPORTED", "not handled"),
        });
    });

    std::thread::sleep(Duration::from_millis(120));

    let resp = split_ipc::send_request(&pipe_name, &RpcRequest::Ping, Duration::from_secs(2))
        .expect("pipe ping should succeed");
    let data: serde_json::Value = resp.into_result().unwrap();
    assert_eq!(data["ok"], true);

    // Unblock server accept loop and shut down cleanly.
    stop.store(true, Ordering::Relaxed);
    let _ = split_ipc::send_request(&pipe_name, &RpcRequest::Ping, Duration::from_millis(500));
    let _ = handle.join();
}

#[cfg(unix)]
#[test]
fn test_unix_socket_loopback() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    let sock_path = format!("/tmp/netsplit_test_{}.sock", std::process::id());
    let server_path = sock_path.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();

    let handle = std::thread::spawn(move || {
        let server = split_ipc::UnixSocketServer::new(server_path);
        let _ = server.run(stop_srv, |req| match req {
            RpcRequest::Ping => RpcResponse::ok(serde_json::json!({ "ok": true })),
            _ => RpcResponse::err("UNSUPPORTED", "not handled"),
        });
    });

    std::thread::sleep(Duration::from_millis(120));

    let resp = split_ipc::send_request(&sock_path, &RpcRequest::Ping, Duration::from_secs(2))
        .expect("unix socket ping should succeed");
    let data: serde_json::Value = resp.into_result().unwrap();
    assert_eq!(data["ok"], true);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}
