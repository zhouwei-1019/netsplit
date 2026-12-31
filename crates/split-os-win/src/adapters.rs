use std::collections::HashMap;
use std::net::Ipv4Addr;

use chrono::Utc;
use split_core::{
    detect_vpn_warnings, ActiveRoute, AdapterInfo, LocalConfig, NetworkSnapshot, SplitError,
    SplitStatus,
};
use windows::core::GUID;
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetAdaptersAddresses, GetIfTable2, GetIpInterfaceTable,
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX, IP_ADAPTER_ADDRESSES_LH, MIB_IF_TABLE2,
    MIB_IPINTERFACE_TABLE,
};
use windows::Win32::NetworkManagement::Ndis::{
    IfOperStatusUp, NdisPhysicalMediumNative802_11, NdisPhysicalMediumWirelessLan,
};
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

use crate::boot_id::get_boot_id;
use crate::legacy::legacy_state_exists;
use crate::routes::list_active_ipv4_routes;

const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

/// Layer-2 fallback heuristic for virtual/VPN drivers that occasionally misreport `HardwareInterface = 1`.
fn is_known_virtual_description(alias: &str, description: &str, if_type: u32) -> bool {
    if if_type == IF_TYPE_TUNNEL {
        return true;
    }
    let hay = format!("{} {}", alias.to_ascii_lowercase(), description.to_ascii_lowercase());
    const KEYWORDS: &[&str] = &[
        "vmware",
        "virtualbox",
        "vbox",
        "hyper-v",
        "vethernet",
        "vswitch",
        "wintun",
        "wireguard",
        "tap-windows",
        "openvpn",
        "tailscale",
        "zerotier",
        "npcap",
        "bluetooth",
        "meta tunnel",
        "wan miniport",
        "wi-fi direct",
        "teredo",
        "isatap",
        "6to4",
        "radmin",
        "hamachi",
        "sangfor",
        "easyconnect",
        "atrust",
        "anyconnect",
        "juniper",
        "fortinet",
        "palo alto",
        "globalprotect",
        "clash",
    ];
    KEYWORDS.iter().any(|kw| hay.contains(kw))
}

fn format_guid(guid: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7],
    )
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

unsafe fn pwstr_to_string(ptr: windows::core::PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.0.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr.0, len))
}

unsafe fn sockaddr_to_ipv4(sockaddr: *const windows::Win32::Networking::WinSock::SOCKADDR) -> Option<Ipv4Addr> {
    if sockaddr.is_null() {
        return None;
    }
    let family = (*sockaddr).sa_family;
    if family != AF_INET {
        return None;
    }
    let sin = &*(sockaddr as *const SOCKADDR_IN);
    let bytes = sin.sin_addr.S_un.S_addr.to_ne_bytes();
    Some(Ipv4Addr::from(bytes))
}

