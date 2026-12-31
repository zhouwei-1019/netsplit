use std::collections::HashSet;

use crate::error::SplitError;
use crate::models::{
    ActiveRoute, AdapterInfo, DedicatedAdapterPlan, ExitRule, ExternalSummary, LocalConfig,
    RouteRecord, SplitPlan, SplitState, VpnWarning, WifiMetricRecord,
};
use crate::state::boot_ids_match;
use crate::validation::{assert_gateway, normalize_guid};

const WIFI_MAX_METRIC: u32 = 4900;
const DEDICATED_MIN_METRIC: u32 = 5000;
const MAX_METRIC: u32 = 9999;

/// Detects active virtual/VPN/TUN adapters carrying a `0.0.0.0/0` default route.
/// These interfaces are never modified, only surfaced as warnings to the user.
pub fn detect_vpn_warnings(adapters: &[AdapterInfo], routes: &[ActiveRoute]) -> Vec<VpnWarning> {
    let mut warnings = Vec::new();
    for route in routes {
        if route.destination_prefix != "0.0.0.0/0" {
            continue;
        }
        if let Some(adapter) = adapters
            .iter()
            .find(|a| a.interface_index == route.interface_index)
        {
            if adapter.status_up && (!adapter.hardware_interface || adapter.is_virtual) {
                warnings.push(VpnWarning {
                    interface_alias: adapter.name.clone(),
                    interface_index: adapter.interface_index,
                    next_hop: route.next_hop.clone(),
                    destination_prefix: route.destination_prefix.clone(),
                    message: format!(
                        "检测到虚拟/VPN 接口「{}」存在默认路由（下一跳 {}），可能优先接管默认流量；本工具不会修改它。",
                        adapter.name, route.next_hop
                    ),
                });
            }
        }
    }
    warnings
}

fn find_physical_adapter<'a>(
    rule: &ExitRule,
    adapters: &'a [AdapterInfo],
) -> Result<&'a AdapterInfo, SplitError> {
    let target_guid = rule.normalized_guid().map(|g| normalize_guid(&g));
    let alias = rule.interface_alias.trim();

    let found: Option<&AdapterInfo> = if let Some(ref guid) = target_guid {
        adapters
            .iter()
            .find(|a| normalize_guid(&a.interface_guid) == *guid)
    } else if !alias.is_empty() {
        adapters.iter().find(|a| a.name == alias)
    } else {
        None
    };

    let Some(adapter) = found else {
        let label = if !alias.is_empty() {
            alias.to_string()
        } else {
            target_guid.unwrap_or_else(|| "未命名".to_string())
        };
        return Err(SplitError::Plan(format!(
            "选定的物理网卡未找到：{label}。请检查网线连接或重新勾选其他物理网卡。"
        )));
    };

    if !adapter.hardware_interface || adapter.is_virtual {
        return Err(SplitError::Plan(format!(
            "虚拟网卡「{}」不支持设为指定流量出口，请仅选择物理网卡或 Wi-Fi。",
            adapter.name
        )));
    }

    if !adapter.status_up {
        return Err(SplitError::Plan(format!(
            "选定的物理网卡「{}」未连接，请检查网线连接或取消勾选。",
            adapter.name
        )));
    }

    Ok(adapter)
}

#[derive(Clone)]
struct DefaultCandidate<'a> {
    adapter: &'a AdapterInfo,
    route_metric: u32,
    score: u32,
}

impl<'a> DefaultCandidate<'a> {
    fn to_summary(&self) -> ExternalSummary {
        ExternalSummary {
            alias: self.adapter.name.clone(),
            interface_index: self.adapter.interface_index,
            interface_guid: self.adapter.interface_guid.clone(),
            is_wifi: self.adapter.is_wifi,
            route_metric: self.route_metric,
            interface_metric: self.adapter.interface_metric,
            score: self.score,
        }
    }
}

