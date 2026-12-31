use split_core::{
    assert_cidr, assert_gateway, assert_ipv4, boot_ids_match, canonicalize_subnet, cidrs_overlap,
    compute_split_plan, evaluate_staleness, normalize_ip_or_cidr, validate_exit_rules,
    validate_networks, validate_state, ActiveRoute, AdapterInfo, DedicatedAdapterState, ExitRule,
    LegacyConfigJson, LocalConfig, ProbeConfig, RulesFile, SplitState,
};

fn sample_adapters() -> Vec<AdapterInfo> {
    vec![
        AdapterInfo {
            name: "以太网 3".to_string(),
            description: "USB GbE".to_string(),
            interface_index: 1,
            interface_guid: "{AAAA1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1001,
            status_up: true,
            hardware_interface: true,
            is_wifi: false,
            is_virtual: false,
            ipv4_addresses: vec!["192.168.191.67".to_string()],
            ipv4_gateways: vec!["192.168.191.254".to_string()],
            interface_metric: 25,
            automatic_metric: true,
            connected: true,
        },
        AdapterInfo {
            name: "Ethernet".to_string(),
            description: "Realtek PCIe".to_string(),
            interface_index: 2,
            interface_guid: "{BBBB1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1002,
            status_up: true,
            hardware_interface: true,
            is_wifi: false,
            is_virtual: false,
            ipv4_addresses: vec!["192.168.1.100".to_string()],
            ipv4_gateways: vec!["192.168.1.1".to_string()],
            interface_metric: 25,
            automatic_metric: true,
            connected: true,
        },
        AdapterInfo {
            name: "WLAN".to_string(),
            description: "Intel Wi-Fi 6".to_string(),
            interface_index: 3,
            interface_guid: "{CCCC1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1003,
            status_up: true,
            hardware_interface: true,
            is_wifi: true,
            is_virtual: false,
            ipv4_addresses: vec!["192.168.1.101".to_string()],
            ipv4_gateways: vec!["192.168.1.1".to_string()],
            interface_metric: 25,
            automatic_metric: true,
            connected: true,
        },
        AdapterInfo {
            name: "TAP".to_string(),
            description: "TAP-Windows Adapter V9".to_string(),
            interface_index: 4,
            interface_guid: "{DDDD1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1004,
            status_up: true,
            hardware_interface: false,
            is_wifi: false,
            is_virtual: true,
            ipv4_addresses: vec!["10.160.0.2".to_string()],
            ipv4_gateways: vec![],
            interface_metric: 5,
            automatic_metric: false,
            connected: true,
        },
        AdapterInfo {
            name: "以太网 4".to_string(),
            description: "USB GbE #2".to_string(),
            interface_index: 5,
            interface_guid: "{EEEE1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1005,
            status_up: true,
            hardware_interface: true,
            is_wifi: false,
            is_virtual: false,
            ipv4_addresses: vec!["192.168.2.10".to_string()],
            ipv4_gateways: vec!["192.168.2.1".to_string()],
            interface_metric: 30,
            automatic_metric: true,
            connected: true,
        },
    ]
}

fn sample_routes() -> Vec<ActiveRoute> {
    vec![
        ActiveRoute {
            destination_prefix: "0.0.0.0/0".to_string(),
            interface_index: 1,
            interface_alias: "以太网 3".to_string(),
            next_hop: "192.168.191.254".to_string(),
            route_metric: 5,
        },
        ActiveRoute {
            destination_prefix: "0.0.0.0/0".to_string(),
            interface_index: 2,
            interface_alias: "Ethernet".to_string(),
            next_hop: "192.168.1.1".to_string(),
            route_metric: 5,
        },
        ActiveRoute {
            destination_prefix: "0.0.0.0/0".to_string(),
            interface_index: 3,
            interface_alias: "WLAN".to_string(),
            next_hop: "192.168.1.1".to_string(),
            route_metric: 5,
        },
        ActiveRoute {
            destination_prefix: "10.160.0.0/16".to_string(),
            interface_index: 4,
            interface_alias: "TAP".to_string(),
            next_hop: "0.0.0.0".to_string(),
            route_metric: 5,
        },
        ActiveRoute {
            destination_prefix: "0.0.0.0/0".to_string(),
            interface_index: 5,
            interface_alias: "以太网 4".to_string(),
            next_hop: "192.168.2.1".to_string(),
            route_metric: 5,
        },
    ]
}

fn sample_config() -> LocalConfig {
    LocalConfig {
        exit_rules: vec![ExitRule {
            interface_guid: Some("{AAAA1111-2222-3333-4444-555566667777}".to_string()),
            interface_alias: "以太网 3".to_string(),
            gateway_override: None,
            targets: vec!["172.16.0.0/16".to_string(), "172.28.0.0/16".to_string()],
        }],
        ..Default::default()
    }
}

