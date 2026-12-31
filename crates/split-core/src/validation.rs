use std::collections::HashSet;
use std::net::Ipv4Addr;

use crate::error::SplitError;
use crate::models::ExitRule;

/// Strict IPv4 validation matching corp.ps1::Assert-IPv4 (rejects leading zeros).
pub fn assert_ipv4(address: &str) -> Result<Ipv4Addr, SplitError> {
    let trimmed = address.trim();
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() != 4 {
        return Err(SplitError::Validation(format!("非法 IPv4 地址：{address}")));
    }
    let mut octets = [0u8; 4];
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 3 || !part.chars().all(|c| c.is_ascii_digit()) {
            return Err(SplitError::Validation(format!("非法 IPv4 地址：{address}")));
        }
        if part.len() > 1 && part.starts_with('0') {
            return Err(SplitError::Validation(format!("非法 IPv4 地址：{address}")));
        }
        let val: u16 = part
            .parse()
            .map_err(|_| SplitError::Validation(format!("非法 IPv4 地址：{address}")))?;
        if val > 255 {
            return Err(SplitError::Validation(format!("非法 IPv4 地址：{address}")));
        }
        octets[i] = val as u8;
    }
    Ok(Ipv4Addr::from(octets))
}

/// Validates a usable unicast IPv4 gateway address (disallows 0.x, 127.x, >=224.x).
pub fn assert_gateway(address: &str) -> Result<Ipv4Addr, SplitError> {
    let ip = assert_ipv4(address)?;
    let first = ip.octets()[0];
    if first == 0 || first == 127 || first >= 224 {
        return Err(SplitError::Validation(format!("不可用的网关：{address}")));
    }
    Ok(ip)
}

/// Validates a canonical IPv4 CIDR string (forbids `/0` and non-zero host bits).
pub fn assert_cidr(cidr: &str) -> Result<(Ipv4Addr, u8), SplitError> {
    let trimmed = cidr.trim();
    let (addr_str, prefix_str) = trimmed
        .split_once('/')
        .ok_or_else(|| SplitError::Validation(format!("非法 CIDR：{cidr}")))?;

    if prefix_str.is_empty()
        || !prefix_str.chars().all(|c| c.is_ascii_digit())
        || (prefix_str.len() > 1 && prefix_str.starts_with('0'))
    {
        return Err(SplitError::Validation(format!("非法 CIDR：{cidr}")));
    }

    let prefix: u8 = prefix_str
        .parse()
        .map_err(|_| SplitError::Validation(format!("非法 CIDR：{cidr}")))?;
    if prefix > 32 {
        return Err(SplitError::Validation(format!("非法 CIDR：{cidr}")));
    }

    let ip = assert_ipv4(addr_str)?;
    if prefix == 0 {
        return Err(SplitError::Validation(
            "不允许使用默认路由 /0 作为指定网段。".to_string(),
        ));
    }

    let ip_u32 = u32::from(ip);
    let mask = prefix_mask(prefix);
    if (ip_u32 & mask) != ip_u32 {
        return Err(SplitError::Validation(format!(
            "请填写规范网络地址，而不是主机地址：{cidr}"
        )));
    }

    Ok((ip, prefix))
}

fn prefix_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else if prefix >= 32 {
        u32::MAX
    } else {
        !0u32 << (32 - prefix)
    }
}

/// Masks host bits to zero and returns a canonical IPv4 CIDR string (`172.16.5.20`, 16 -> `172.16.0.0/16`).
pub fn canonicalize_subnet(ip_str: &str, prefix: u8) -> Result<String, SplitError> {
    if prefix == 0 || prefix > 32 {
        return Err(SplitError::Validation(format!(
            "子网前缀长度必须在 1~32 之间：/{prefix}"
        )));
    }
    let ip = assert_ipv4(ip_str)?;
    let net = Ipv4Addr::from(u32::from(ip) & prefix_mask(prefix));
    Ok(format!("{net}/{prefix}"))
}

/// Accepts either a single IPv4 address (auto-normalized to `/32`) or a canonical IPv4 CIDR.
pub fn normalize_ip_or_cidr(input: &str) -> Result<String, SplitError> {
    let trimmed = input.trim();
    if trimmed.contains('/') {
        let (ip, prefix) = assert_cidr(trimmed)?;
        Ok(format!("{ip}/{prefix}"))
    } else {
        let ip = assert_ipv4(trimmed)?;
        Ok(format!("{ip}/32"))
    }
}