/// Computes a safe, deterministic multi-adapter IPv4 split-routing plan with a 3-tier metric hierarchy:
/// - Tier 1: Unselected physical wired adapters (lowest score wins primary)
/// - Tier 2: Unselected Wi-Fi adapters (adjusted above wired, capped <= 4900)
/// - Tier 3: All selected dedicated adapters (>= 5000, never hijack `0.0.0.0/0` even after failover)
pub fn compute_split_plan(
    config: &LocalConfig,
    adapters: &[AdapterInfo],
    routes: &[ActiveRoute],
) -> Result<SplitPlan, SplitError> {
    let active_rules = config.validate_for_plan()?;

    // 1. Resolve all selected dedicated physical adapters & their gateways.
    let mut selected_indices = HashSet::new();
    let mut resolved: Vec<(&AdapterInfo, String, Vec<String>)> = Vec::with_capacity(active_rules.len());

    for rule in &active_rules {
        let adapter = find_physical_adapter(rule, adapters)?;
        if !selected_indices.insert(adapter.interface_index) {
            return Err(SplitError::Conflict(format!(
                "网卡「{}」被重复指定，请检查出口规则。",
                adapter.name
            )));
        }
        if adapter.ipv4_addresses.is_empty() {
            return Err(SplitError::Plan(format!(
                "选定的网卡「{}」没有获取到 IPv4 地址。",
                adapter.name
            )));
        }

        let gateway = if let Some(override_gw) = rule.normalized_gateway_override() {
            override_gw
        } else {
            let mut unique_gws = Vec::new();
            let mut seen = HashSet::new();
            for gw in &adapter.ipv4_gateways {
                let trimmed = gw.trim();
                if !trimmed.is_empty() && trimmed != "0.0.0.0" && seen.insert(trimmed.to_string()) {
                    unique_gws.push(trimmed.to_string());
                }
            }
            if unique_gws.len() != 1 {
                return Err(SplitError::Plan(format!(
                    "未取得网卡「{}」的唯一 IPv4 网关，请在高级选项中手动填写网关。",
                    adapter.name
                )));
            }
            unique_gws.remove(0)
        };
        assert_gateway(&gateway)?;
        resolved.push((adapter, gateway, rule.targets.clone()));
    }

    // 2. Collect ALL unselected physical adapters holding a `0.0.0.0/0` default route.
    let mut wired: Vec<DefaultCandidate<'_>> = Vec::new();
    let mut wifi: Vec<DefaultCandidate<'_>> = Vec::new();

    for route in routes {
        if route.destination_prefix != "0.0.0.0/0" {
            continue;
        }
        if selected_indices.contains(&route.interface_index) {
            continue;
        }
        let Some(adapter) = adapters.iter().find(|a| {
            a.status_up
                && a.hardware_interface
                && !a.is_virtual
                && a.connected
                && a.interface_index == route.interface_index
        }) else {
            continue;
        };
        let score = route.route_metric.saturating_add(adapter.interface_metric);
        let candidate = DefaultCandidate {
            adapter,
            route_metric: route.route_metric,
            score,
        };
        if adapter.is_wifi {
            wifi.push(candidate);
        } else {
            wired.push(candidate);
        }
    }

    wired.sort_by_key(|c| c.score);
    wifi.sort_by_key(|c| c.score);

    if wired.is_empty() && wifi.is_empty() {
        return Err(SplitError::Plan(
            "没有可用的其余物理网卡或 Wi-Fi 作为默认出口，请至少保留一个未勾选的物理出口。".to_string(),
        ));
    }

    // Build ordered fallback chain: wired first (sorted by score), then Wi-Fi (sorted by score).
    let mut ordered_externals: Vec<&DefaultCandidate<'_>> = Vec::new();
    for c in &wired {
        ordered_externals.push(c);
    }
    for c in &wifi {
        ordered_externals.push(c);
    }

    let primary = ordered_externals[0];
    let backup_externals: Vec<ExternalSummary> = ordered_externals[1..]
        .iter()
        .map(|c| c.to_summary())
        .collect();

    // 3. Tier 2: When any unselected wired NIC is active, keep unselected Wi-Fi below wired
    //    but strictly below Tier 3 (`WIFI_MAX_METRIC = 4900 < 5000`).
    let mut wifi_metrics = Vec::new();
    let mut max_unselected_score = primary.score;
    for c in &wired {
        max_unselected_score = max_unselected_score.max(c.score);
    }

    if !wired.is_empty() {
        let highest_wired_score = wired.iter().map(|c| c.score).max().unwrap_or(primary.score);
        for item in &wifi {
            let desired = highest_wired_score
                .saturating_add(10)
                .saturating_sub(item.route_metric);
            let target = item.adapter.interface_metric.max(desired);
            if target > WIFI_MAX_METRIC {
                return Err(SplitError::Plan(
                    "其余出口优先级数值异常（Wi-Fi 跃点数超过 4900），无法安全调整。".to_string(),
                ));
            }
            let effective_wifi_score = target.saturating_add(item.route_metric);
            max_unselected_score = max_unselected_score.max(effective_wifi_score);

            if target != item.adapter.interface_metric {
                wifi_metrics.push(WifiMetricRecord {
                    interface_index: item.adapter.interface_index,
                    interface_guid: item.adapter.interface_guid.clone(),
                    interface_luid: item.adapter.interface_luid,
                    interface_alias: item.adapter.name.clone(),
                    original_metric: item.adapter.interface_metric,
                    original_automatic_metric: item.adapter.automatic_metric,
                    applied_metric: target,
                });
            }
        }
    }

    // 4. Tier 3: Every selected dedicated adapter gets >= 5000 so it never wins `0.0.0.0/0`.
    let target_dedicated_metric = DEDICATED_MIN_METRIC.max(max_unselected_score.saturating_add(100));
    if target_dedicated_metric > MAX_METRIC {
        return Err(SplitError::Plan(
            "网络出口优先级数值异常（跃点数超过 9999），无法安全调整。".to_string(),
        ));
    }

    // 5. Build route additions across all selected dedicated adapters.
    let mut dedicated_plans = Vec::with_capacity(resolved.len());
    let mut all_routes_to_add = Vec::new();
    let mut all_already_present = Vec::new();

    for (adapter, gateway, targets) in resolved {
        let mut routes_to_add = Vec::new();
        let mut already_present = Vec::new();

        for target in &targets {
            let net_trimmed = target.as_str();
            let existing: Vec<&ActiveRoute> = routes
                .iter()
                .filter(|r| r.destination_prefix == net_trimmed)
                .collect();

            let has_conflict = existing.iter().any(|r| {
                r.interface_index != adapter.interface_index
                    || (r.next_hop != gateway && r.next_hop != "0.0.0.0")
            });
            if has_conflict {
                return Err(SplitError::Conflict(format!(
                    "已有其他接口或网关使用相同目标地址，未覆盖：{net_trimmed}。请检查 VPN 或调整目标网段。"
                )));
            }
            if existing.is_empty() {
                let rec = RouteRecord {
                    destination_prefix: net_trimmed.to_string(),
                    interface_index: adapter.interface_index,
                    interface_luid: adapter.interface_luid,
                    next_hop: gateway.clone(),
                    route_metric: 1,
                };
                all_routes_to_add.push(rec.clone());
                routes_to_add.push(rec);
            } else {
                all_already_present.push(net_trimmed.to_string());
                already_present.push(net_trimmed.to_string());
            }
        }

        dedicated_plans.push(DedicatedAdapterPlan {
            adapter: adapter.clone(),
            gateway,
            target_metric: target_dedicated_metric,
            routes_to_add,
            already_present_routes: already_present,
            targets,
        });
    }

    let vpn_warnings = detect_vpn_warnings(adapters, routes);

    Ok(SplitPlan {
        dedicated: dedicated_plans,
        external: primary.to_summary(),
        backup_externals,
        wifi_metrics,
        routes_to_add: all_routes_to_add,
        already_present_routes: all_already_present,
        vpn_warnings,
    })
}

