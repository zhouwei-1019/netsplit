use serde::{Deserialize, Serialize};

use crate::error::SplitError;
use crate::validation::{assert_gateway, validate_exit_rules, validate_networks};

pub const CURRENT_SCHEMA_VERSION: u32 = 2;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProbeConfig {
    #[serde(default)]
    pub internal: Vec<String>,
    #[serde(default)]
    pub external: Vec<String>,
}

/// One dedicated physical adapter exit rule (its own targets and optional gateway override).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExitRule {
    #[serde(default)]
    pub interface_guid: Option<String>,
    #[serde(default)]
    pub interface_alias: String,
    #[serde(default)]
    pub gateway_override: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
}

impl ExitRule {
    pub fn normalized_gateway_override(&self) -> Option<String> {
        self.gateway_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    pub fn normalized_guid(&self) -> Option<String> {
        self.interface_guid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleGroup {
    pub name: String,
    pub targets: Vec<String>,
}

/// Cross-platform shareable rules file (contains NO machine-specific NIC identifiers).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RulesFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub networks: Vec<String>,
    #[serde(default)]
    pub groups: Vec<RuleGroup>,
    #[serde(default)]
    pub probes: ProbeConfig,
}

impl RulesFile {
    pub fn validate(&self) -> Result<(), SplitError> {
        if self.name.trim().is_empty() {
            return Err(SplitError::Config("规则名称不能为空。".to_string()));
        }
        if !self.groups.is_empty() {
            let mut combined = Vec::new();
            for g in &self.groups {
                combined.extend(g.targets.iter().cloned());
            }
            validate_networks(&combined)?;
        } else {
            validate_networks(&self.networks)?;
        }
        Ok(())
    }
}

/// Machine-local configuration stored on disk (v2 supports multiple dedicated adapters).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub rule_name: String,
    /// Multi-adapter dedicated exit rules (v2 primary field).
    #[serde(default)]
    pub exit_rules: Vec<ExitRule>,
    // Legacy v1 single-adapter fields kept for transparent migration.
    #[serde(default)]
    pub networks: Vec<String>,
    #[serde(default)]
    pub internal_interface_guid: Option<String>,
    #[serde(default)]
    pub internal_interface_alias: String,
    #[serde(default)]
    pub gateway_override: Option<String>,
    #[serde(default)]
    pub probes: ProbeConfig,
    #[serde(default = "default_true")]
    pub notify_on_change: bool,
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default)]
    pub auto_apply_on_boot: bool,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            rule_name: String::new(),
            exit_rules: Vec::new(),
            networks: Vec::new(),
            internal_interface_guid: None,
            internal_interface_alias: String::new(),
            gateway_override: None,
            probes: ProbeConfig {
                internal: Vec::new(),
                external: vec!["223.5.5.5:53".to_string()],
            },
            notify_on_change: true,
            auto_start: true,
            auto_apply_on_boot: false,
        }
    }
}

impl LocalConfig {
    /// Returns the effective multi-adapter rules, transparently converting v1 fields if needed.
    pub fn effective_exit_rules(&self) -> Vec<ExitRule> {
        if !self.exit_rules.is_empty() {
            return self.exit_rules.clone();
        }
        let has_legacy_nic = self
            .internal_interface_guid
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || !self.internal_interface_alias.trim().is_empty();
        if has_legacy_nic || !self.networks.is_empty() {
            vec![ExitRule {
                interface_guid: self.normalized_guid(),
                interface_alias: self.internal_interface_alias.trim().to_string(),
                gateway_override: self.normalized_gateway_override(),
                targets: self.networks.clone(),
            }]
        } else {
            Vec::new()
        }
    }

