pub mod error;
pub mod models;
pub mod planner;
pub mod state;
pub mod validation;

pub use error::SplitError;
pub use models::*;
pub use planner::{compute_split_plan, detect_vpn_warnings, evaluate_staleness};
pub use state::{boot_ids_match, read_json_file, validate_state, write_json_atomic};
pub use validation::{
    assert_cidr, assert_gateway, assert_ipv4, canonicalize_subnet, cidrs_overlap, normalize_guid,
    normalize_ip_or_cidr, validate_exit_rules, validate_networks,
};
