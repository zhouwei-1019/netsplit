use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

use chrono::{TimeZone, Utc};
use split_core::assert_ipv4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacNetworkService {
    pub order: usize,
    pub service_name: String,
    pub hardware_port: String,
    pub bsd_device: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IfconfigEntry {
    pub bsd_device: String,
    pub status_up: bool,
    pub ipv4_addresses: Vec<String>,
    pub mac_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacRouteRow {
    pub destination_prefix: String,
    pub next_hop: String,
    pub bsd_device: String,
    pub flags: String,
    pub interface_index: u32,
    pub interface_alias: String,
}

/// Parses `networksetup -listnetworkserviceorder`.
pub fn parse_service_order(output: &str) -> Vec<MacNetworkService> {
    let mut services = Vec::new();
    let lines: Vec<&str> = output.lines().collect();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i].trim();
        if let Some(rest) = line.strip_prefix('(') {
            if let Some((tag, name_part)) = rest.split_once(") ") {
                let enabled = tag != "*";
                let order = if enabled {
                    tag.parse::<usize>().unwrap_or(services.len() + 1)
                } else {
                    services.len() + 1
                };
                let service_name = name_part.trim().to_string();

                let mut hardware_port = String::new();
                let mut bsd_device = String::new();
                if i + 1 < lines.len() {
                    let meta = lines[i + 1].trim();
                    if let Some(inner) = meta
                        .strip_prefix("(Hardware Port:")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        if let Some((hp, dev)) = inner.rsplit_once(", Device:") {
                            hardware_port = hp.trim().to_string();
                            bsd_device = dev.trim().to_string();
                            i += 1;
                        }
                    }
                }

                if !service_name.is_empty() && !bsd_device.is_empty() {
                    services.push(MacNetworkService {
                        order,
                        service_name,
                        hardware_port,
                        bsd_device,
                        enabled,
                    });
                }
            }
        }
        i += 1;
    }

    services
}

/// Parses `ifconfig -a` into a map keyed by BSD interface name (`en0`, `en5`, `utun0`, ...).
pub fn parse_ifconfig_interfaces(output: &str) -> HashMap<String, IfconfigEntry> {
    let mut map: HashMap<String, IfconfigEntry> = HashMap::new();
    let mut current: Option<IfconfigEntry> = None;

    for raw in output.lines() {
        let is_header = !raw.starts_with('\t') && !raw.starts_with(' ') && raw.contains(':');
        if is_header {
            if let Some(entry) = current.take() {
                map.insert(entry.bsd_device.clone(), entry);
            }
            if let Some((name, _)) = raw.split_once(':') {
                let bsd = name.trim().to_string();
                if !bsd.is_empty() {
                    current = Some(IfconfigEntry {
                        bsd_device: bsd,
                        ..Default::default()
                    });
                }
            }
            continue;
        }

        if let Some(ref mut entry) = current {
            let line = raw.trim();
            if line.starts_with("status:") {
                let val = line.trim_start_matches("status:").trim();
                entry.status_up = val.eq_ignore_ascii_case("active");
            } else if let Some(rest) = line.strip_prefix("inet ") {
                if let Some(ip_tok) = rest.split_whitespace().next() {
                    if assert_ipv4(ip_tok).is_ok()
                        && ip_tok != "127.0.0.1"
                        && !ip_tok.starts_with("169.254.")
                        && !entry.ipv4_addresses.contains(&ip_tok.to_string())
                    {
                        entry.ipv4_addresses.push(ip_tok.to_string());
                    }
                }
            } else if let Some(rest) = line.strip_prefix("ether ") {
                if let Some(mac) = rest.split_whitespace().next() {
                    entry.mac_address = Some(mac.to_string());
                }
            }
        }
    }

    if let Some(entry) = current.take() {
        map.insert(entry.bsd_device.clone(), entry);
    }
    map
}

/// Converts macOS `netstat -rn -f inet` destination column into canonical IPv4 CIDR.
pub fn parse_bsd_netstat_dest(dest: &str, flags: &str) -> Option<String> {
    let d = dest.trim();
    if d.eq_ignore_ascii_case("default") {
        return Some("0.0.0.0/0".to_string());
    }
    if let Some((ip_part, prefix_part)) = d.split_once('/') {
        let prefix: u8 = prefix_part.parse().ok()?;
        if prefix == 0 || prefix > 32 {
            return None;
        }
        let mut octets: Vec<&str> = ip_part.split('.').collect();
        if octets.is_empty() || octets.len() > 4 {
            return None;
        }
        while octets.len() < 4 {
            octets.push("0");
        }
        let full = octets.join(".");
        let ip = assert_ipv4(&full).ok()?;
        let mask = if prefix == 32 {
            u32::MAX
        } else {
            !0u32 << (32 - prefix)
        };
        let net = Ipv4Addr::from(u32::from(ip) & mask);
        return Some(format!("{net}/{prefix}"));
    }

    if assert_ipv4(d).is_ok() {
        if flags.contains('H') {
            return Some(format!("{d}/32"));
        }
        return Some(format!("{d}/32"));
    }

    let parts: Vec<&str> = d.split('.').collect();
    if parts.len() == 3 && parts.iter().all(|p| p.parse::<u8>().is_ok()) {
        return Some(format!("{d}.0/24"));
    }
    if parts.len() == 2 && parts.iter().all(|p| p.parse::<u8>().is_ok()) {
        return Some(format!("{d}.0.0/16"));
    }
    if parts.len() == 1 && parts[0].parse::<u8>().is_ok() {
        return Some(format!("{d}.0.0.0/8"));
    }
    None
}