/// Enumerates all non-loopback network adapters using native Win32 IP Helper APIs.
pub fn list_adapters() -> Result<Vec<AdapterInfo>, SplitError> {
    // 1. Gather IPv4 interface metrics via GetIpInterfaceTable(AF_INET).
    let mut metric_map: HashMap<u64, (u32, bool, bool)> = HashMap::new();
    let mut if_table_ptr: *mut MIB_IPINTERFACE_TABLE = std::ptr::null_mut();
    let ret = unsafe { GetIpInterfaceTable(AF_INET, &mut if_table_ptr) };
    if ret == NO_ERROR && !if_table_ptr.is_null() {
        unsafe {
            let count = (*if_table_ptr).NumEntries as usize;
            let rows = std::slice::from_raw_parts((*if_table_ptr).Table.as_ptr(), count);
            for row in rows {
                let luid = row.InterfaceLuid.Value;
                let metric = row.Metric;
                let auto: bool = row.UseAutomaticMetric.into();
                let connected: bool = row.Connected.into();
                metric_map.insert(luid, (metric, auto, connected));
            }
            FreeMibTable(if_table_ptr as *const _);
        }
    }

    // 2. Gather IPv4 addresses & gateways via GetAdaptersAddresses.
    let mut addr_map: HashMap<u32, (Vec<String>, Vec<String>)> = HashMap::new();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_INCLUDE_PREFIX;
    let mut size = 32 * 1024u32;
    let mut buf: Vec<u8> = vec![0u8; size as usize];

    let mut attempts = 0;
    loop {
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            )
        };
        if ret == NO_ERROR.0 {
            break;
        }
        if ret == ERROR_BUFFER_OVERFLOW.0 && attempts < 4 {
            buf.resize(size as usize, 0);
            attempts += 1;
            continue;
        }
        return Err(SplitError::Os(format!("GetAdaptersAddresses 失败：错误码 {ret}")));
    }

    unsafe {
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let adapter = &*cur;
            let if_index = adapter.Anonymous1.Anonymous.IfIndex;

            let mut ipv4s = Vec::new();
            let mut u = adapter.FirstUnicastAddress;
            while !u.is_null() {
                if let Some(ip) = sockaddr_to_ipv4((*u).Address.lpSockaddr) {
                    let s = ip.to_string();
                    if !ipv4s.contains(&s) {
                        ipv4s.push(s);
                    }
                }
                u = (*u).Next;
            }

            let mut gws = Vec::new();
            let mut g = adapter.FirstGatewayAddress;
            while !g.is_null() {
                if let Some(ip) = sockaddr_to_ipv4((*g).Address.lpSockaddr) {
                    let s = ip.to_string();
                    if s != "0.0.0.0" && !gws.contains(&s) {
                        gws.push(s);
                    }
                }
                g = (*g).Next;
            }

            // Ensure we capture friendly name only if missing from MIB_IF_ROW2.
            let _ = pwstr_to_string(adapter.FriendlyName);
            addr_map.insert(if_index, (ipv4s, gws));
            cur = adapter.Next;
        }
    }

    // 3. Gather hardware flags, physical medium, alias, description, GUID via GetIfTable2.
    let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let ret = unsafe { GetIfTable2(&mut table_ptr) };
    if ret != NO_ERROR || table_ptr.is_null() {
        return Err(SplitError::Os(format!("GetIfTable2 失败：错误码 {}", ret.0)));
    }

    let mut adapters = Vec::new();
    unsafe {
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        for row in rows {
            // Skip software loopback (24) and filter-layer pseudo adapters.
            if row.Type == 24 || row.InterfaceAndOperStatusFlags._bitfield & (1 << 1) != 0 {
                continue;
            }
            let alias = wide_buf_to_string(&row.Alias);
            if alias.is_empty() {
                continue;
            }
            let description = wide_buf_to_string(&row.Description);
            let luid = row.InterfaceLuid.Value;
            let guid = format_guid(&row.InterfaceGuid);
            let status_up = row.OperStatus == IfOperStatusUp;
            let raw_hw = (row.InterfaceAndOperStatusFlags._bitfield & 1) != 0;
            let known_virtual = is_known_virtual_description(&alias, &description, row.Type);
            let is_virtual = !raw_hw || known_virtual;
            let hardware_interface = raw_hw && !is_virtual;
            let is_wifi = row.PhysicalMediumType == NdisPhysicalMediumWirelessLan
                || row.PhysicalMediumType == NdisPhysicalMediumNative802_11
                || row.Type == IF_TYPE_IEEE80211;

            let (ipv4_addresses, ipv4_gateways) = addr_map
                .remove(&row.InterfaceIndex)
                .unwrap_or_default();
            let (interface_metric, automatic_metric, ip_connected) = metric_map
                .get(&luid)
                .copied()
                .unwrap_or((0, true, false));

            // Keep all physical adapters plus virtual adapters that are up or hold IPv4 addresses.
            if !hardware_interface && !status_up && ipv4_addresses.is_empty() {
                continue;
            }

            adapters.push(AdapterInfo {
                name: alias,
                description,
                interface_index: row.InterfaceIndex,
                interface_guid: guid,
                interface_luid: luid,
                status_up,
                hardware_interface,
                is_wifi,
                is_virtual,
                ipv4_addresses,
                ipv4_gateways,
                interface_metric,
                automatic_metric,
                connected: status_up && ip_connected,
            });
        }
        FreeMibTable(table_ptr as *const _);
    }

    adapters.sort_by(|a, b| {
        b.hardware_interface
            .cmp(&a.hardware_interface)
            .then(b.status_up.cmp(&a.status_up))
            .then(a.name.cmp(&b.name))
    });
    Ok(adapters)
}

/// Builds a read-only snapshot (safe to call without administrator rights).
pub fn read_readonly_snapshot(
    config: &LocalConfig,
    daemon_connected: bool,
    service_version: Option<String>,
) -> Result<NetworkSnapshot, SplitError> {
    let adapters = list_adapters()?;
    let all_routes = list_active_ipv4_routes(&adapters)?;
    let vpn_warnings = detect_vpn_warnings(&adapters, &all_routes);
    let legacy_state_present = legacy_state_exists();

    let target_set = config.all_targets();
    let relevant_routes: Vec<ActiveRoute> = all_routes
        .into_iter()
        .filter(|r| {
            r.destination_prefix == "0.0.0.0/0"
                || target_set.iter().any(|n| n.trim() == r.destination_prefix)
        })
        .collect();

    let status = if legacy_state_present {
        SplitStatus::LegacyDetected
    } else {
        SplitStatus::Inactive
    };

    Ok(NetworkSnapshot {
        status,
        daemon_connected,
        service_version,
        boot_id: get_boot_id(),
        adapters,
        relevant_routes,
        active_state: None,
        legacy_state_present,
        vpn_warnings,
        last_change_reason: None,
        timestamp: Utc::now().to_rfc3339(),
    })
}
