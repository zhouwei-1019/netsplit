use std::fs;
use std::path::PathBuf;

use split_core::{
    boot_ids_match, normalize_guid, read_json_file, LegacyWinState, SplitError,
};

use crate::adapters::list_adapters;
use crate::boot_id::{get_boot_id, get_machine_name};
use crate::metrics::{get_ipv4_interface_metric, set_ipv4_interface_metric};
use crate::routes::delete_active_ipv4_route_checked;

pub fn legacy_state_path() -> PathBuf {
    let program_data =
        std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
    PathBuf::from(program_data)
        .join("CorpSplitWindows")
        .join("state.json")
}

pub fn legacy_state_exists() -> bool {
    legacy_state_path().exists()
}

/// Safely rolls back and removes `%ProgramData%\CorpSplitWindows\state.json`
/// written by the legacy `corp.ps1` PowerShell script.
pub fn cleanup_legacy_state() -> Result<String, SplitError> {
    let path = legacy_state_path();
    if !path.exists() {
        return Ok("未发现旧版脚本分流记录。".to_string());
    }

    let state: LegacyWinState = read_json_file(&path)?;
    let machine = get_machine_name();
    if state.version != 1 || !state.machine.eq_ignore_ascii_case(&machine) {
        return Err(SplitError::State(
            "旧版状态文件版本或电脑名称不匹配，已保留以便人工检查。".to_string(),
        ));
    }

    let current_boot = get_boot_id();
    if !boot_ids_match(&state.boot_id, &current_boot) {
        fs::remove_file(&path)?;
        return Ok("电脑已重启，旧版脚本临时分流已失效，记录已安全清理。".to_string());
    }

    let adapters = list_adapters()?;
    let target_guid = normalize_guid(&state.interface_guid);
    let internal = adapters
        .iter()
        .find(|a| {
            normalize_guid(&a.interface_guid) == target_guid
                && a.interface_index == state.interface_index
        })
        .ok_or_else(|| {
            SplitError::State(
                "旧版记录对应的网卡不可用或编号已改变，请重新插入原网卡后再清理；状态文件已保留。"
                    .to_string(),
            )
        })?;

    for route in &state.routes {
        delete_active_ipv4_route_checked(
            route.interface_index,
            &route.destination_prefix,
            &route.next_hop,
            route.route_metric,
        )?;
    }

    if state.metric_changed {
        let cur = get_ipv4_interface_metric(internal.interface_luid)?;
        let orig_auto = state.original_automatic_metric.eq_ignore_ascii_case("Enabled");
        if !cur.automatic_metric && cur.metric == state.applied_metric {
            set_ipv4_interface_metric(internal.interface_luid, orig_auto, state.original_metric)?;
        } else if cur.automatic_metric != orig_auto
            || (!orig_auto && cur.metric != state.original_metric)
        {
            return Err(SplitError::ExternalModified(
                "旧版记录的指定网卡优先级已被其他程序更改，未覆盖；状态文件已保留。".to_string(),
            ));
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
                SplitError::State("旧版记录中的 Wi-Fi 网卡不可用，恢复记录已保留。".to_string())
            })?;
        let cur = get_ipv4_interface_metric(wifi.interface_luid)?;
        let orig_auto = rec.original_automatic_metric.eq_ignore_ascii_case("Enabled");
        if !cur.automatic_metric && cur.metric == rec.applied_metric {
            set_ipv4_interface_metric(wifi.interface_luid, orig_auto, rec.original_metric)?;
        } else if cur.automatic_metric != orig_auto
            || (!orig_auto && cur.metric != rec.original_metric)
        {
            return Err(SplitError::ExternalModified(
                "旧版记录的 Wi-Fi 优先级已被其他程序更改，恢复记录已保留。".to_string(),
            ));
        }
    }

    fs::remove_file(&path)?;
    Ok("已安全回滚并清理旧版分流脚本的记录。".to_string())
}
