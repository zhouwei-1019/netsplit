use std::process::Command;

use split_core::{assert_cidr, assert_ipv4, SplitError};

/// Adds an ephemeral BSD IPv4 route (automatically cleared after reboot).
pub fn add_bsd_route(destination_prefix: &str, next_hop: &str) -> Result<(), SplitError> {
    let (ip, prefix) = assert_cidr(destination_prefix)?;
    let gw = assert_ipv4(next_hop)?.to_string();

    let output = if prefix == 32 {
        Command::new("/sbin/route")
            .args(["-n", "add", "-host", &ip.to_string(), &gw])
            .output()
    } else {
        Command::new("/sbin/route")
            .args(["-n", "add", "-net", destination_prefix, &gw])
            .output()
    }
    .map_err(|e| SplitError::Os(format!("执行 route add 失败：{e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.contains("File exists") {
            return Err(SplitError::Os(format!(
                "添加路由 {destination_prefix} -> {gw} 失败：{stderr}"
            )));
        }
    }
    Ok(())
}

/// Deletes a BSD IPv4 route added by NetSplit.
pub fn delete_bsd_route(destination_prefix: &str, next_hop: &str) -> Result<(), SplitError> {
    let (ip, prefix) = assert_cidr(destination_prefix)?;
    let gw = assert_ipv4(next_hop)?.to_string();

    let output = if prefix == 32 {
        Command::new("/sbin/route")
            .args(["-n", "delete", "-host", &ip.to_string(), &gw])
            .output()
    } else {
        Command::new("/sbin/route")
            .args(["-n", "delete", "-net", destination_prefix, &gw])
            .output()
    }
    .map_err(|e| SplitError::Os(format!("执行 route delete 失败：{e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Ignore already-absent routes during cleanup/rollback.
        if !stderr.contains("not in table") {
            return Err(SplitError::Os(format!(
                "删除路由 {destination_prefix} 失败：{stderr}"
            )));
        }
    }
    Ok(())
}

/// Reorders macOS Network Service Order via `networksetup -ordernetworkservices`.
pub fn apply_service_order(services: &[String]) -> Result<(), SplitError> {
    if services.is_empty() {
        return Ok(());
    }
    let mut args = Vec::with_capacity(services.len() + 1);
    args.push("-ordernetworkservices".to_string());
    args.extend(services.iter().cloned());

    let output = Command::new("/usr/sbin/networksetup")
        .args(&args)
        .output()
        .map_err(|e| SplitError::Os(format!("执行 networksetup -ordernetworkservices 失败：{e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SplitError::Os(format!(
            "调整网络服务顺序失败：{stderr}"
        )));
    }
    Ok(())
}

/// Queries the outgoing interface BSD name selected by macOS for an IPv4 address.
pub fn route_get_interface(ip: &str) -> Option<String> {
    let out = Command::new("/sbin/route")
        .args(["-n", "get", ip])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("interface:") {
            let name = rest.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}
