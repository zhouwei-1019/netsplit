use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use split_core::{
    boot_ids_match, compute_split_plan, detect_vpn_warnings, evaluate_staleness, normalize_guid,
    read_json_file, validate_exit_rules, validate_state, write_json_atomic, ActiveRoute,
    DedicatedAdapterState, DiagnosticBundle, DiagnosticsResult, LocalConfig, NetworkSnapshot,
    ProbeResult, RedactedConfigSummary, SplitError, SplitPlan, SplitState, SplitStatus,
    WifiMetricRecord,
};
use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::GetBestInterface;

use crate::adapters::list_adapters;
use crate::boot_id::{get_boot_id, get_machine_name};
use crate::legacy::{cleanup_legacy_state, legacy_state_exists};
use crate::metrics::{get_ipv4_interface_metric, set_ipv4_interface_metric};
use crate::mutex::SplitMutexGuard;
use crate::routes::{
    add_active_ipv4_route, delete_active_ipv4_route_checked, list_active_ipv4_routes,
};

const WIFI_MAX_METRIC: u32 = 4900;
const DEDICATED_MIN_METRIC: u32 = 5000;
const MAX_METRIC: u32 = 9999;

pub fn data_dir() -> PathBuf {
    let program_data =
        std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
    PathBuf::from(program_data).join("NetSplit")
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
            let old = dir.join("daemon.old.log");
            let _ = fs::rename(&path, old);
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

fn best_interface_for_ipv4(ip: Ipv4Addr) -> Option<u32> {
    let dest_addr = u32::from_ne_bytes(ip.octets());
    let mut best_if_index = 0u32;
    let ret = unsafe { GetBestInterface(dest_addr, &mut best_if_index) };
    if ret == NO_ERROR.0 {
        Some(best_if_index)
    } else {
        None
    }
}

pub struct WindowsSplitEngine {
    version: String,
}

impl WindowsSplitEngine {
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

    pub fn snapshot(&self) -> Result<NetworkSnapshot, SplitError> {
        let config = self.load_config()?;
        let adapters = list_adapters()?;
        let all_routes = list_active_ipv4_routes(&adapters)?;
        let vpn_warnings = detect_vpn_warnings(&adapters, &all_routes);
        let legacy_state_present = legacy_state_exists();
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
            Ok(None) => {
                if legacy_state_present {
                    (None, SplitStatus::LegacyDetected, None)
                } else {
                    (None, SplitStatus::Inactive, None)
                }
            }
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
            legacy_state_present,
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
        let adapters = list_adapters()?;
        let routes = list_active_ipv4_routes(&adapters)?;
        compute_split_plan(&config, &adapters, &routes)
    }

    /// Transaction-safe multi-adapter split apply with write-ahead `state.json` and rollback.
    pub fn apply_split(&self) -> Result<NetworkSnapshot, SplitError> {
        let _guard = SplitMutexGuard::acquire()?;
        append_log("INFO", "开始执行开启/重新应用分流（多出口模式）");

        if legacy_state_exists() {
            append_log("INFO", "检测到旧版分流脚本状态，先执行安全清理");
            cleanup_legacy_state()?;
        }

        if state_file_path().exists() {
            append_log("INFO", "检测到已有分流状态，先回滚再重算");
            self.disable_split_locked()?;
        }

        let config = self.load_config()?;
        let adapters = list_adapters()?;
        let routes = list_active_ipv4_routes(&adapters)?;
        let plan = compute_split_plan(&config, &adapters, &routes)?;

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
                original_automatic_metric: dp.adapter.automatic_metric,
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
            original_service_order: Vec::new(),
            applied_service_order: Vec::new(),
            applied_at: Utc::now().to_rfc3339(),
        };

        // Write initial state before mutating anything.
        write_json_atomic(&state_file_path(), &state)?;

        let tx_result: Result<(), SplitError> = (|| {
            // 1. Move all selected dedicated adapters to Tier 3 (>= 5000).
            for i in 0..state.dedicated_adapters.len() {
                let luid = state.dedicated_adapters[i].interface_luid;
                let target_metric = state.dedicated_adapters[i].applied_metric;
                state.dedicated_adapters[i].metric_changed = true;
                write_json_atomic(&state_file_path(), &state)?;
                set_ipv4_interface_metric(luid, false, target_metric)?;
            }

            // 2. Keep unselected Wi-Fi below unselected wired (Tier 2 <= 4900).
            for wifi_rec in &plan.wifi_metrics {
                state.wifi_metrics.push(wifi_rec.clone());
                write_json_atomic(&state_file_path(), &state)?;
                set_ipv4_interface_metric(
                    wifi_rec.interface_luid,
                    false,
                    wifi_rec.applied_metric,
                )?;
            }

            // 3. Add all dedicated IPv4 routes (ActiveStore, metric = 1).
            for route in &plan.routes_to_add {
                state.routes.push(route.clone());
                write_json_atomic(&state_file_path(), &state)?;
                add_active_ipv4_route(
                    route.interface_luid,
                    &route.destination_prefix,
                    &route.next_hop,
                    route.route_metric,
                )?;
            }
            Ok(())
        })();

        if let Err(orig_err) = tx_result {
            append_log("ERROR", &format!("应用分流失败，开始自动回滚：{orig_err}"));
            if let Err(rb_err) = self.disable_split_locked() {
                append_log("ERROR", &format!("自动回滚未完全成功：{rb_err}"));
            }
            return Err(orig_err);
        }

        // Persist resolved GUIDs back into exit_rules if any rule used alias matching.
        let mut updated_cfg = config;
        let mut dirty = false;
        for rule in &mut updated_cfg.exit_rules {
            if rule.normalized_guid().is_none() {
                if let Some(dp) = plan
                    .dedicated
                    .iter()
                    .find(|d| d.adapter.name == rule.interface_alias)
                {
                    rule.interface_guid = Some(dp.adapter.interface_guid.clone());
                    dirty = true;
                }
            }
        }
        if dirty {
            updated_cfg.migrate_in_place();
            let _ = write_json_atomic(&config_file_path(), &updated_cfg);
        }

        let summary: Vec<String> = plan
            .dedicated
            .iter()
            .map(|d| format!("{} ({})", d.adapter.name, d.gateway))
            .collect();
        append_log(
            "INFO",
            &format!(
                "分流已开启：指定出口 [{}]，其余默认出口 {}，新增 {} 条路由",
                summary.join(", "),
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

        let current_boot = get_boot_id();
        if !boot_ids_match(&state.boot_id, &current_boot) {
            fs::remove_file(&path)?;
            append_log("INFO", "电脑已重启，清理旧临时分流记录");
            return Ok("电脑已重启，旧临时分流已失效，记录已清理。".to_string());
        }

        let adapters = list_adapters()?;

        for route in &state.routes {
            delete_active_ipv4_route_checked(
                route.interface_index,
                &route.destination_prefix,
                &route.next_hop,
                route.route_metric,
            )?;
        }

        for da in state.effective_dedicated_adapters() {
            if !da.metric_changed {
                continue;
            }
            let target_guid = normalize_guid(&da.interface_guid);
            let adapter = adapters
                .iter()
                .find(|a| {
                    normalize_guid(&a.interface_guid) == target_guid
                        && a.interface_index == da.interface_index
                })
                .ok_or_else(|| {
                    SplitError::State(format!(
                        "原选定网卡「{}」不可用或编号已改变。请重新插入原网卡后关闭分流；状态记录已保留。",
                        da.interface_alias
                    ))
                })?;

            let cur = get_ipv4_interface_metric(adapter.interface_luid)?;
            if !cur.automatic_metric && cur.metric == da.applied_metric {
                set_ipv4_interface_metric(
                    adapter.interface_luid,
                    da.original_automatic_metric,
                    da.original_metric,
                )?;
            } else if cur.automatic_metric != da.original_automatic_metric
                || (!da.original_automatic_metric && cur.metric != da.original_metric)
            {
                return Err(SplitError::ExternalModified(format!(
                    "网卡「{}」优先级已被其他程序更改，未覆盖；状态文件保留以便检查。",
                    da.interface_alias
                )));
            }
        }

        for rec in &state.wifi_metrics {
            let rec_guid = normalize_guid(&rec.interface_guid);
            let wifi = adapters
                .iter()
                .find(|a| {
                    normalize_guid(&a.interface_guid) == rec_guid
                        && a.interface_index == rec.interface_index
                })
                .ok_or_else(|| {
                    SplitError::State("原 Wi-Fi 网卡不可用，恢复记录已保留。".to_string())
                })?;
            let cur = get_ipv4_interface_metric(wifi.interface_luid)?;
            if !cur.automatic_metric && cur.metric == rec.applied_metric {
                set_ipv4_interface_metric(
                    wifi.interface_luid,
                    rec.original_automatic_metric,
                    rec.original_metric,
                )?;
            } else if cur.automatic_metric != rec.original_automatic_metric
                || (!rec.original_automatic_metric && cur.metric != rec.original_metric)
            {
                return Err(SplitError::ExternalModified(
                    "Wi-Fi 网卡优先级已被其他程序更改，恢复记录已保留。".to_string(),
                ));
            }
        }

        fs::remove_file(&path)?;
        append_log("INFO", "已关闭分流并恢复所有网卡优先级");
        Ok("已关闭分流，只清理本工具添加的路由，并恢复网卡优先级。".to_string())
    }

    /// Automatically reconciles the unselected default exit pool when wired NIC is unplugged
    /// (fails over to Wi-Fi) or plugged back in (promotes wired back above Wi-Fi).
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

        let adapters = list_adapters()?;
        let routes = list_active_ipv4_routes(&adapters)?;
        let dedicated = state.effective_dedicated_adapters();
        let dedicated_indices: HashSet<u32> = dedicated.iter().map(|d| d.interface_index).collect();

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
                    wifi.push((a, route.route_metric, score));
                } else {
                    wired.push((a, route.route_metric, score));
                }
            }
        }
        wired.sort_by_key(|x| x.2);
        wifi.sort_by_key(|x| x.2);

        if wired.is_empty() && wifi.is_empty() {
            return Ok(None);
        }

        let mut ordered = Vec::new();
        ordered.extend(wired.iter().copied());
        ordered.extend(wifi.iter().copied());

        let new_primary = ordered[0];
        let new_backups: Vec<String> = ordered[1..].iter().map(|x| x.0.name.clone()).collect();

        let primary_changed = new_primary.0.interface_index != state.external_interface_index;
        let backups_changed = new_backups != state.backup_externals;

        if !primary_changed && !backups_changed && !(wired.is_empty() && !state.wifi_metrics.is_empty()) {
            return Ok(None);
        }

        // Case A: All unselected wired disconnected -> restore Wi-Fi metric so Wi-Fi runs cleanly.
        if wired.is_empty() && !state.wifi_metrics.is_empty() {
            let mut remaining = Vec::new();
            for rec in &state.wifi_metrics {
                if let Some(w_ad) = adapters.iter().find(|a| {
                    normalize_guid(&a.interface_guid) == normalize_guid(&rec.interface_guid)
                        && a.interface_index == rec.interface_index
                }) {
                    if let Ok(cur) = get_ipv4_interface_metric(w_ad.interface_luid) {
                        if !cur.automatic_metric && cur.metric == rec.applied_metric {
                            let _ = set_ipv4_interface_metric(
                                w_ad.interface_luid,
                                rec.original_automatic_metric,
                                rec.original_metric,
                            );
                            continue;
                        }
                    }
                }
                remaining.push(rec.clone());
            }
            state.wifi_metrics = remaining;
        }

        // Case B: Unselected wired is present -> ensure unselected Wi-Fi stays below wired (<= 4900).
        let mut max_unselected_score = new_primary.2;
        for c in &wired {
            max_unselected_score = max_unselected_score.max(c.2);
        }
        if !wired.is_empty() {
            let highest_wired = wired.iter().map(|c| c.2).max().unwrap_or(new_primary.2);
            for (w_ad, w_route_metric, _) in &wifi {
                let desired = highest_wired
                    .saturating_add(10)
                    .saturating_sub(*w_route_metric);
                let target = w_ad.interface_metric.max(desired).min(WIFI_MAX_METRIC);
                max_unselected_score =
                    max_unselected_score.max(target.saturating_add(*w_route_metric));

                let already_tracked = state
                    .wifi_metrics
                    .iter()
                    .any(|r| r.interface_index == w_ad.interface_index);
                if target != w_ad.interface_metric && !already_tracked {
                    let rec = WifiMetricRecord {
                        interface_index: w_ad.interface_index,
                        interface_guid: w_ad.interface_guid.clone(),
                        interface_luid: w_ad.interface_luid,
                        interface_alias: w_ad.name.clone(),
                        original_metric: w_ad.interface_metric,
                        original_automatic_metric: w_ad.automatic_metric,
                        applied_metric: target,
                    };
                    state.wifi_metrics.push(rec);
                    write_json_atomic(&path, &state)?;
                    let _ = set_ipv4_interface_metric(w_ad.interface_luid, false, target);
                }
            }
        }

        // Ensure all dedicated adapters stay strictly above unselected pool (>= 5000).
        let needed_ded_metric = DEDICATED_MIN_METRIC
            .max(max_unselected_score.saturating_add(100))
            .min(MAX_METRIC);
        for da in &mut state.dedicated_adapters {
            if da.applied_metric < needed_ded_metric {
                da.applied_metric = needed_ded_metric;
                da.metric_changed = true;
                let _ = set_ipv4_interface_metric(da.interface_luid, false, needed_ded_metric);
            }
        }

        let old_alias = state.external_alias.clone();
        state.external_alias = new_primary.0.name.clone();
        state.external_interface_index = new_primary.0.interface_index;
        state.external_is_wifi = new_primary.0.is_wifi;
        state.backup_externals = new_backups;
        write_json_atomic(&path, &state)?;

        let msg = format!(
            "其余流量出口已自动切换：{} → {}",
            old_alias, new_primary.0.name
        );
        append_log("INFO", &msg);
        Ok(Some(msg))
    }

    pub fn cleanup_legacy(&self) -> Result<String, SplitError> {
        let _guard = SplitMutexGuard::acquire()?;
        let msg = cleanup_legacy_state()?;
        append_log("INFO", &msg);
        Ok(msg)
    }

    pub fn run_diagnostics(
        &self,
        internal_targets: Vec<String>,
        external_targets: Vec<String>,
    ) -> Result<DiagnosticsResult, SplitError> {
        let adapters = list_adapters()?;
        let mut results = Vec::new();
        let mut hints = Vec::new();

        let probe_one = |target: &str, category: &str| -> ProbeResult {
            let (host, port) = match parse_target_host_port(target) {
                Ok(pair) => pair,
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

            let resolved: Option<Ipv4Addr> = host
                .parse::<Ipv4Addr>()
                .ok()
                .or_else(|| {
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

            let best_idx = best_interface_for_ipv4(ipv4);
            let best_alias = best_idx.and_then(|idx| {
                adapters
                    .iter()
                    .find(|a| a.interface_index == idx)
                    .map(|a| a.name.clone())
            });

            let sock = SocketAddr::new(IpAddr::V4(ipv4), port);
            let start = Instant::now();
            match TcpStream::connect_timeout(&sock, Duration::from_secs(2)) {
                Ok(_) => ProbeResult {
                    target: target.to_string(),
                    category: category.to_string(),
                    resolved_ip: Some(ipv4.to_string()),
                    best_interface_index: best_idx,
                    best_interface_alias: best_alias,
                    reachable: true,
                    latency_ms: Some(start.elapsed().as_millis() as u64),
                    error: None,
                },
                Err(e) => ProbeResult {
                    target: target.to_string(),
                    category: category.to_string(),
                    resolved_ip: Some(ipv4.to_string()),
                    best_interface_index: best_idx,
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

        if results.iter().any(|r| r.resolved_ip.is_none()) {
            hints.push("部分域名无法解析：本工具不修改系统 DNS，若 IP 可达而域名不可达，请另行配置对应网络的 DNS。".to_string());
        }
        if let Ok(all_routes) = list_active_ipv4_routes(&adapters) {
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
            os_info: format!("Windows ({})", std::env::consts::ARCH),
            boot_id: get_boot_id(),
            snapshot,
            config_summary: RedactedConfigSummary::from(&cfg),
            recent_logs: read_recent_logs(200),
        })
    }
}
