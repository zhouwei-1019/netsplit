use std::time::Duration;

use serde::de::DeserializeOwned;
use split_core::{
    compute_split_plan, DiagnosticBundle, DiagnosticsResult, LocalConfig, NetworkSnapshot,
    SplitError, SplitPlan,
};
use split_ipc::{send_request, RpcRequest, DEFAULT_ENDPOINT};

#[cfg(windows)]
use split_os_win as platform;
#[cfg(target_os = "macos")]
use split_os_mac as platform;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub fn call_daemon<T: DeserializeOwned>(request: &RpcRequest) -> Result<T, SplitError> {
    let resp = send_request(DEFAULT_ENDPOINT, request, CONNECT_TIMEOUT)?;
    resp.into_result()
}

pub fn get_snapshot_with_fallback(cached_config: &LocalConfig) -> NetworkSnapshot {
    if let Ok(snap) = call_daemon::<NetworkSnapshot>(&RpcRequest::GetSnapshot) {
        return snap;
    }
    platform::read_readonly_snapshot(cached_config, false, None).unwrap_or_else(|err| {
        NetworkSnapshot {
            status: split_core::SplitStatus::Error {
                message: err.to_string(),
            },
            daemon_connected: false,
            service_version: None,
            boot_id: platform::get_boot_id(),
            adapters: Vec::new(),
            relevant_routes: Vec::new(),
            active_state: None,
            legacy_state_present: false,
            vpn_warnings: Vec::new(),
            last_change_reason: None,
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    })
}

pub fn get_config_with_fallback() -> LocalConfig {
    if let Ok(cfg) = call_daemon::<LocalConfig>(&RpcRequest::GetConfig) {
        return cfg;
    }
    #[cfg(windows)]
    let engine = platform::WindowsSplitEngine::new(env!("CARGO_PKG_VERSION"));
    #[cfg(target_os = "macos")]
    let engine = platform::MacSplitEngine::new(env!("CARGO_PKG_VERSION"));
    engine.load_config().unwrap_or_default()
}

pub fn preview_plan_with_fallback(
    override_config: Option<LocalConfig>,
    cached_config: &LocalConfig,
) -> Result<SplitPlan, SplitError> {
    if let Ok(plan) = call_daemon::<SplitPlan>(&RpcRequest::PreviewPlan {
        config: override_config.clone(),
    }) {
        return Ok(plan);
    }
    let mut cfg = override_config.as_ref().unwrap_or(cached_config).clone();
    cfg.migrate_in_place();
    #[cfg(windows)]
    let (adapters, routes) = {
        let a = platform::list_adapters()?;
        let r = platform::list_active_ipv4_routes(&a)?;
        (a, r)
    };
    #[cfg(target_os = "macos")]
    let (adapters, routes) = platform::list_adapters_and_routes()?;
    compute_split_plan(&cfg, &adapters, &routes)
}

pub fn run_diagnostics_with_fallback(
    internal_targets: Vec<String>,
    external_targets: Vec<String>,
) -> Result<DiagnosticsResult, SplitError> {
    if let Ok(res) = call_daemon::<DiagnosticsResult>(&RpcRequest::RunDiagnostics {
        internal_targets: internal_targets.clone(),
        external_targets: external_targets.clone(),
    }) {
        return Ok(res);
    }
    #[cfg(windows)]
    let engine = platform::WindowsSplitEngine::new(env!("CARGO_PKG_VERSION"));
    #[cfg(target_os = "macos")]
    let engine = platform::MacSplitEngine::new(env!("CARGO_PKG_VERSION"));
    engine.run_diagnostics(internal_targets, external_targets)
}

pub fn export_diagnostics_with_fallback() -> Result<DiagnosticBundle, SplitError> {
    if let Ok(bundle) = call_daemon::<DiagnosticBundle>(&RpcRequest::ExportDiagnostics) {
        return Ok(bundle);
    }
    #[cfg(windows)]
    let engine = platform::WindowsSplitEngine::new(env!("CARGO_PKG_VERSION"));
    #[cfg(target_os = "macos")]
    let engine = platform::MacSplitEngine::new(env!("CARGO_PKG_VERSION"));
    engine.export_diagnostics()
}
