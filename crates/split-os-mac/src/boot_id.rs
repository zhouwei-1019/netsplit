use std::process::Command;

use crate::parsers::parse_boottime_sysctl;

pub fn get_boot_id() -> String {
    if let Ok(out) = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.boottime"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(id) = parse_boottime_sysctl(&text) {
                return id;
            }
        }
    }
    "unknown-boot".to_string()
}

pub fn get_machine_name() -> String {
    if let Ok(out) = Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
    {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("HOSTNAME").unwrap_or_else(|_| "Mac".to_string())
}
