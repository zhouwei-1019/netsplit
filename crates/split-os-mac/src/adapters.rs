use std::collections::HashMap;
use std::ffi::CString;
use std::process::Command;

use chrono::Utc;
use split_core::{
    detect_vpn_warnings, ActiveRoute, AdapterInfo, LocalConfig, NetworkSnapshot, SplitError,
    SplitStatus,
};

use crate::boot_id::get_boot_id;
use crate::parsers::{
    is_mac_virtual_service, is_mac_wifi_service, parse_ifconfig_interfaces, parse_netstat_routes,
    parse_networksetup_router, parse_service_order,
};

fn if_index_for_bsd(name: &str) -> u32 {
    let Ok(c) = CString::new(name) else {
        return 0;
    };
    unsafe { libc::if_nametoindex(c.as_ptr()) }
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<String, SplitError> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| SplitError::Os(format!("执行 {bin} 失败：{e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(SplitError::Os(format!(
            "{bin} 执行失败：{stderr}"
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Returns the ordered list of enabled macOS network service names.
pub fn list_enabled_service_order() -> Result<Vec<String>, SplitError> {
    let text = run_cmd("/usr/sbin/networksetup", &["-listnetworkserviceorder"])?;
    Ok(parse_service_order(&text)
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.service_name)
        .collect())
}

/// Enumerates macOS physical adapters and active virtual/VPN interfaces with default routes.
pub fn list_adapters_and_routes() -> Result<(Vec<AdapterInfo>, Vec<ActiveRoute>), SplitError> {
    let order_out = run_cmd("/usr/sbin/networksetup", &["-listnetworkserviceorder"])?;
    let ifcfg_out = run_cmd("/sbin/ifconfig", &["-a"])?;
    let netstat_out = run_cmd("/usr/sbin/netstat", &["-rn", "-f", "inet"])?;

    let services = parse_service_order(&order_out);
    let ifcfg_map = parse_ifconfig_interfaces(&ifcfg_out);

    let mut adapters = Vec::new();
    let mut alias_by_bsd: HashMap<String, (u32, String)> = HashMap::new();
    let mut seen_bsd = std::collections::HashSet::new();

    for (pos, svc) in services.iter().enumerate() {
        if !svc.enabled {
            continue;
        }
        let if_idx = if_index_for_bsd(&svc.bsd_device);
        let if_index = if if_idx > 0 { if_idx } else { (pos as u32) + 100 };
        seen_bsd.insert(svc.bsd_device.clone());
        alias_by_bsd.insert(svc.bsd_device.clone(), (if_index, svc.service_name.clone()));

        let is_virtual =
            is_mac_virtual_service(&svc.service_name, &svc.hardware_port, &svc.bsd_device);
        let is_wifi = is_mac_wifi_service(&svc.service_name, &svc.hardware_port);
        let info = ifcfg_map.get(&svc.bsd_device);
        let status_up = info.is_some_and(|e| e.status_up);
        let ipv4_addresses = info.map(|e| e.ipv4_addresses.clone()).unwrap_or_default();

        let mut ipv4_gateways = Vec::new();
        if status_up && !is_virtual {
            if let Ok(getinfo) =
                run_cmd("/usr/sbin/networksetup", &["-getinfo", &svc.service_name])
            {
                if let Some(router) = parse_networksetup_router(&getinfo) {
                    ipv4_gateways.push(router);
                }
            }
        }

        // Encode macOS Service Order position as interfaceMetric so split-core priority works natively.
        let metric = ((pos as u32) + 1) * 10;

        adapters.push(AdapterInfo {
            name: svc.service_name.clone(),
            description: format!("{} ({})", svc.hardware_port, svc.bsd_device),
            interface_index: if_index,
            // Stable logical identifier on macOS: service name + BSD device.
            interface_guid: format!("mac:{}:{}", svc.bsd_device, svc.service_name),
            interface_luid: if_index as u64,
            status_up,
            hardware_interface: !is_virtual,
            is_wifi,
            is_virtual,
            ipv4_addresses,
            ipv4_gateways,
            interface_metric: metric,
            automatic_metric: true,
            connected: status_up,
        });
    }

    // Surface active non-service virtual/TUN interfaces (e.g., utun*, ppp*) for VPN default-route warnings.
    for (bsd, entry) in &ifcfg_map {
        if seen_bsd.contains(bsd) || !entry.status_up {
            continue;
        }
        if bsd.starts_with("utun")
            || bsd.starts_with("tun")
            || bsd.starts_with("tap")
            || bsd.starts_with("ppp")
            || bsd.starts_with("ipsec")
        {
            let if_idx = if_index_for_bsd(bsd);
            if if_idx == 0 {
                continue;
            }
            alias_by_bsd.insert(bsd.clone(), (if_idx, bsd.clone()));
            adapters.push(AdapterInfo {
                name: bsd.clone(),
                description: format!("Virtual Tunnel ({bsd})"),
                interface_index: if_idx,
                interface_guid: format!("mac:{bsd}"),
                interface_luid: if_idx as u64,
                status_up: true,
                hardware_interface: false,
                is_wifi: false,
                is_virtual: true,
                ipv4_addresses: entry.ipv4_addresses.clone(),
                ipv4_gateways: vec![],
                interface_metric: 1,
                automatic_metric: false,
                connected: true,
            });
        }
    }

    let raw_routes = parse_netstat_routes(&netstat_out, &alias_by_bsd);
    let mut routes = Vec::with_capacity(raw_routes.len());
    for (idx, r) in raw_routes.into_iter().enumerate() {
        routes.push(ActiveRoute {
            destination_prefix: r.destination_prefix,
            interface_index: r.interface_index,
            interface_alias: r.interface_alias,
            next_hop: r.next_hop,
            route_metric: (idx as u32).min(100),
        });
    }

    // Sort physical adapters first, connected first.
    adapters.sort_by(|a, b| {
        b.hardware_interface
            .cmp(&a.hardware_interface)
            .then(b.status_up.cmp(&a.status_up))
            .then(a.interface_metric.cmp(&b.interface_metric))
    });

    Ok((adapters, routes))
}

pub fn read_readonly_snapshot(
    config: &LocalConfig,
    daemon_connected: bool,
    service_version: Option<String>,
) -> Result<NetworkSnapshot, SplitError> {
    let (adapters, all_routes) = list_adapters_and_routes()?;
    let vpn_warnings = detect_vpn_warnings(&adapters, &all_routes);
    let target_set = config.all_targets();

    let relevant_routes: Vec<ActiveRoute> = all_routes
        .into_iter()
        .filter(|r| {
            r.destination_prefix == "0.0.0.0/0"
                || target_set.iter().any(|n| n.trim() == r.destination_prefix)
        })
        .collect();

    Ok(NetworkSnapshot {
        status: SplitStatus::Inactive,
        daemon_connected,
        service_version,
        boot_id: get_boot_id(),
        adapters,
        relevant_routes,
        active_state: None,
        legacy_state_present: false,
        vpn_warnings,
        last_change_reason: None,
        timestamp: Utc::now().to_rfc3339(),
    })
}
