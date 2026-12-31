use split_core::LegacyWinState;

#[test]
fn test_legacy_state_json_deserialization() {
    let raw = "\u{feff}{\r\n  \"Version\": 1,\r\n  \"Machine\": \"PC-TEST\",\r\n  \"BootId\": \"2026-12-31T00:00:00.0000000Z\",\r\n  \"InterfaceIndex\": 12,\r\n  \"InterfaceGuid\": \"{11111111-2222-3333-4444-555555555555}\",\r\n  \"OriginalMetric\": 25,\r\n  \"OriginalAutomaticMetric\": \"Enabled\",\r\n  \"AppliedMetric\": 5000,\r\n  \"MetricChanged\": true,\r\n  \"Routes\": [\r\n    {\r\n      \"DestinationPrefix\": \"172.16.0.0/16\",\r\n      \"InterfaceIndex\": 12,\r\n      \"NextHop\": \"192.168.191.254\",\r\n      \"RouteMetric\": 1\r\n    }\r\n  ],\r\n  \"WifiMetrics\": [\r\n    {\r\n      \"InterfaceIndex\": 5,\r\n      \"InterfaceGuid\": \"{AAAA1111-2222-3333-4444-555555555555}\",\r\n      \"OriginalMetric\": 30,\r\n      \"OriginalAutomaticMetric\": \"Enabled\",\r\n      \"AppliedMetric\": 40\r\n    }\r\n  ]\r\n}";
    let cleaned = raw.trim_start_matches('\u{feff}');
    let state: LegacyWinState = serde_json::from_str(cleaned).unwrap();
    assert_eq!(state.version, 1);
    assert_eq!(state.interface_index, 12);
    assert_eq!(state.routes.len(), 1);
    assert_eq!(state.wifi_metrics.len(), 1);
}

#[cfg(windows)]
#[test]
fn test_boot_id_non_empty() {
    let id = split_os_win::get_boot_id();
    assert!(id.ends_with('Z'));
}
