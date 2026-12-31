use std::collections::HashSet;
use std::fs;
use std::path::Path;

use chrono::DateTime;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::SplitError;
use crate::models::SplitState;
use crate::validation::{assert_cidr, assert_ipv4};

/// Atomically writes JSON to `path` by writing to a sibling `.tmp` file then renaming.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), SplitError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("json")
    ));
    let content = serde_json::to_string_pretty(value)?;
    fs::write(&tmp_path, content.as_bytes())?;

    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp_path, path).map_err(|_| SplitError::Io(err.to_string()))?;
        } else {
            return Err(SplitError::Io(err.to_string()));
        }
    }
    Ok(())
}

pub fn read_json_file<T: DeserializeOwned>(path: &Path) -> Result<T, SplitError> {
    let raw = fs::read_to_string(path)?;
    let cleaned = raw.trim_start_matches('\u{feff}');
    let parsed = serde_json::from_str(cleaned)?;
    Ok(parsed)
}

/// Validates a loaded `SplitState` (supports both v1 single-adapter and v2 multi-adapter schemas).
pub fn validate_state(state: &SplitState, machine_name: &str) -> Result<(), SplitError> {
    if state.version != 1 && state.version != 2 {
        return Err(SplitError::State(format!(
            "状态文件版本不匹配（期望 1 或 2，实际 {}）。",
            state.version
        )));
    }
    if !state.machine.eq_ignore_ascii_case(machine_name) {
        return Err(SplitError::State(format!(
            "状态文件所属电脑不匹配（文件：{}，当前：{machine_name}）。",
            state.machine
        )));
    }
    let allowed_indices: HashSet<u32> = state
        .effective_dedicated_adapters()
        .into_iter()
        .map(|d| d.interface_index)
        .collect();
    for route in &state.routes {
        assert_cidr(&route.destination_prefix)?;
        assert_ipv4(&route.next_hop)?;
        if route.route_metric != 1 || !allowed_indices.contains(&route.interface_index) {
            return Err(SplitError::State(format!(
                "状态文件中的路由记录异常：{}",
                route.destination_prefix
            )));
        }
    }
    Ok(())
}

/// Compares two ISO-8601 UTC BootId strings with a 5-second tolerance.
pub fn boot_ids_match(a: &str, b: &str) -> bool {
    let ta = a.trim();
    let tb = b.trim();
    if ta.is_empty() || tb.is_empty() {
        return false;
    }
    if ta == tb {
        return true;
    }
    if let (Ok(da), Ok(db)) = (
        DateTime::parse_from_rfc3339(ta),
        DateTime::parse_from_rfc3339(tb),
    ) {
        return (da.timestamp() - db.timestamp()).abs() <= 5;
    }
    false
}