/// Returns true if two valid IPv4 CIDR ranges share at least one IP address.
pub fn cidrs_overlap(a: &str, b: &str) -> bool {
    let (Ok((ip_a, pa)), Ok((ip_b, pb))) = (assert_cidr(a), assert_cidr(b)) else {
        return false;
    };
    let min_mask = prefix_mask(pa.min(pb));
    (u32::from(ip_a) & min_mask) == (u32::from(ip_b) & min_mask)
}

/// Validates and normalizes a non-empty, duplicate-free list of IPv4 / CIDR targets.
pub fn validate_networks(networks: &[String]) -> Result<Vec<String>, SplitError> {
    if networks.is_empty() {
        return Err(SplitError::Config(
            "指定 IP / 网段列表不能为空，请先添加需要分流的 IP 或网段。".to_string(),
        ));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(networks.len());
    for net in networks {
        let norm = normalize_ip_or_cidr(net)?;
        if !seen.insert(norm.clone()) {
            return Err(SplitError::Validation(format!(
                "指定 IP / 网段中存在重复项：{norm}"
            )));
        }
        out.push(norm);
    }
    Ok(out)
}

/// Validates multi-adapter exit rules:
/// - Rejects duplicate adapters (same GUID or same alias).
/// - Normalizes targets (`bare IP -> /32`) and rejects duplicates within the same adapter.
/// - Strictly rejects ANY overlapping/duplicate IP or CIDR across DIFFERENT adapters.
pub fn validate_exit_rules(rules: &[ExitRule]) -> Result<Vec<ExitRule>, SplitError> {
    let mut seen_guids = HashSet::new();
    let mut seen_aliases = HashSet::new();
    let mut normalized_rules = Vec::with_capacity(rules.len());
    let mut assigned_targets: Vec<(String, String)> = Vec::new(); // (target, adapter_label)

    for rule in rules {
        let guid = rule
            .interface_guid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let alias = rule.interface_alias.trim().to_string();
        if guid.is_none() && alias.is_empty() {
            return Err(SplitError::Config(
                "存在未指定网卡的出口规则，请重新勾选物理网卡。".to_string(),
            ));
        }

        if let Some(ref g) = guid {
            let norm_g = normalize_guid(g);
            if !seen_guids.insert(norm_g) {
                return Err(SplitError::Conflict(format!(
                    "网卡「{alias}」被重复添加了多次。"
                )));
            }
        } else if !seen_aliases.insert(alias.clone()) {
            return Err(SplitError::Conflict(format!(
                "网卡「{alias}」被重复添加了多次。"
            )));
        }

        let label = if !alias.is_empty() {
            alias.clone()
        } else {
            guid.clone().unwrap_or_default()
        };

        let gw_override = rule
            .gateway_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(ref gw) = gw_override {
            assert_gateway(gw)?;
        }

        let mut seen_local = HashSet::new();
        let mut norm_targets = Vec::with_capacity(rule.targets.len());
        for raw in &rule.targets {
            let norm = normalize_ip_or_cidr(raw)?;
            if !seen_local.insert(norm.clone()) {
                return Err(SplitError::Validation(format!(
                    "网卡「{label}」中存在重复的 IP / 网段：{norm}"
                )));
            }
            for (prev_target, prev_adapter) in &assigned_targets {
                if cidrs_overlap(&norm, prev_target) {
                    return Err(SplitError::Conflict(format!(
                        "IP/网段冲突：「{norm}」（网卡 {label}）与「{prev_target}」（网卡 {prev_adapter}）存在地址重叠，不同出口不能配置冲突的 IP 或网段。"
                    )));
                }
            }
            norm_targets.push(norm);
        }

        for t in &norm_targets {
            assigned_targets.push((t.clone(), label.clone()));
        }

        normalized_rules.push(ExitRule {
            interface_guid: guid,
            interface_alias: alias,
            gateway_override: gw_override,
            targets: norm_targets,
        });
    }

    Ok(normalized_rules)
}

/// Normalizes Windows GUID strings for case-insensitive comparison with or without braces.
pub fn normalize_guid(guid: &str) -> String {
    guid.trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_ascii_lowercase()
}

/// Parses an IPv4 CIDR string to `(network_u32, mask_u32)` for containment checks.
pub fn cidr_to_range(cidr: &str) -> Option<(u32, u32)> {
    let (ip, prefix) = assert_cidr(cidr).ok()?;
    Some((u32::from(ip), prefix_mask(prefix)))
}

pub fn ip_in_cidr(ip: Ipv4Addr, cidr: &str) -> bool {
    if let Some((net, mask)) = cidr_to_range(cidr) {
        (u32::from(ip) & mask) == net
    } else {
        false
    }
}
