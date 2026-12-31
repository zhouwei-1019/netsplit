pub mod parsers;

#[cfg(target_os = "macos")]
pub mod adapters;
#[cfg(target_os = "macos")]
pub mod boot_id;
#[cfg(target_os = "macos")]
pub mod engine;
#[cfg(target_os = "macos")]
pub mod mutex;
#[cfg(target_os = "macos")]
pub mod routes;
#[cfg(target_os = "macos")]
pub mod watcher;

#[cfg(target_os = "macos")]
pub use adapters::{list_adapters_and_routes, read_readonly_snapshot};
#[cfg(target_os = "macos")]
pub use boot_id::{get_boot_id, get_machine_name};
#[cfg(target_os = "macos")]
pub use engine::{
    append_log, config_file_path, data_dir, log_file_path, state_file_path, MacSplitEngine,
};
#[cfg(target_os = "macos")]
pub use watcher::{start_network_watcher, NetworkWatcherHandle};

pub use parsers::{
    compute_target_service_order, is_mac_virtual_service, parse_boottime_sysctl,
    parse_bsd_netstat_dest, parse_ifconfig_interfaces, parse_netstat_routes,
    parse_networksetup_router, parse_service_order, IfconfigEntry, MacNetworkService, MacRouteRow,
};
