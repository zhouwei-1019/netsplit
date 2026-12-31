use chrono::{Duration, Utc};
use windows::Win32::System::SystemInformation::GetTickCount64;

/// Computes an ISO-8601 UTC boot timestamp matching `Win32_OperatingSystem.LastBootUpTime`
/// within the 5-second tolerance used by `split_core::boot_ids_match`.
pub fn get_boot_id() -> String {
    let uptime_ms = unsafe { GetTickCount64() } as i64;
    let boot = Utc::now() - Duration::milliseconds(uptime_ms);
    // Truncate sub-second noise so consecutive calls in the same boot match cleanly.
    boot.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn get_machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "UNKNOWN".to_string())
}