/// Evaluates whether an active split state is stale due to a network change or reboot.
pub fn evaluate_staleness(
    state: &SplitState,
    config: &LocalConfig,
    adapters: &[AdapterInfo],
    routes: &[ActiveRoute],
    current_boot_id: &str,
) -> Option<String> {
    if !boot_ids_match(&state.boot_id, current_boot_id) {
        return Some("电脑已重启，之前的临时分流已自动失效".to_string());
    }

    let dedicated = state.effective_dedicated_adapters();
    for da in &dedicated {
        let adapter = adapters.iter().find(|a| {
            normalize_guid(&a.interface_guid) == normalize_guid(&da.interface_guid)
                && a.interface_index == da.interface_index
        });
        let Some(adapter) = adapter else {
            return Some(format!("原指定网卡「{}」已拔出或编号已变化", da.interface_alias));
        };
        if !adapter.status_up {
            return Some(format!("指定网卡「{}」已断开连接", adapter.name));
        }

        // Check gateway change if no manual override for that adapter.
        let matching_rule = config.effective_exit_rules().into_iter().find(|r| {
            r.normalized_guid()
                .is_some_and(|g| normalize_guid(&g) == normalize_guid(&da.interface_guid))
                || r.interface_alias == da.interface_alias
        });
        let has_override = matching_rule
            .as_ref()
            .and_then(|r| r.normalized_gateway_override())
            .is_some();
        if !has_override {
            let mut gws: Vec<&str> = adapter
                .ipv4_gateways
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "0.0.0.0")
                .collect();
            gws.sort_unstable();
            gws.dedup();
            if gws.len() == 1 && gws[0] != da.gateway {
                return Some(format!(
                    "指定网卡「{}」网关已从 {} 变更为 {}",
                    adapter.name, da.gateway, gws[0]
                ));
            }
        }
    }

    // Check recorded routes still exist.
    for rec in &state.routes {
        let exists = routes.iter().any(|r| {
            r.destination_prefix == rec.destination_prefix
                && r.interface_index == rec.interface_index
                && r.next_hop == rec.next_hop
        });
        if !exists {
            return Some(format!(
                "已配置的路由 {} 已丢失，可能因网络切换导致",
                rec.destination_prefix
            ));
        }
    }

    // Check if the current unselected default exit is still up & has a default route.
    let ext_ok = routes.iter().any(|r| {
        r.destination_prefix == "0.0.0.0/0"
            && r.interface_index == state.external_interface_index
            && adapters.iter().any(|a| {
                a.interface_index == r.interface_index && a.status_up && a.connected
            })
    });
    if !ext_ok {
        return Some(format!(
            "原其余流量默认出口「{}」已断开或失去默认路由",
            state.external_alias
        ));
    }

    // If running on Wi-Fi, check if an unselected wired adapter is now connected.
    let dedicated_indices: HashSet<u32> = dedicated.iter().map(|d| d.interface_index).collect();
    if state.external_is_wifi {
        let wired_up = routes.iter().any(|r| {
            r.destination_prefix == "0.0.0.0/0"
                && !dedicated_indices.contains(&r.interface_index)
                && adapters.iter().any(|a| {
                    a.interface_index == r.interface_index
                        && a.status_up
                        && a.hardware_interface
                        && !a.is_virtual
                        && a.connected
                        && !a.is_wifi
                })
        });
        if wired_up {
            return Some("检测到物理有线出口已接入，正在等待自动切回有线优先".to_string());
        }
    }

    // Check if any configured target is missing from active routes.
    for rule in config.effective_exit_rules() {
        let da = dedicated.iter().find(|d| {
            rule.normalized_guid()
                .is_some_and(|g| normalize_guid(&g) == normalize_guid(&d.interface_guid))
                || d.interface_alias == rule.interface_alias
        });
        let Some(da) = da else {
            if !rule.targets.is_empty() {
                return Some(format!(
                    "配置新增了指定网卡「{}」，请重新应用",
                    rule.interface_alias
                ));
            }
            continue;
        };
        for net in &rule.targets {
            let routed = routes.iter().any(|r| {
                r.destination_prefix == net.trim()
                    && r.interface_index == da.interface_index
                    && (r.next_hop == da.gateway || r.next_hop == "0.0.0.0")
            });
            if !routed {
                return Some(format!("规则列表已新增目标 {}，需要重新应用", net.trim()));
            }
        }
    }

    None
}
