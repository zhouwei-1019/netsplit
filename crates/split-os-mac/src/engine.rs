use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use split_core::{
    boot_ids_match, compute_split_plan, detect_vpn_warnings, evaluate_staleness, read_json_file,
    validate_exit_rules, validate_state, write_json_atomic, ActiveRoute, DedicatedAdapterState,
    DiagnosticBundle, DiagnosticsResult, LocalConfig, NetworkSnapshot, ProbeResult,
    RedactedConfigSummary, SplitError, SplitPlan, SplitState, SplitStatus,
};

use crate::adapters::{list_adapters_and_routes, list_enabled_service_order};
use crate::boot_id::{get_boot_id, get_machine_name};
use crate::mutex::SplitMutexGuard;
use crate::parsers::compute_target_service_order;
use crate::routes::{add_bsd_route, apply_service_order, delete_bsd_route, route_get_interface};

pub fn data_dir() -> PathBuf {
    PathBuf::from("/Library/Application Support/NetSplit")
}

pub fn config_file_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn state_file_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn log_file_path() -> PathBuf {
    data_dir().join("daemon.log")
}

pub fn append_log(level: &str, msg: &str) {
    let dir = data_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = log_file_path();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = fs::rename(&path, dir.join("daemon.old.log"));
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let line = format!("[{}] [{}] {}\n", Utc::now().to_rfc3339(), level, msg);
        let _ = file.write_all(line.as_bytes());
    }
}

fn read_recent_logs(max_lines: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(log_file_path()) else {
        return Vec::new();
    };
    let lines: Vec<String> = raw.lines().map(ToOwned::to_owned).collect();
    if lines.len() <= max_lines {
        lines
    } else {
        lines[lines.len() - max_lines..].to_vec()
    }
}

fn parse_target_host_port(target: &str) -> Result<(String, u16), SplitError> {
    let t = target.trim();
    if t.is_empty() {
        return Err(SplitError::Validation("探测目标不能为空。".to_string()));
    }
    if let Some((host, port_s)) = t.rsplit_once(':') {
        let port: u16 = port_s
            .parse()
            .map_err(|_| SplitError::Validation(format!("非法端口：{t}")))?;
        Ok((host.to_string(), port))
    } else {
        Ok((t.to_string(), 443))
    }
}

pub struct MacSplitEngine {
    version: String,
}

