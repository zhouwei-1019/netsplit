export interface ProbeConfig {
  internal: string[];
  external: string[];
}

export interface ExitRule {
  interfaceGuid: string | null;
  interfaceAlias: string;
  gatewayOverride: string | null;
  targets: string[];
}

export interface LocalConfig {
  schemaVersion: number;
  ruleName: string;
  exitRules: ExitRule[];
  networks: string[];
  internalInterfaceGuid: string | null;
  internalInterfaceAlias: string;
  gatewayOverride: string | null;
  probes: ProbeConfig;
  notifyOnChange: boolean;
  autoStart: boolean;
  autoApplyOnBoot: boolean;
}

export interface AdapterInfo {
  name: string;
  description: string;
  interfaceIndex: number;
  interfaceGuid: string;
  interfaceLuid: number;
  statusUp: boolean;
  hardwareInterface: boolean;
  isWifi: boolean;
  isVirtual: boolean;
  ipv4Addresses: string[];
  ipv4Gateways: string[];
  interfaceMetric: number;
  automaticMetric: boolean;
  connected: boolean;
}

export interface ActiveRoute {
  destinationPrefix: string;
  interfaceIndex: number;
  interfaceAlias: string;
  nextHop: string;
  routeMetric: number;
}

export interface RouteRecord {
  destinationPrefix: string;
  interfaceIndex: number;
  interfaceLuid: number;
  nextHop: string;
  routeMetric: number;
}

export interface WifiMetricRecord {
  interfaceIndex: number;
  interfaceGuid: string;
  interfaceLuid: number;
  interfaceAlias: string;
  originalMetric: number;
  originalAutomaticMetric: boolean;
  appliedMetric: number;
}

export interface DedicatedAdapterState {
  interfaceIndex: number;
  interfaceGuid: string;
  interfaceLuid: number;
  interfaceAlias: string;
  gateway: string;
  originalMetric: number;
  originalAutomaticMetric: boolean;
  appliedMetric: number;
  metricChanged: boolean;
}

export interface SplitState {
  version: number;
  machine: string;
  bootId: string;
  dedicatedAdapters: DedicatedAdapterState[];
  externalAlias: string;
  externalInterfaceIndex: number;
  externalIsWifi: boolean;
  backupExternals: string[];
  routes: RouteRecord[];
  wifiMetrics: WifiMetricRecord[];
  appliedAt: string;
}

export interface VpnWarning {
  interfaceAlias: string;
  interfaceIndex: number;
  nextHop: string;
  destinationPrefix: string;
  message: string;
}

export type SplitStatus =
  | { kind: 'inactive' }
  | { kind: 'active' }
  | { kind: 'staleNetworkChanged'; reason: string }
  | { kind: 'legacyDetected' }
  | { kind: 'error'; message: string };

export interface NetworkSnapshot {
  status: SplitStatus;
  daemonConnected: boolean;
  serviceVersion: string | null;
  bootId: string;
  adapters: AdapterInfo[];
  relevantRoutes: ActiveRoute[];
  activeState: SplitState | null;
  legacyStatePresent: boolean;
  vpnWarnings: VpnWarning[];
  lastChangeReason: string | null;
  timestamp: string;
}

export interface ExternalSummary {
  alias: string;
  interfaceIndex: number;
  interfaceGuid: string;
  isWifi: boolean;
  routeMetric: number;
  interfaceMetric: number;
  score: number;
}

export interface DedicatedAdapterPlan {
  adapter: AdapterInfo;
  gateway: string;
  targetMetric: number;
  routesToAdd: RouteRecord[];
  alreadyPresentRoutes: string[];
  targets: string[];
}

export interface SplitPlan {
  dedicated: DedicatedAdapterPlan[];
  external: ExternalSummary;
  backupExternals: ExternalSummary[];
  wifiMetrics: WifiMetricRecord[];
  routesToAdd: RouteRecord[];
  alreadyPresentRoutes: string[];
  vpnWarnings: VpnWarning[];
}

export interface ProbeResult {
  target: string;
  category: string;
  resolvedIp: string | null;
  bestInterfaceIndex: number | null;
  bestInterfaceAlias: string | null;
  reachable: boolean;
  latencyMs: number | null;
  error: string | null;
}

export interface DiagnosticsResult {
  timestamp: string;
  results: ProbeResult[];
  hints: string[];
}

export type PageKey = 'split' | 'diagnostics';