    /// Migrates v1 single-adapter fields into `exit_rules` and bumps `schema_version` to 2.
    pub fn migrate_in_place(&mut self) {
        if self.exit_rules.is_empty() {
            let eff = self.effective_exit_rules();
            if !eff.is_empty() {
                self.exit_rules = eff;
            }
        }
        self.schema_version = CURRENT_SCHEMA_VERSION;
        // Keep `networks` synced as a flat summary for read-only route display compatibility.
        self.networks = self.all_targets();
        if let Some(first) = self.exit_rules.first() {
            self.internal_interface_guid = first.interface_guid.clone();
            self.internal_interface_alias = first.interface_alias.clone();
            self.gateway_override = first.gateway_override.clone();
        } else {
            self.internal_interface_guid = None;
            self.internal_interface_alias.clear();
            self.gateway_override = None;
        }
    }

    pub fn all_targets(&self) -> Vec<String> {
        if !self.exit_rules.is_empty() {
            self.exit_rules
                .iter()
                .flat_map(|r| r.targets.iter().cloned())
                .collect()
        } else {
            self.networks.clone()
        }
    }

    pub fn validate_for_plan(&self) -> Result<Vec<ExitRule>, SplitError> {
        let rules = self.effective_exit_rules();
        if rules.is_empty() {
            return Err(SplitError::Config(
                "尚未选择指定流量出口网卡，请先勾选至少一张物理网卡。".to_string(),
            ));
        }
        let validated = validate_exit_rules(&rules)?;
        let active_rules: Vec<ExitRule> = validated
            .into_iter()
            .filter(|r| !r.targets.is_empty())
            .collect();
        if active_rules.is_empty() {
            return Err(SplitError::Config(
                "请先为已勾选的网卡添加至少一个 IP 或网段。".to_string(),
            ));
        }
        Ok(active_rules)
    }

    pub fn to_rules_file(&self) -> RulesFile {
        let eff = self.effective_exit_rules();
        let groups: Vec<RuleGroup> = eff
            .iter()
            .filter(|r| !r.targets.is_empty())
            .map(|r| RuleGroup {
                name: if r.interface_alias.trim().is_empty() {
                    "出口规则组".to_string()
                } else {
                    r.interface_alias.clone()
                },
                targets: r.targets.clone(),
            })
            .collect();
        let flat: Vec<String> = eff
            .iter()
            .flat_map(|r| r.targets.iter().cloned())
            .collect();
        RulesFile {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: if self.rule_name.trim().is_empty() {
                "网络出口分流规则".to_string()
            } else {
                self.rule_name.clone()
            },
            networks: flat,
            groups,
            probes: self.probes.clone(),
        }
    }

    pub fn apply_rules(&mut self, rules: &RulesFile) -> Result<(), SplitError> {
        rules.validate()?;
        self.rule_name = rules.name.trim().to_string();
        let flat: Vec<String> = if !rules.groups.is_empty() {
            rules
                .groups
                .iter()
                .flat_map(|g| g.targets.iter().cloned())
                .collect()
        } else {
            rules.networks.iter().map(|s| s.trim().to_string()).collect()
        };
        let norm = validate_networks(&flat)?;
        self.networks = norm.clone();
        if let Some(first) = self.exit_rules.first_mut() {
            first.targets = norm;
        }
        self.probes = rules.probes.clone();
        Ok(())
    }