impl MacSplitEngine {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
        }
    }

    pub fn load_config(&self) -> Result<LocalConfig, SplitError> {
        let path = config_file_path();
        if !path.exists() {
            return Ok(LocalConfig::default());
        }
        let mut cfg: LocalConfig = read_json_file(&path)?;
        cfg.migrate_in_place();
        Ok(cfg)
    }

    pub fn save_config(&self, config: &LocalConfig) -> Result<LocalConfig, SplitError> {
        let mut normalized = config.clone();
        normalized.migrate_in_place();
        if !normalized.exit_rules.is_empty() {
            normalized.exit_rules = validate_exit_rules(&normalized.exit_rules)?;
            normalized.networks = normalized.all_targets();
        }
        write_json_atomic(&config_file_path(), &normalized)?;
        append_log("INFO", "已保存本机配置");
        Ok(normalized)
    }

    pub fn load_state(&self) -> Result<Option<SplitState>, SplitError> {
        let path = state_file_path();
        if !path.exists() {
            return Ok(None);
        }
        let state: SplitState = read_json_file(&path)?;
        validate_state(&state, &get_machine_name())?;
        Ok(Some(state))
    }

    /// On macOS, BSD routes disappear on reboot, **but Service Order persists**.
    /// Safely restore original Service Order after reboot if unchanged by the user.
    fn restore_service_order_after_reboot(&self) {
        let path = state_file_path();
        if !path.exists() {
            return;
        }
        let Ok(state) = read_json_file::<SplitState>(&path) else {
            return;
        };
        if boot_ids_match(&state.boot_id, &get_boot_id()) {
            return;
        }
        if !state.original_service_order.is_empty() && !state.applied_service_order.is_empty() {
            if let Ok(cur_order) = list_enabled_service_order() {
                if cur_order == state.applied_service_order {
                    if let Err(e) = apply_service_order(&state.original_service_order) {
                        append_log("ERROR", &format!("重启后恢复网络服务顺序失败：{e}"));
                        return;
                    }
                    append_log("INFO", "检测到系统重启，已按快照恢复原始网络服务顺序");
                }
            }
        }
        let _ = fs::remove_file(&path);
    }

    pub fn snapshot(&self) -> Result<NetworkSnapshot, SplitError> {
        self.restore_service_order_after_reboot();
        let config = self.load_config()?;
        let (adapters, all_routes) = list_adapters_and_routes()?;
        let vpn_warnings = detect_vpn_warnings(&adapters, &all_routes);
        let boot_id = get_boot_id();

        let (active_state, status, last_change_reason) = match self.load_state() {
            Ok(Some(state)) => {
                if let Some(reason) =
                    evaluate_staleness(&state, &config, &adapters, &all_routes, &boot_id)
                {
                    (
                        Some(state),
                        SplitStatus::StaleNetworkChanged {
                            reason: reason.clone(),
                        },
                        Some(reason),
                    )
                } else {
                    (Some(state), SplitStatus::Active, None)
                }
            }
            Ok(None) => (None, SplitStatus::Inactive, None),
            Err(err) => (
                None,
                SplitStatus::Error {
                    message: err.to_string(),
                },
                Some(err.to_string()),
            ),
        };

        let target_set = config.all_targets();
        let relevant_routes: Vec<ActiveRoute> = all_routes
            .into_iter()
            .filter(|r| {
                r.destination_prefix == "0.0.0.0/0"
                    || target_set.iter().any(|n| n.trim() == r.destination_prefix)
            })
            .collect();

        Ok(NetworkSnapshot {
            status,
            daemon_connected: true,
            service_version: Some(self.version.clone()),
            boot_id,
            adapters,
            relevant_routes,
            active_state,
            legacy_state_present: false,
            vpn_warnings,
            last_change_reason,
            timestamp: Utc::now().to_rfc3339(),
        })
    }

    pub fn preview_plan(&self, override_config: Option<LocalConfig>) -> Result<SplitPlan, SplitError> {
        let mut config = match override_config {
            Some(c) => c,
            None => self.load_config()?,
        };
        config.migrate_in_place();
        let (adapters, routes) = list_adapters_and_routes()?;
        compute_split_plan(&config, &adapters, &routes)
    }

    pub fn apply_split(&self) -> Result<NetworkSnapshot, SplitError> {
        let _guard = SplitMutexGuard::acquire()?;
        self.restore_service_order_after_reboot();
        if state_file_path().exists() {
            self.disable_split_locked()?;
        }

        let config = self.load_config()?;
        let original_order = list_enabled_service_order()?;
        let (adapters, routes) = list_adapters_and_routes()?;
        let plan = compute_split_plan(&config, &adapters, &routes)?;

        let dedicated_names: Vec<String> = plan
            .dedicated
            .iter()
            .map(|d| d.adapter.name.clone())
            .collect();
        let mut unselected_wired = Vec::new();
        let mut unselected_wifi = Vec::new();
        for ext in std::iter::once(&plan.external).chain(plan.backup_externals.iter()) {
            if ext.is_wifi {
                unselected_wifi.push(ext.alias.clone());
            } else {
                unselected_wired.push(ext.alias.clone());
            }
        }
        let target_order = compute_target_service_order(
            &original_order,
            &unselected_wired,
            &unselected_wifi,
            &dedicated_names,
        );

        let dedicated_states: Vec<DedicatedAdapterState> = plan
            .dedicated
            .iter()
            .map(|dp| DedicatedAdapterState {
                interface_index: dp.adapter.interface_index,
                interface_guid: dp.adapter.interface_guid.clone(),
                interface_luid: dp.adapter.interface_luid,
                interface_alias: dp.adapter.name.clone(),
                gateway: dp.gateway.clone(),
                original_metric: dp.adapter.interface_metric,
                original_automatic_metric: true,
                applied_metric: dp.target_metric,
                metric_changed: false,
            })
            .collect();

        let backup_names: Vec<String> = plan
            .backup_externals
            .iter()
            .map(|b| b.alias.clone())
            .collect();

        let mut state = SplitState {
            version: 2,
            machine: get_machine_name(),
            boot_id: get_boot_id(),
            dedicated_adapters: dedicated_states,
            interface_index: 0,
            interface_guid: String::new(),
            interface_luid: 0,
            interface_alias: String::new(),
            gateway: String::new(),
            original_metric: 0,
            original_automatic_metric: true,
            applied_metric: 0,
            metric_changed: false,
            external_alias: plan.external.alias.clone(),
            external_interface_index: plan.external.interface_index,
            external_is_wifi: plan.external.is_wifi,
            backup_externals: backup_names,
            routes: Vec::new(),
            wifi_metrics: Vec::new(),
            original_service_order: original_order.clone(),
            applied_service_order: target_order.clone(),
            applied_at: Utc::now().to_rfc3339(),
        };

        write_json_atomic(&state_file_path(), &state)?;

        let tx_result: Result<(), SplitError> = (|| {
            if target_order != original_order {
                apply_service_order(&target_order)?;
            }
            for route in &plan.routes_to_add {
                state.routes.push(route.clone());
                write_json_atomic(&state_file_path(), &state)?;
                add_bsd_route(&route.destination_prefix, &route.next_hop)?;
            }
            Ok(())
        })();

        if let Err(orig_err) = tx_result {
            append_log("ERROR", &format!("应用分流失败，开始自动回滚：{orig_err}"));
            let _ = self.disable_split_locked();
            return Err(orig_err);
        }

        append_log(
            "INFO",
            &format!(
                "分流已开启：指定出口 [{}]，其余默认出口 {}，新增 {} 条临时路由",
                dedicated_names.join(", "),
                plan.external.alias,
                plan.routes_to_add.len()
            ),
        );
        self.snapshot()
    }

    pub fn disable_split(&self) -> Result<String, SplitError> {
        let _guard = SplitMutexGuard::acquire()?;
        self.disable_split_locked()
    }

    fn disable_split_locked(&self) -> Result<String, SplitError> {
        let path = state_file_path();
        if !path.exists() {
            return Ok("当前没有本工具的分流记录。".to_string());
        }
        let state: SplitState = read_json_file(&path)?;
        validate_state(&state, &get_machine_name())?;

        let same_boot = boot_ids_match(&state.boot_id, &get_boot_id());
        if same_boot {
            for route in &state.routes {
                delete_bsd_route(&route.destination_prefix, &route.next_hop)?;
            }
        }

        if !state.original_service_order.is_empty() && !state.applied_service_order.is_empty() {
            let cur_order = list_enabled_service_order()?;
            if cur_order == state.applied_service_order {
                apply_service_order(&state.original_service_order)?;
            } else if cur_order != state.original_service_order {
                return Err(SplitError::ExternalModified(
                    "macOS 网络服务顺序已被其他程序更改，未覆盖；状态文件已保留以便检查。".to_string(),
                ));
            }
        }

        fs::remove_file(&path)?;
        append_log("INFO", "已关闭分流并恢复网络服务顺序");
        Ok(if same_boot {
            "已关闭分流，清理本工具添加的临时路由并恢复网络服务顺序。".to_string()
        } else {
            "电脑已重启，临时路由已失效，已恢复网络服务顺序并清理状态。".to_string()
        })
    }

    pub fn reconcile_external_failover(&self) -> Result<Option<String>, SplitError> {
        let _guard = SplitMutexGuard::acquire()?;
        let path = state_file_path();
        if !path.exists() {
            return Ok(None);
        }
        let mut state: SplitState = read_json_file(&path)?;
        validate_state(&state, &get_machine_name())?;
        if !boot_ids_match(&state.boot_id, &get_boot_id()) {
            return Ok(None);
        }

        let (adapters, routes) = list_adapters_and_routes()?;
        let dedicated = state.effective_dedicated_adapters();
        let dedicated_indices: HashSet<u32> = dedicated.iter().map(|d| d.interface_index).collect();
        let dedicated_names: Vec<String> =
            dedicated.iter().map(|d| d.interface_alias.clone()).collect();

        let mut wired = Vec::new();
        let mut wifi = Vec::new();
        for route in &routes {
            if route.destination_prefix != "0.0.0.0/0"
                || dedicated_indices.contains(&route.interface_index)
            {
                continue;
            }
            if let Some(a) = adapters.iter().find(|a| {
                a.interface_index == route.interface_index
                    && a.status_up
                    && a.hardware_interface
                    && !a.is_virtual
                    && a.connected
            }) {
                let score = route.route_metric.saturating_add(a.interface_metric);
                if a.is_wifi {
                    wifi.push((a, score));
                } else {
                    wired.push((a, score));
                }
            }
        }
        wired.sort_by_key(|x| x.1);
        wifi.sort_by_key(|x| x.1);

        if wired.is_empty() && wifi.is_empty() {
            return Ok(None);
        }

        let mut ordered = Vec::new();
        ordered.extend(wired.iter().copied());
        ordered.extend(wifi.iter().copied());
        let new_primary = ordered[0].0;
        let new_backups: Vec<String> = ordered[1..].iter().map(|x| x.0.name.clone()).collect();

        if new_primary.interface_index == state.external_interface_index
            && new_backups == state.backup_externals
        {
            return Ok(None);
        }

        let wired_names: Vec<String> = wired.iter().map(|x| x.0.name.clone()).collect();
        let wifi_names: Vec<String> = wifi.iter().map(|x| x.0.name.clone()).collect();
        let cur_order = list_enabled_service_order()?;
        let new_order =
            compute_target_service_order(&cur_order, &wired_names, &wifi_names, &dedicated_names);
        if new_order != cur_order {
            apply_service_order(&new_order)?;
            state.applied_service_order = new_order;
        }

        let old_alias = state.external_alias.clone();
        state.external_alias = new_primary.name.clone();
        state.external_interface_index = new_primary.interface_index;
        state.external_is_wifi = new_primary.is_wifi;
        state.backup_externals = new_backups;
        write_json_atomic(&path, &state)?;

        let msg = format!("其余流量出口已自动切换：{} → {}", old_alias, new_primary.name);
        append_log("INFO", &msg);
        Ok(Some(msg))
    }

    pub fn cleanup_legacy(&self) -> Result<String, SplitError> {
        Ok("macOS 无需清理旧版 Windows 脚本记录。".to_string())
    }

    pub fn run_diagnostics(
        &self,
        internal_targets: Vec<String>,
        external_targets: Vec<String>,
    ) -> Result<DiagnosticsResult, SplitError> {
        let (adapters, _) = list_adapters_and_routes()?;
        let mut results = Vec::new();
        let mut hints = Vec::new();

        let probe_one = |target: &str, category: &str| -> ProbeResult {
            let (host, port) = match parse_target_host_port(target) {
                Ok(p) => p,
                Err(e) => {
                    return ProbeResult {
                        target: target.to_string(),
                        category: category.to_string(),
                        resolved_ip: None,
                        best_interface_index: None,
                        best_interface_alias: None,
                        reachable: false,
                        latency_ms: None,
                        error: Some(e.to_string()),
                    }
                }
            };

            let resolved: Option<Ipv4Addr> = host.parse::<Ipv4Addr>().ok().or_else(|| {
                format!("{host}:{port}")
                    .to_socket_addrs()
                    .ok()
                    .and_then(|iter| {
                        iter.filter_map(|sa| match sa.ip() {
                            IpAddr::V4(v4) => Some(v4),
                            IpAddr::V6(_) => None,
                        })
                        .next()
                    })
            });

            let Some(ipv4) = resolved else {
                return ProbeResult {
                    target: target.to_string(),
                    category: category.to_string(),
                    resolved_ip: None,
                    best_interface_index: None,
                    best_interface_alias: None,
                    reachable: false,
                    latency_ms: None,
                    error: Some("无法解析为 IPv4 地址（若为私有域名，请另行配置对应网络的 DNS）".to_string()),
                };
            };

            let bsd = route_get_interface(&ipv4.to_string());
            let best_alias = bsd.as_deref().map(|dev| {
                adapters
                    .iter()
                    .find(|a| a.description.ends_with(&format!("({dev})")) || a.name == dev)
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| dev.to_string())
            });

            let sock = SocketAddr::new(IpAddr::V4(ipv4), port);
            let start = Instant::now();
            match TcpStream::connect_timeout(&sock, Duration::from_secs(2)) {
                Ok(_) => ProbeResult {
                    target: target.to_string(),
                    category: category.to_string(),
                    resolved_ip: Some(ipv4.to_string()),
                    best_interface_index: None,
                    best_interface_alias: best_alias,
                    reachable: true,
                    latency_ms: Some(start.elapsed().as_millis() as u64),
                    error: None,
                },
                Err(e) => ProbeResult {
                    target: target.to_string(),
                    category: category.to_string(),
                    resolved_ip: Some(ipv4.to_string()),
                    best_interface_index: None,
                    best_interface_alias: best_alias,
                    reachable: false,
                    latency_ms: None,
                    error: Some(format!("TCP 连接失败：{e}")),
                },
            }
        };

        for t in &internal_targets {
            if !t.trim().is_empty() {
                results.push(probe_one(t, "target"));
            }
        }
        for t in &external_targets {
            if !t.trim().is_empty() {
                results.push(probe_one(t, "default"));
            }
        }

        if let Ok((_, all_routes)) = list_adapters_and_routes() {
            for w in detect_vpn_warnings(&adapters, &all_routes) {
                hints.push(w.message);
            }
        }

        Ok(DiagnosticsResult {
            timestamp: Utc::now().to_rfc3339(),
            results,
            hints,
        })
    }

    pub fn export_diagnostics(&self) -> Result<DiagnosticBundle, SplitError> {
        let cfg = self.load_config()?;
        let snapshot = self.snapshot()?;
        Ok(DiagnosticBundle {
            generated_at: Utc::now().to_rfc3339(),
            app_version: self.version.clone(),
            os_info: format!("macOS ({})", std::env::consts::ARCH),
            boot_id: get_boot_id(),
            snapshot,
            config_summary: RedactedConfigSummary::from(&cfg),
            recent_logs: read_recent_logs(200),
        })
    }
}
