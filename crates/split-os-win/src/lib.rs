#[cfg(windows)]
pub mod adapters;
#[cfg(windows)]
pub mod boot_id;
#[cfg(windows)]
pub mod engine;
#[cfg(windows)]
pub mod legacy;
#[cfg(windows)]
pub mod metrics;
#[cfg(windows)]
pub mod mutex;
#[cfg(windows)]
pub mod routes;
#[cfg(windows)]
pub mod watcher;

#[cfg(windows)]
pub use adapters::{list_adapters, read_readonly_snapshot};
#[cfg(windows)]
pub use boot_id::{get_boot_id, get_machine_name};
#[cfg(windows)]
pub use engine::{
    append_log, config_file_path, data_dir, log_file_path, state_file_path, WindowsSplitEngine,
};
#[cfg(windows)]
pub use legacy::{cleanup_legacy_state, legacy_state_exists, legacy_state_path};
#[cfg(windows)]
pub use routes::list_active_ipv4_routes;
#[cfg(windows)]
pub use watcher::{start_network_watcher, NetworkWatcherHandle};
