use std::collections::HashMap;
use std::net::Ipv4Addr;

use split_core::{assert_cidr, assert_ipv4, ActiveRoute, AdapterInfo, SplitError};
use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::{
    CreateIpForwardEntry2, DeleteIpForwardEntry2, FreeMibTable, GetIpForwardTable2,
    InitializeIpForwardEntry, MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Networking::WinSock::{AF_INET, MIB_IPPROTO_NETMGMT, SOCKADDR_IN, SOCKADDR_INET};

fn ipv4_to_sockaddr_inet(ip: Ipv4Addr) -> SOCKADDR_INET {
    let mut sin = SOCKADDR_IN::default();
    sin.sin_family = AF_INET;
    sin.sin_addr.S_un.S_addr = u32::from_ne_bytes(ip.octets());
    let mut addr = SOCKADDR_INET::default();
    addr.Ipv4 = sin;
    addr
}

fn sockaddr_inet_to_ipv4(addr: &SOCKADDR_INET) -> Option<Ipv4Addr> {
    unsafe {
        if addr.si_family != AF_INET {
            return None;
        }
        let bytes = addr.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes();
        Some(Ipv4Addr::from(bytes))
    }
}

/// Lists all active IPv4 routes from the Windows ActiveStore via `GetIpForwardTable2`.
pub fn list_active_ipv4_routes(adapters: &[AdapterInfo]) -> Result<Vec<ActiveRoute>, SplitError> {
    let alias_by_index: HashMap<u32, &str> = adapters
        .iter()
        .map(|a| (a.interface_index, a.name.as_str()))
        .collect();

    let mut table_ptr: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    let ret = unsafe { GetIpForwardTable2(AF_INET, &mut table_ptr) };
    if ret != NO_ERROR || table_ptr.is_null() {
        return Err(SplitError::Os(format!(
            "GetIpForwardTable2 失败：错误码 {}",
            ret.0
        )));
    }

    let mut routes = Vec::new();
    unsafe {
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        for row in rows {
            let Some(prefix_ip) = sockaddr_inet_to_ipv4(&row.DestinationPrefix.Prefix) else {
                continue;
            };
            let next_hop = sockaddr_inet_to_ipv4(&row.NextHop)
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "0.0.0.0".to_string());
            let alias = alias_by_index
                .get(&row.InterfaceIndex)
                .copied()
                .unwrap_or("")
                .to_string();

            routes.push(ActiveRoute {
                destination_prefix: format!("{}/{}", prefix_ip, row.DestinationPrefix.PrefixLength),
                interface_index: row.InterfaceIndex,
                interface_alias: alias,
                next_hop,
                route_metric: row.Metric,
            });
        }
        FreeMibTable(table_ptr as *const _);
    }

    Ok(routes)
}

/// Adds an ephemeral ActiveStore IPv4 route via `CreateIpForwardEntry2`.
/// This route automatically disappears after reboot.
pub fn add_active_ipv4_route(
    interface_luid: u64,
    destination_prefix: &str,
    next_hop: &str,
    route_metric: u32,
) -> Result<(), SplitError> {
    let (dest_ip, prefix_len) = assert_cidr(destination_prefix)?;
    let gw_ip = assert_ipv4(next_hop)?;

    let mut row = MIB_IPFORWARD_ROW2::default();
    unsafe {
        InitializeIpForwardEntry(&mut row);
    }
    row.InterfaceLuid = NET_LUID_LH {
        Value: interface_luid,
    };
    row.DestinationPrefix.Prefix = ipv4_to_sockaddr_inet(dest_ip);
    row.DestinationPrefix.PrefixLength = prefix_len;
    row.NextHop = ipv4_to_sockaddr_inet(gw_ip);
    row.Metric = route_metric;
    row.Protocol = MIB_IPPROTO_NETMGMT;

    let ret = unsafe { CreateIpForwardEntry2(&row) };
    if ret != NO_ERROR {
        return Err(SplitError::Os(format!(
            "添加路由 {} -> {} 失败：错误码 {}",
            destination_prefix, next_hop, ret.0
        )));
    }
    Ok(())
}

/// Removes an ActiveStore IPv4 route ONLY if its `RouteMetric` matches the recorded value.
/// Refuses deletion if another program modified the route metric.
pub fn delete_active_ipv4_route_checked(
    interface_index: u32,
    destination_prefix: &str,
    next_hop: &str,
    expected_metric: u32,
) -> Result<(), SplitError> {
    let mut table_ptr: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    let ret = unsafe { GetIpForwardTable2(AF_INET, &mut table_ptr) };
    if ret != NO_ERROR || table_ptr.is_null() {
        return Err(SplitError::Os(format!(
            "GetIpForwardTable2 失败：错误码 {}",
            ret.0
        )));
    }

    let mut matches = Vec::new();
    unsafe {
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        for row in rows {
            if row.InterfaceIndex != interface_index {
                continue;
            }
            let Some(prefix_ip) = sockaddr_inet_to_ipv4(&row.DestinationPrefix.Prefix) else {
                continue;
            };
            let prefix_str = format!("{}/{}", prefix_ip, row.DestinationPrefix.PrefixLength);
            let hop_str = sockaddr_inet_to_ipv4(&row.NextHop)
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "0.0.0.0".to_string());
            if prefix_str == destination_prefix && hop_str == next_hop {
                matches.push(*row);
            }
        }
        FreeMibTable(table_ptr as *const _);
    }

    for row in matches {
        if row.Metric != expected_metric {
            return Err(SplitError::ExternalModified(format!(
                "路由已被其他程序更改，未删除：{destination_prefix}（记录跃点数 {expected_metric}，当前 {}）",
                row.Metric
            )));
        }
        let ret = unsafe { DeleteIpForwardEntry2(&row) };
        if ret != NO_ERROR {
            return Err(SplitError::Os(format!(
                "删除路由 {destination_prefix} 失败：错误码 {}",
                ret.0
            )));
        }
    }

    Ok(())
}