#[test]
fn test_validation_and_canonical_subnet() {
    assert!(assert_ipv4("172.16.0.1").is_ok());
    assert!(assert_ipv4("192.168.01.1").is_err());
    assert!(assert_ipv4("256.0.0.1").is_err());
    assert!(assert_gateway("0.0.0.1").is_err());
    assert!(assert_gateway("127.0.0.1").is_err());
    assert!(assert_gateway("224.0.0.1").is_err());
    assert!(assert_gateway("192.168.191.254").is_ok());

    assert!(assert_cidr("172.16.0.0/16").is_ok());
    assert!(assert_cidr("0.0.0.0/0").is_err());
    assert!(assert_cidr("172.16.0.1/16").is_err());
    assert_eq!(canonicalize_subnet("172.16.5.20", 16).unwrap(), "172.16.0.0/16");
    assert_eq!(canonicalize_subnet("10.20.30.40", 24).unwrap(), "10.20.30.0/24");

    assert_eq!(normalize_ip_or_cidr("172.16.1.10").unwrap(), "172.16.1.10/32");
    assert!(validate_networks(&["172.16.1.10".into(), "172.16.1.10/32".into()]).is_err());

    assert!(cidrs_overlap("172.16.0.0/16", "172.16.1.10/32"));
    assert!(cidrs_overlap("10.0.0.0/8", "10.20.0.0/16"));
    assert!(!cidrs_overlap("172.16.0.0/16", "172.28.0.0/16"));
}

#[test]
fn test_cross_adapter_overlap_rejected() {
    let rules = vec![
        ExitRule {
            interface_guid: Some("{AAAA1111-2222-3333-4444-555566667777}".to_string()),
            interface_alias: "以太网 3".to_string(),
            gateway_override: None,
            targets: vec!["172.16.0.0/16".to_string()],
        },
        ExitRule {
            interface_guid: Some("{EEEE1111-2222-3333-4444-555566667777}".to_string()),
            interface_alias: "以太网 4".to_string(),
            gateway_override: None,
            targets: vec!["172.16.1.10".to_string()],
        },
    ];
    let err = validate_exit_rules(&rules).unwrap_err();
    assert!(err.to_string().contains("冲突"));
    assert!(err.to_string().contains("以太网 3"));
    assert!(err.to_string().contains("以太网 4"));
}

#[test]
fn test_multi_adapter_plan_and_three_tier_metrics() {
    let cfg = LocalConfig {
        exit_rules: vec![
            ExitRule {
                interface_guid: Some("{AAAA1111-2222-3333-4444-555566667777}".to_string()),
                interface_alias: "以太网 3".to_string(),
                gateway_override: None,
                targets: vec!["172.16.0.0/16".to_string()],
            },
            ExitRule {
                interface_guid: Some("{EEEE1111-2222-3333-4444-555566667777}".to_string()),
                interface_alias: "以太网 4".to_string(),
                gateway_override: None,
                targets: vec!["192.168.88.10".to_string()],
            },
        ],
        ..Default::default()
    };
    let plan = compute_split_plan(&cfg, &sample_adapters(), &sample_routes()).unwrap();
    assert_eq!(plan.dedicated.len(), 2);
    assert!(plan.dedicated.iter().all(|d| d.target_metric >= 5000));
    assert_eq!(plan.external.alias, "Ethernet");
    assert_eq!(plan.backup_externals.len(), 1);
    assert_eq!(plan.backup_externals[0].alias, "WLAN");
    assert_eq!(plan.wifi_metrics.len(), 1);
    assert!(plan.wifi_metrics[0].applied_metric > 25 && plan.wifi_metrics[0].applied_metric <= 4900);
    assert_eq!(plan.routes_to_add.len(), 2);
}

#[test]
fn test_multiple_unselected_wired_fallback_chain() {
    // Only 以太网 3 selected -> Ethernet (score 30) and 以太网 4 (score 35) are both unselected wired, plus WLAN.
    let plan = compute_split_plan(&sample_config(), &sample_adapters(), &sample_routes()).unwrap();
    assert_eq!(plan.external.alias, "Ethernet");
    assert_eq!(plan.backup_externals.len(), 2);
    assert_eq!(plan.backup_externals[0].alias, "以太网 4");
    assert_eq!(plan.backup_externals[1].alias, "WLAN");
}

