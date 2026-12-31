use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use split_core::{LegacyConfigJson, LocalConfig};
use split_ipc::{RpcRequest, RpcResponse, DEFAULT_ENDPOINT};

#[cfg(windows)]
use split_os_win::{
    append_log, get_boot_id, read_readonly_snapshot, start_network_watcher,
    WindowsSplitEngine as PlatformEngine,
};

#[cfg(target_os = "macos")]
use split_os_mac::{
    append_log, get_boot_id, read_readonly_snapshot, start_network_watcher,
    MacSplitEngine as PlatformEngine,
};

#[cfg(windows)]
const SERVICE_NAME: &str = "NetSplitService";
const SERVICE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(any(windows, target_os = "macos"))]
fn dispatch_rpc(engine: &PlatformEngine, req: RpcRequest) -> RpcResponse {
    match req {
        RpcRequest::Ping => RpcResponse::ok(serde_json::json!({
            "service": "NetSplitService",
            "version": SERVICE_VERSION,
        })),
        RpcRequest::GetSnapshot => match engine.snapshot() {
            Ok(snap) => RpcResponse::ok(snap),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::GetConfig => match engine.load_config() {
            Ok(cfg) => RpcResponse::ok(cfg),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::SaveConfig { config } => match engine.save_config(&config) {
            Ok(cfg) => RpcResponse::ok(cfg),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::PreviewPlan { config } => match engine.preview_plan(config) {
            Ok(plan) => RpcResponse::ok(plan),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::ApplySplit => match engine.apply_split() {
            Ok(snap) => RpcResponse::ok(snap),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::DisableSplit => match engine.disable_split() {
            Ok(msg) => RpcResponse::ok(serde_json::json!({ "message": msg })),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::CleanupLegacyState => match engine.cleanup_legacy() {
            Ok(msg) => RpcResponse::ok(serde_json::json!({ "message": msg })),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::RunDiagnostics {
            internal_targets,
            external_targets,
        } => match engine.run_diagnostics(internal_targets, external_targets) {
            Ok(res) => RpcResponse::ok(res),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
        RpcRequest::ExportDiagnostics => match engine.export_diagnostics() {
            Ok(bundle) => RpcResponse::ok(bundle),
            Err(e) => RpcResponse::err(e.code(), e.to_string()),
        },
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn spawn_boot_auto_apply(engine: Arc<PlatformEngine>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let Ok(cfg) = engine.load_config() else {
            return;
        };
        if !cfg.auto_apply_on_boot {
            return;
        }
        let rules = cfg.effective_exit_rules();
        if rules.is_empty() || !rules.iter().any(|r| !r.targets.is_empty()) {
            return;
        }

        let cur_boot = get_boot_id();
        if let Ok(Some(state)) = engine.load_state() {
            if split_core::boot_ids_match(&state.boot_id, &cur_boot) {
                append_log("INFO", "开机自动分流：当前启动周期已有生效记录，跳过");
                return;
            }
        }

        append_log("INFO", "开机自动分流：等待网络出口就绪后尝试应用...");
        for attempt in 1..=20 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            match engine.apply_split() {
                Ok(_) => {
                    append_log(
                        "INFO",
                        &format!("开机自动分流：第 {attempt} 次尝试成功应用分流"),
                    );
                    return;
                }
                Err(err) => {
                    append_log(
                        "WARN",
                        &format!("开机自动分流：第 {attempt}/20 次暂未就绪：{err}"),
                    );
                }
            }
            for _ in 0..6 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        append_log("ERROR", "开机自动分流：等待网卡就绪超时，请打开 NetSplit 手动确认");
    });
}

#[cfg(any(windows, target_os = "macos"))]
fn spawn_failover_watcher(engine: Arc<PlatformEngine>, stop: Arc<AtomicBool>) {
    let Some((handle, rx)) = start_network_watcher(Duration::from_millis(2000)) else {
        return;
    };
    std::thread::spawn(move || {
        let _keep_alive = handle;
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(()) => {
                    if let Ok(Some(msg)) = engine.reconcile_external_failover() {
                        append_log("INFO", &msg);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

#[cfg(any(windows, target_os = "macos"))]
fn run_check_snapshot(config_path: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let config = if let Some(path) = config_path {
        let raw = std::fs::read_to_string(&path)?;
        let cleaned = raw.trim_start_matches('\u{feff}');
        if let Ok(mut local) = serde_json::from_str::<LocalConfig>(cleaned) {
            local.migrate_in_place();
            if !local.effective_exit_rules().is_empty() {
                local
            } else {
                serde_json::from_str::<LegacyConfigJson>(cleaned)?.into_local_config(None)?
            }
        } else {
            serde_json::from_str::<LegacyConfigJson>(cleaned)?.into_local_config(None)?
        }
    } else {
        PlatformEngine::new(SERVICE_VERSION)
            .load_config()
            .unwrap_or_default()
    };

    let snapshot = read_readonly_snapshot(&config, false, None)?;
    let engine = PlatformEngine::new(SERVICE_VERSION);
    let plan_result = if !config.effective_exit_rules().is_empty() {
        Some(engine.preview_plan(Some(config.clone())))
    } else {
        None
    };

    let mut out = serde_json::json!({
        "snapshot": snapshot,
        "config": config,
    });
    if let Some(res) = plan_result {
        match res {
            Ok(plan) => out["previewPlan"] = serde_json::to_value(plan)?,
            Err(err) => out["previewError"] = serde_json::json!(err.to_string()),
        }
    }
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

#[cfg(windows)]
fn wake_pipe_accept() {
    let _ = split_ipc::send_request(
        DEFAULT_ENDPOINT,
        &RpcRequest::Ping,
        Duration::from_millis(400),
    );
}

#[cfg(windows)]
fn run_console_server() -> Result<(), Box<dyn std::error::Error>> {
    append_log("INFO", "netsplit-service 以控制台模式启动");
    println!("NetSplitService listening on {DEFAULT_ENDPOINT}");
    let stop = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(PlatformEngine::new(SERVICE_VERSION));
    spawn_boot_auto_apply(engine.clone(), stop.clone());
    spawn_failover_watcher(engine.clone(), stop.clone());
    let server = split_ipc::NamedPipeServer::default_service();
    server.run(stop, move |req| dispatch_rpc(&engine, req))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_macos_daemon() -> Result<(), Box<dyn std::error::Error>> {
    append_log("INFO", "NetSplit macOS LaunchDaemon 已启动");
    let stop = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(PlatformEngine::new(SERVICE_VERSION));
    spawn_boot_auto_apply(engine.clone(), stop.clone());
    spawn_failover_watcher(engine.clone(), stop.clone());
    let server = split_ipc::UnixSocketServer::default_service();
    server.run(stop, move |req| dispatch_rpc(&engine, req))?;
    append_log("INFO", "NetSplit macOS LaunchDaemon 已停止");
    Ok(())
}

#[cfg(windows)]
mod win_service {
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use split_ipc::NamedPipeServer;
    use split_os_win::{append_log, WindowsSplitEngine};
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::{
        dispatch_rpc, spawn_boot_auto_apply, spawn_failover_watcher, wake_pipe_accept,
        SERVICE_NAME, SERVICE_VERSION,
    };

    define_windows_service!(ffi_service_main, service_main);

    pub fn run() -> windows_service::Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
    }

    fn service_main(_args: Vec<OsString>) {
        if let Err(err) = run_service() {
            append_log("ERROR", &format!("Windows 服务运行异常：{err}"));
        }
    }

    fn run_service() -> windows_service::Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_handler = stop.clone();

        let status_handle = service_control_handler::register(
            SERVICE_NAME,
            move |control_event| match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    stop_handler.store(true, Ordering::SeqCst);
                    wake_pipe_accept();
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            },
        )?;

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        append_log("INFO", "NetSplitService 已启动");
        let engine = Arc::new(WindowsSplitEngine::new(SERVICE_VERSION));
        spawn_boot_auto_apply(engine.clone(), stop.clone());
        spawn_failover_watcher(engine.clone(), stop.clone());
        let server = NamedPipeServer::default_service();
        let res = server.run(stop, move |req| dispatch_rpc(&engine, req));
        if let Err(err) = res {
            append_log("ERROR", &format!("命名管道服务异常：{err}"));
        }

        append_log("INFO", "NetSplitService 已停止");
        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;
        Ok(())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    #[cfg(any(windows, target_os = "macos"))]
    {
        if args.iter().any(|a| a == "--disable-and-exit") {
            let engine = PlatformEngine::new(SERVICE_VERSION);
            match engine.disable_split() {
                Ok(msg) => {
                    append_log("INFO", &format!("卸载前自动回滚：{msg}"));
                    println!("{msg}");
                    std::process::exit(0);
                }
                Err(e) => {
                    append_log("ERROR", &format!("卸载前自动回滚失败：{e}"));
                    eprintln!("回滚失败：{e}");
                    std::process::exit(1);
                }
            }
        }

        if args.iter().any(|a| a == "--check-snapshot") {
            let cfg_idx = args.iter().position(|a| a == "--config");
            let cfg_path = cfg_idx.and_then(|i| args.get(i + 1)).map(PathBuf::from);
            if let Err(e) = run_check_snapshot(cfg_path) {
                eprintln!("只读检查失败：{e}");
                std::process::exit(1);
            }
            return;
        }
    }

    #[cfg(windows)]
    {
        if args.iter().any(|a| a == "--console") {
            if let Err(e) = run_console_server() {
                eprintln!("错误：{e}");
                std::process::exit(1);
            }
            return;
        }
        if let Err(e) = win_service::run() {
            append_log("ERROR", &format!("无法启动 Windows 服务调度器：{e}"));
            eprintln!("此程序为 NetSplit 后台 Windows 服务。如需命令行检查，请使用 --check-snapshot 或 --console。");
            std::process::exit(1);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Err(e) = run_macos_daemon() {
            append_log("ERROR", &format!("macOS LaunchDaemon 运行失败：{e}"));
            eprintln!("错误：{e}");
            std::process::exit(1);
        }
    }
}