    pub fn normalized_gateway_override(&self) -> Option<String> {
        self.gateway_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    pub fn normalized_guid(&self) -> Option<String> {
        self.internal_interface_guid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }
}

/// Legacy `network-windows/config.json` format (PascalCase).
#[derive(Debug, Clone, Deserialize)]
pub struct LegacyConfigJson {
    #[serde(rename = "InterfaceAlias")]
    pub interface_alias: String,
    #[serde(rename = "Gateway", default)]
    pub gateway: String,
    #[serde(rename = "Networks")]
    pub networks: Vec<String>,
}

impl LegacyConfigJson {
    pub fn into_local_config(self, existing: Option<&LocalConfig>) -> Result<LocalConfig, SplitError> {
        if self.interface_alias.trim().is_empty() {
            return Err(SplitError::Config("旧配置缺少 InterfaceAlias。".to_string()));
        }
        let networks = validate_networks(&self.networks)?;
        let gw = self.gateway.trim();
        let gateway_override = if gw.is_empty() {
            None
        } else {
            assert_gateway(gw)?;
            Some(gw.to_string())
        };
        let mut cfg = existing.cloned().unwrap_or_default();
        cfg.rule_name = if cfg.rule_name.is_empty() {
            "从旧版配置导入".to_string()
        } else {
            cfg.rule_name
        };
        cfg.exit_rules = vec![ExitRule {
            interface_guid: None,
            interface_alias: self.interface_alias.trim().to_string(),
            gateway_override: gateway_override.clone(),
            targets: networks.clone(),
        }];
        cfg.migrate_in_place();
        Ok(cfg)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInfo {
    pub name: String,
    pub description: String,
    pub interface_index: u32,
    pub interface_guid: String,
    pub interface_luid: u64,
    pub status_up: bool,
    pub hardware_interface: bool,
    pub is_wifi: bool,
    pub is_virtual: bool,
    pub ipv4_addresses: Vec<String>,
    pub ipv4_gateways: Vec<String>,
    pub interface_metric: u32,
    pub automatic_metric: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRoute {
    pub destination_prefix: String,
    pub interface_index: u32,
    pub interface_alias: String,
    pub next_hop: String,
    pub route_metric: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RouteRecord {
    pub destination_prefix: String,
    pub interface_index: u32,
    pub interface_luid: u64,
    pub next_hop: String,
    pub route_metric: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WifiMetricRecord {
    pub interface_index: u32,
    pub interface_guid: String,
    pub interface_luid: u64,
    pub interface_alias: String,
    pub original_metric: u32,
    pub original_automatic_metric: bool,
    pub applied_metric: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DedicatedAdapterState {
    pub interface_index: u32,
    pub interface_guid: String,
    pub interface_luid: u64,
    pub interface_alias: String,
    pub gateway: String,
    pub original_metric: u32,
    pub original_automatic_metric: bool,
    pub applied_metric: u32,
    pub metric_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SplitState {
    pub version: u32,
    pub machine: String,
    pub boot_id: String,
    /// Multi-adapter state (v2 primary).
    #[serde(default)]
    pub dedicated_adapters: Vec<DedicatedAdapterState>,
    // Legacy v1 single-adapter fields kept so existing v1 state.json rolls back safely.
    #[serde(default)]
    pub interface_index: u32,
    #[serde(default)]
    pub interface_guid: String,
    #[serde(default)]
    pub interface_luid: u64,
    #[serde(default)]
    pub interface_alias: String,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub original_metric: u32,
    #[serde(default)]
    pub original_automatic_metric: bool,
    #[serde(default)]
    pub applied_metric: u32,
    #[serde(default)]
    pub metric_changed: bool,
    pub external_alias: String,
    pub external_interface_index: u32,
    pub external_is_wifi: bool,
    #[serde(default)]
    pub backup_externals: Vec<String>,
    pub routes: Vec<RouteRecord>,
    #[serde(default)]
    pub wifi_metrics: Vec<WifiMetricRecord>,
    /// macOS Network Service Order snapshot for safe rollback (including after reboot).
    #[serde(default)]
    pub original_service_order: Vec<String>,
    #[serde(default)]
    pub applied_service_order: Vec<String>,
    pub applied_at: String,
}

impl SplitState {
    pub fn effective_dedicated_adapters(&self) -> Vec<DedicatedAdapterState> {
        if !self.dedicated_adapters.is_empty() {
            return self.dedicated_adapters.clone();
        }
        vec![DedicatedAdapterState {
            interface_index: self.interface_index,
            interface_guid: self.interface_guid.clone(),
            interface_luid: self.interface_luid,
            interface_alias: self.interface_alias.clone(),
            gateway: self.gateway.clone(),
            original_metric: self.original_metric,
            original_automatic_metric: self.original_automatic_metric,
            applied_metric: self.applied_metric,
            metric_changed: self.metric_changed,
        }]
    }
}

/// Exact PascalCase schema written by legacy `corp.ps1` to `%ProgramData%\CorpSplitWindows\state.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct LegacyWinRoute {
    pub destination_prefix: String,
    pub interface_index: u32,
    pub next_hop: String,
    pub route_metric: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct LegacyWinWifiMetric {
    pub interface_index: u32,
    pub interface_guid: String,
    pub original_metric: u32,
    pub original_automatic_metric: String,
    pub applied_metric: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct LegacyWinState {
    pub version: u32,
    pub machine: String,
    pub boot_id: String,
    pub interface_index: u32,
    pub interface_guid: String,
    pub original_metric: u32,
    pub original_automatic_metric: String,
    pub applied_metric: u32,
    pub metric_changed: bool,
    #[serde(default)]
    pub routes: Vec<LegacyWinRoute>,
    #[serde(default)]
    pub wifi_metrics: Vec<LegacyWinWifiMetric>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSummary {
    pub alias: String,
    pub interface_index: u32,
    pub interface_guid: String,
    pub is_wifi: bool,
    pub route_metric: u32,
    pub interface_metric: u32,
    pub score: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VpnWarning {
    pub interface_alias: String,
    pub interface_index: u32,
    pub next_hop: String,
    pub destination_prefix: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DedicatedAdapterPlan {
    pub adapter: AdapterInfo,
    pub gateway: String,
    pub target_metric: u32,
    pub routes_to_add: Vec<RouteRecord>,
    pub already_present_routes: Vec<String>,
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SplitPlan {
    pub dedicated: Vec<DedicatedAdapterPlan>,
    pub external: ExternalSummary,
    #[serde(default)]
    pub backup_externals: Vec<ExternalSummary>,
    pub wifi_metrics: Vec<WifiMetricRecord>,
    pub routes_to_add: Vec<RouteRecord>,
    pub already_present_routes: Vec<String>,
    pub vpn_warnings: Vec<VpnWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SplitStatus {
    Inactive,
    Active,
    StaleNetworkChanged { reason: String },
    LegacyDetected,
    Error { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSnapshot {
    pub status: SplitStatus,
    pub daemon_connected: bool,
    pub service_version: Option<String>,
    pub boot_id: String,
    pub adapters: Vec<AdapterInfo>,
    pub relevant_routes: Vec<ActiveRoute>,
    pub active_state: Option<SplitState>,
    pub legacy_state_present: bool,
    pub vpn_warnings: Vec<VpnWarning>,
    pub last_change_reason: Option<String>,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub target: String,
    pub category: String,
    pub resolved_ip: Option<String>,
    pub best_interface_index: Option<u32>,
    pub best_interface_alias: Option<String>,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsResult {
    pub timestamp: String,
    pub results: Vec<ProbeResult>,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticBundle {
    pub generated_at: String,
    pub app_version: String,
    pub os_info: String,
    pub boot_id: String,
    pub snapshot: NetworkSnapshot,
    pub config_summary: RedactedConfigSummary,
    pub recent_logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedactedConfigSummary {
    pub rule_name: String,
    pub exit_rule_count: usize,
    pub total_targets: usize,
    pub notify_on_change: bool,
    pub auto_start: bool,
    #[serde(default)]
    pub auto_apply_on_boot: bool,
}

impl From<&LocalConfig> for RedactedConfigSummary {
    fn from(cfg: &LocalConfig) -> Self {
        let rules = cfg.effective_exit_rules();
        let total_targets = rules.iter().map(|r| r.targets.len()).sum();
        Self {
            rule_name: cfg.rule_name.clone(),
            exit_rule_count: rules.len(),
            total_targets,
            notify_on_change: cfg.notify_on_change,
            auto_start: cfg.auto_start,
            auto_apply_on_boot: cfg.auto_apply_on_boot,
        }
    }
}