/// Parses `netstat -rn -f inet` output into normalized IPv4 route rows.
pub fn parse_netstat_routes(
    output: &str,
    alias_by_bsd: &HashMap<String, (u32, String)>,
) -> Vec<MacRouteRow> {
    let mut rows = Vec::new();
    let mut in_table = false;

    for raw in output.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("Destination") && line.contains("Gateway") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if line.starts_with("Internet6:") {
            break;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let dest = cols[0];
        let gateway = cols[1];
        let flags = cols[2];
        let netif = cols[3];

        if netif == "lo0" {
            continue;
        }
        let Some(prefix) = parse_bsd_netstat_dest(dest, flags) else {
            continue;
        };
        // Skip link-local / multicast noise.
        if prefix.starts_with("169.254.") || prefix.starts_with("224.") || prefix == "255.255.255.255/32" {
            continue;
        }
        let next_hop = if assert_ipv4(gateway).is_ok() {
            gateway.to_string()
        } else {
            "0.0.0.0".to_string()
        };
        let (if_index, if_alias) = alias_by_bsd
            .get(netif)
            .cloned()
            .unwrap_or_else(|| (0, netif.to_string()));

        rows.push(MacRouteRow {
            destination_prefix: prefix,
            next_hop,
            bsd_device: netif.to_string(),
            flags: flags.to_string(),
            interface_index: if_index,
            interface_alias: if_alias,
        });
    }

    rows
}

/// Parses `Router: x.x.x.x` from `networksetup -getinfo "<service>"`.
pub fn parse_networksetup_router(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Router:") {
            let val = rest.trim();
            if val != "none" && assert_ipv4(val).is_ok() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Parses `{ sec = 1735600000, usec = 123456 } ...` from `sysctl -n kern.boottime`.
pub fn parse_boottime_sysctl(output: &str) -> Option<String> {
    let sec_marker = "sec =";
    let start = output.find(sec_marker)? + sec_marker.len();
    let tail = output[start..].trim_start();
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    let secs: i64 = digits.parse().ok()?;
    let dt = Utc.timestamp_opt(secs, 0).single()?;
    Some(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Identifies virtual / VPN / bridge / Bluetooth / pseudo macOS interfaces.
pub fn is_mac_virtual_service(service_name: &str, hardware_port: &str, bsd_device: &str) -> bool {
    let dev = bsd_device.trim().to_ascii_lowercase();
    if dev.starts_with("utun")
        || dev.starts_with("tun")
        || dev.starts_with("tap")
        || dev.starts_with("ppp")
        || dev.starts_with("ipsec")
        || dev.starts_with("bridge")
        || dev.starts_with("awdl")
        || dev.starts_with("llw")
        || dev.starts_with("anpi")
        || dev.starts_with("lo")
        || dev.starts_with("gif")
        || dev.starts_with("stf")
        || dev.starts_with("vmenet")
    {
        return true;
    }

    let hay = format!(
        "{} {}",
        service_name.to_ascii_lowercase(),
        hardware_port.to_ascii_lowercase()
    );
    const KEYWORDS: &[&str] = &[
        "vpn",
        "tunnel",
        "wintun",
        "wireguard",
        "tailscale",
        "zerotier",
        "openvpn",
        "clash",
        "surge",
        "shadowrocket",
        "quantumult",
        "bridge",
        "bluetooth",
        "thunderbolt bridge",
        "vmware",
        "parallels",
        "virtualbox",
        "hyper-v",
        "docker",
        "orbstack",
        "easyconnect",
        "sangfor",
        "atrust",
        "anyconnect",
        "globalprotect",
        "fortinet",
        "juniper",
        "iphone usb",
        "ipad usb",
    ];
    KEYWORDS.iter().any(|kw| hay.contains(kw))
}

pub fn is_mac_wifi_service(service_name: &str, hardware_port: &str) -> bool {
    let hay = format!(
        "{} {}",
        service_name.to_ascii_lowercase(),
        hardware_port.to_ascii_lowercase()
    );
    hay.contains("wi-fi") || hay.contains("airport") || hay.contains("wireless")
}

/// Computes the target macOS Network Service Order:
/// places physical services as `Unselected Wired -> Unselected Wi-Fi -> Selected Dedicated`,
/// preserving the relative positions of all non-physical / VPN / disabled services.
pub fn compute_target_service_order(
    current_order: &[String],
    unselected_wired: &[String],
    unselected_wifi: &[String],
    dedicated: &[String],
) -> Vec<String> {
    let managed: HashSet<&str> = unselected_wired
        .iter()
        .chain(unselected_wifi.iter())
        .chain(dedicated.iter())
        .map(|s| s.as_str())
        .collect();

    let mut ordered_managed: Vec<String> = Vec::new();
    for s in unselected_wired
        .iter()
        .chain(unselected_wifi.iter())
        .chain(dedicated.iter())
    {
        if !ordered_managed.contains(s) {
            ordered_managed.push(s.clone());
        }
    }

    let mut result = Vec::with_capacity(current_order.len());
    let mut managed_iter = ordered_managed.into_iter();
    for name in current_order {
        if managed.contains(name.as_str()) {
            if let Some(next_managed) = managed_iter.next() {
                result.push(next_managed);
            }
        } else {
            result.push(name.clone());
        }
    }
    for rem in managed_iter {
        result.push(rem);
    }
    result
}
