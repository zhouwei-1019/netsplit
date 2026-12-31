use std::collections::HashMap;

use split_os_mac::{
    compute_target_service_order, is_mac_virtual_service, parse_boottime_sysctl,
    parse_bsd_netstat_dest, parse_ifconfig_interfaces, parse_netstat_routes,
    parse_networksetup_router, parse_service_order,
};

#[test]
fn test_parse_service_order() {
    let sample = r#"An asterisk (*) denotes that a network service is disabled.
(1) USB 10/100/1000 LAN
(Hardware Port: USB 10/100/1000 LAN, Device: en5)

(2) Wi-Fi
(Hardware Port: Wi-Fi, Device: en0)

(*) Thunderbolt Bridge
(Hardware Port: Thunderbolt Bridge, Device: bridge0)
"#;
    let services = parse_service_order(sample);
    assert_eq!(services.len(), 3);
    assert_eq!(services[0].service_name, "USB 10/100/1000 LAN");
    assert_eq!(services[0].bsd_device, "en5");
    assert!(services[0].enabled);
    assert_eq!(services[1].service_name, "Wi-Fi");
    assert_eq!(services[1].bsd_device, "en0");
    assert!(!services[2].enabled);
    assert!(is_mac_virtual_service(
        &services[2].service_name,
        &services[2].hardware_port,
        &services[2].bsd_device
    ));
}

#[test]
fn test_parse_ifconfig_interfaces() {
    let sample = r#"en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
	ether a4:83:e7:11:22:33
	inet 192.168.1.50 netmask 0xffffff00 broadcast 192.168.1.255
	status: active
en5: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
	inet 192.168.191.69 netmask 0xffffff00 broadcast 192.168.191.255
	status: active
utun3: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
	inet 198.18.0.1 --> 198.18.0.2 netmask 0xffff0000
	status: active
"#;
    let map = parse_ifconfig_interfaces(sample);
    assert_eq!(map["en0"].ipv4_addresses, vec!["192.168.1.50"]);
    assert!(map["en0"].status_up);
    assert_eq!(map["en5"].ipv4_addresses, vec!["192.168.191.69"]);
    assert!(is_mac_virtual_service("utun3", "Tunnel", "utun3"));
}

#[test]
fn test_parse_netstat_routes() {
    assert_eq!(parse_bsd_netstat_dest("default", "UGScg"), Some("0.0.0.0/0".to_string()));
    assert_eq!(parse_bsd_netstat_dest("172.16/16", "UGSc"), Some("172.16.0.0/16".to_string()));
    assert_eq!(parse_bsd_netstat_dest("10/8", "UGSc"), Some("10.0.0.0/8".to_string()));
    assert_eq!(parse_bsd_netstat_dest("192.168.1", "UCSc"), Some("192.168.1.0/24".to_string()));
    assert_eq!(parse_bsd_netstat_dest("172.16.1.10", "UGHSc"), Some("172.16.1.10/32".to_string()));

    let sample = r#"Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.1.1        UGScg                 en0
default            192.168.191.254    UGScIg                en5
172.16/16          192.168.191.254    UGSc                  en5
127                127.0.0.1          UCS                   lo0
"#;
    let mut alias_map = HashMap::new();
    alias_map.insert("en0".to_string(), (1, "Wi-Fi".to_string()));
    alias_map.insert("en5".to_string(), (2, "USB LAN".to_string()));
    let routes = parse_netstat_routes(sample, &alias_map);
    assert_eq!(routes.len(), 3);
    assert_eq!(routes[0].destination_prefix, "0.0.0.0/0");
    assert_eq!(routes[0].interface_alias, "Wi-Fi");
    assert_eq!(routes[2].destination_prefix, "172.16.0.0/16");
}

#[test]
fn test_router_and_boottime_and_service_order() {
    let info = "DHCP Configuration\nIP address: 192.168.191.69\nSubnet mask: 255.255.255.0\nRouter: 192.168.191.254\n";
    assert_eq!(parse_networksetup_router(info), Some("192.168.191.254".to_string()));

    let bt = "{ sec = 1735600000, usec = 123456 } Tue Dec 31 07:06:40 2024";
    assert!(parse_boottime_sysctl(bt).unwrap().ends_with('Z'));

    let current = vec![
        "Clash TUN".to_string(),
        "USB Dedicated".to_string(),
        "Wi-Fi".to_string(),
        "USB External".to_string(),
    ];
    let target = compute_target_service_order(
        &current,
        &["USB External".to_string()],
        &["Wi-Fi".to_string()],
        &["USB Dedicated".to_string()],
    );
    // Non-physical service ("Clash TUN") stays put; physical services reorder Wired -> Wi-Fi -> Dedicated.
    assert_eq!(
        target,
        vec!["Clash TUN", "USB External", "Wi-Fi", "USB Dedicated"]
    );
}