#[test]
fn test_wifi_fallback_when_all_unselected_wired_down() {
    let mut adapters = sample_adapters();
    adapters[1].status_up = false; // Ethernet down
    adapters[4].status_up = false; // 以太网 4 down
    let plan = compute_split_plan(&sample_config(), &adapters, &sample_routes()).unwrap();
    assert_eq!(plan.external.alias, "WLAN");
    assert!(plan.external.is_wifi);
    assert!(plan.backup_externals.is_empty());
    assert!(plan.wifi_metrics.is_empty());
}

#[test]
fn test_virtual_adapter_rejected_as_dedicated_exit() {
    let cfg = LocalConfig {
        exit_rules: vec![ExitRule {
            interface_guid: Some("{DDDD1111-2222-3333-4444-555566667777}".to_string()),
            interface_alias: "TAP".to_string(),
            gateway_override: Some("10.160.0.1".to_string()),
            targets: vec!["10.160.0.0/16".to_string()],
        }],
        ..Default::default()
    };
    let err = compute_split_plan(&cfg, &sample_adapters(), &sample_routes()).unwrap_err();
    assert!(err.to_string().contains("虚拟网卡"));
}

#[test]
fn test_missing_unselected_external_fails() {
    let mut adapters = sample_adapters();
    adapters[1].status_up = false;
    adapters[2].status_up = false;
    adapters[4].status_up = false;
    let err = compute_split_plan(&sample_config(), &adapters, &sample_routes()).unwrap_err();
    assert!(err.to_string().contains("其余物理"));
}

#[test]
fn test_vpn_tun_default_route_warning() {
    let mut routes = sample_routes();
    routes.push(ActiveRoute {
        destination_prefix: "0.0.0.0/0".to_string(),
        interface_index: 4,
        interface_alias: "TAP".to_string(),
        next_hop: "10.160.0.1".to_string(),
        route_metric: 0,
    });
    let plan = compute_split_plan(&sample_config(), &sample_adapters(), &routes).unwrap();
    assert_eq!(plan.vpn_warnings.len(), 1);
    assert!(plan.vpn_warnings[0].message.contains("TAP"));
}

#[test]
fn test_staleness_and_v2_state_validation() {
    let adapters = sample_adapters();
    let routes = sample_routes();
    let state = SplitState {
        version: 2,
        machine: "PC1".to_string(),
        boot_id: "2026-12-31T00:00:00Z".to_string(),
        dedicated_adapters: vec![DedicatedAdapterState {
            interface_index: 1,
            interface_guid: "{aaaa1111-2222-3333-4444-555566667777}".to_string(),
            interface_luid: 1001,
            interface_alias: "以太网 3".to_string(),
            gateway: "192.168.191.254".to_string(),
            original_metric: 25,
            original_automatic_metric: true,
            applied_metric: 5000,
            metric_changed: true,
        }],
        interface_index: 0,
        interface_guid: String::new(),
        interface_luid: 0,
        interface_alias: String::new(),
        gateway: String::new(),
        original_metric: 0,
        original_automatic_metric: true,
        applied_metric: 0,
        metric_changed: false,
        external_alias: "Ethernet".to_string(),
        external_interface_index: 2,
        external_is_wifi: false,
        backup_externals: vec!["以太网 4".to_string(), "WLAN".to_string()],
        routes: vec![],
        wifi_metrics: vec![],
        original_service_order: vec![],
        applied_service_order: vec![],
        applied_at: "2026-12-31T01:00:00Z".to_string(),
    };

    assert!(validate_state(&state, "PC1").is_ok());
    assert!(evaluate_staleness(&state, &sample_config(), &adapters, &routes, "2026-12-31T02:00:00Z").is_some());
    assert!(boot_ids_match("2026-12-31T00:00:00.0000000Z", "2026-12-31T00:00:01.000Z"));
}

#[test]
fn test_legacy_config_and_rules_file() {
    let raw = r#"{
        "InterfaceAlias": "以太网 3",
        "Gateway": "",
        "Networks": ["172.16.0.0/16", "172.28.0.0/16"]
    }"#;
    let legacy: LegacyConfigJson = serde_json::from_str(raw).unwrap();
    let cfg = legacy.into_local_config(None).unwrap();
    assert_eq!(cfg.exit_rules.len(), 1);
    assert_eq!(cfg.exit_rules[0].interface_alias, "以太网 3");
    assert_eq!(cfg.exit_rules[0].targets.len(), 2);

    let rules = RulesFile {
        schema_version: 2,
        name: "示例规则".to_string(),
        networks: vec!["10.20.0.0/16".to_string()],
        groups: vec![],
        probes: ProbeConfig {
            internal: vec![],
            external: vec!["223.5.5.5:53".to_string()],
        },
    };
    let mut cfg2 = LocalConfig::default();
    cfg2.apply_rules(&rules).unwrap();
    assert_eq!(cfg2.networks, vec!["10.20.0.0/16"]);
}
