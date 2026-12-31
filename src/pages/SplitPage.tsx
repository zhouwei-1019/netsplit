import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  ArrowRight,
  Cable,
  Check,
  ChevronDown,
  ChevronUp,
  Download,
  Eye,
  Play,
  Plus,
  RotateCcw,
  ShieldAlert,
  Square,
  Upload,
  Wifi,
  X,
} from 'lucide-react';
import {
  api,
  canonicalizeSubnetClient,
  cidrsOverlap,
  octetsToIpv4,
} from '../api';
import { Ipv4SegmentInput } from '../components/Ipv4SegmentInput';
import type { AdapterInfo, ExitRule, LocalConfig, NetworkSnapshot, SplitPlan } from '../types';

interface Props {
  snapshot: NetworkSnapshot | null;
  config: LocalConfig;
  busy: boolean;
  onConfigChange: (cfg: LocalConfig) => void;
  onSaveAndApply: (draft: LocalConfig) => void;
  onDisable: () => void;
  onCleanupLegacy: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
}

const COMMON_PREFIXES = [
  { value: 24, label: '/24 (256)' },
  { value: 16, label: '/16 (65536)' },
  { value: 8, label: '/8 (1677万)' },
  { value: 25, label: '/25 (128)' },
  { value: 26, label: '/26 (64)' },
  { value: 27, label: '/27 (32)' },
  { value: 28, label: '/28 (16)' },
  { value: 29, label: '/29 (8)' },
  { value: 30, label: '/30 (4)' },
  { value: 23, label: '/23 (512)' },
  { value: 22, label: '/22 (1024)' },
  { value: 20, label: '/20 (4096)' },
  { value: 12, label: '/12 (104万)' },
];

function Toggle({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors disabled:opacity-50 ${
        checked ? 'bg-blue-600' : 'bg-slate-300 dark:bg-slate-700'
      }`}
    >
      <span
        className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white shadow-xs transition-transform ${
          checked ? 'translate-x-4.5' : 'translate-x-1'
        }`}
      />
    </button>
  );
}

function ruleMatchesAdapter(rule: ExitRule, a: AdapterInfo): boolean {
  if (rule.interfaceGuid && a.interfaceGuid) {
    return rule.interfaceGuid.toLowerCase() === a.interfaceGuid.toLowerCase();
  }
  return Boolean(rule.interfaceAlias && rule.interfaceAlias === a.name);
}

export function SplitPage({
  snapshot,
  config,
  busy,
  onConfigChange,
  onSaveAndApply,
  onDisable,
  onCleanupLegacy,
  onNotify,
}: Props) {
  const [draft, setDraft] = useState<LocalConfig>(config);
  const [focusedKey, setFocusedKey] = useState<string>('');
  const [ipOctets, setIpOctets] = useState<[string, string, string, string]>(['', '', '', '']);
  const [subnetOctets, setSubnetOctets] = useState<[string, string, string, string]>(['', '', '', '']);
  const [subnetPrefix, setSubnetPrefix] = useState<number>(24);
  const [ipError, setIpError] = useState<string | null>(null);
  const [subnetError, setSubnetError] = useState<string | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewPlan, setPreviewPlan] = useState<SplitPlan | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [pulsedIfaces, setPulsedIfaces] = useState<Record<string, boolean>>({});
  const prevStatusRef = useRef<Map<string, boolean>>(new Map());

  useEffect(() => {
    setDraft(config);
  }, [config]);

  // Keep focused rule pointing to a valid selected adapter.
  useEffect(() => {
    const rules = draft.exitRules;
    if (rules.length === 0) {
      if (focusedKey !== '') setFocusedKey('');
      return;
    }
    const exists = rules.some((r) => (r.interfaceGuid || r.interfaceAlias) === focusedKey);
    if (!exists) {
      setFocusedKey(rules[0].interfaceGuid || rules[0].interfaceAlias);
    }
  }, [draft.exitRules, focusedKey]);

  // Pulse highlight adapters whose link status just flipped (cable plug/unplug helper).
  useEffect(() => {
    if (!snapshot) return;
    const prev = prevStatusRef.current;
    const changed: string[] = [];
    const nextMap = new Map<string, boolean>();
    for (const a of snapshot.adapters) {
      nextMap.set(a.interfaceGuid, a.statusUp);
      if (prev.size > 0 && prev.has(a.interfaceGuid) && prev.get(a.interfaceGuid) !== a.statusUp) {
        changed.push(a.interfaceGuid);
      }
    }
    prevStatusRef.current = nextMap;
    if (changed.length > 0) {
      setPulsedIfaces((old) => {
        const copy = { ...old };
        for (const g of changed) copy[g] = true;
        return copy;
      });
      setTimeout(() => {
        setPulsedIfaces((old) => {
          const copy = { ...old };
          for (const g of changed) delete copy[g];
          return copy;
        });
      }, 5000);
    }
  }, [snapshot]);

  // Strictly show physical adapters only (virtual/VPN adapters are NEVER shown for selection).
  const physicalAdapters: AdapterInfo[] = useMemo(
    () => (snapshot?.adapters ?? []).filter((a) => a.hardwareInterface && !a.isVirtual),
    [snapshot],
  );

  // Build prioritized fallback pool of ALL unselected connected physical adapters (wired > Wi-Fi).
  const { primaryDefault, backupDefaults } = useMemo(() => {
    const routes = snapshot?.relevantRoutes ?? [];
    const unselected = physicalAdapters
      .filter((a) => {
        if (!a.statusUp || !a.connected) return false;
        const isSelected = draft.exitRules.some((r) => ruleMatchesAdapter(r, a));
        if (isSelected) return false;
        return routes.some(
          (r) => r.destinationPrefix === '0.0.0.0/0' && r.interfaceIndex === a.interfaceIndex,
        );
      })
      .map((adapter) => {
        const route = routes.find(
          (r) => r.destinationPrefix === '0.0.0.0/0' && r.interfaceIndex === adapter.interfaceIndex,
        )!;
        return { adapter, score: route.routeMetric + adapter.interfaceMetric };
      });

    const wired = unselected.filter((x) => !x.adapter.isWifi).sort((a, b) => a.score - b.score);
    const wifi = unselected.filter((x) => x.adapter.isWifi).sort((a, b) => a.score - b.score);
    const ordered = [...wired, ...wifi].map((x) => x.adapter);
    return {
      primaryDefault: ordered[0] ?? null,
      backupDefaults: ordered.slice(1),
    };
  }, [physicalAdapters, draft.exitRules, snapshot]);

  const focusedRule = useMemo(() => {
    return (
      draft.exitRules.find((r) => (r.interfaceGuid || r.interfaceAlias) === focusedKey) ??
      draft.exitRules[0] ??
      null
    );
  }, [draft.exitRules, focusedKey]);

  const singleIps = useMemo(
    () => (focusedRule?.targets ?? []).filter((t) => t.endsWith('/32')),
    [focusedRule],
  );
  const subnets = useMemo(
    () => (focusedRule?.targets ?? []).filter((t) => !t.endsWith('/32')),
    [focusedRule],
  );

  const subnetPreview = useMemo(
    () => canonicalizeSubnetClient(subnetOctets, subnetPrefix),
    [subnetOctets, subnetPrefix],
  );

  const totalTargets = useMemo(
    () => draft.exitRules.reduce((sum, r) => sum + r.targets.length, 0),
    [draft.exitRules],
  );

  const status = snapshot?.status ?? { kind: 'inactive' };
  const isActive = status.kind === 'active';
  const isStale = status.kind === 'staleNetworkChanged';
  const canApply = Boolean(snapshot?.daemonConnected && draft.exitRules.length > 0 && totalTargets > 0);

  const syncDraft = (nextRules: ExitRule[], extra?: Partial<LocalConfig>) => {
    const next: LocalConfig = {
      ...draft,
      ...extra,
      exitRules: nextRules,
      networks: nextRules.flatMap((r) => r.targets),
    };
    setDraft(next);
    onConfigChange(next);
  };

  const handleToggleAdapter = (a: AdapterInfo) => {
    const existingIdx = draft.exitRules.findIndex((r) => ruleMatchesAdapter(r, a));
    if (existingIdx >= 0) {
      const nextRules = draft.exitRules.filter((_, i) => i !== existingIdx);
      syncDraft(nextRules);
    } else {
      const newRule: ExitRule = {
        interfaceGuid: a.interfaceGuid,
        interfaceAlias: a.name,
        gatewayOverride: null,
        targets: [],
      };
      syncDraft([...draft.exitRules, newRule]);
      setFocusedKey(a.interfaceGuid);
    }
    setIpError(null);
    setSubnetError(null);
  };

  const checkConflict = (candidateCidr: string, currentRule: ExitRule): string | null => {
    const curKey = currentRule.interfaceGuid || currentRule.interfaceAlias;
    if (currentRule.targets.includes(candidateCidr)) {
      return `该地址已在当前网卡「${currentRule.interfaceAlias}」的规则列表中`;
    }
    for (const t of currentRule.targets) {
      if (cidrsOverlap(candidateCidr, t)) {
        return `与当前网卡已有规则「${t.endsWith('/32') ? t.slice(0, -3) : t}」存在地址重叠`;
      }
    }
    for (const other of draft.exitRules) {
      const otherKey = other.interfaceGuid || other.interfaceAlias;
      if (otherKey === curKey) continue;
      for (const t of other.targets) {
        if (cidrsOverlap(candidateCidr, t)) {
          const disp = t.endsWith('/32') ? t.slice(0, -3) : t;
          return `与网卡「${other.interfaceAlias}」的规则「${disp}」冲突（不同出口不可重叠）`;
        }
      }
    }
    return null;
  };

  const handleAddSingleIp = () => {
    if (!focusedRule) return;
    const ipStr = octetsToIpv4(ipOctets);
    if (!ipStr) {
      setIpError('请完整填写 4 段 IPv4 地址（每段 0~255）');
      return;
    }
    const cidr = `${ipStr}/32`;
    const conflict = checkConflict(cidr, focusedRule);
    if (conflict) {
      setIpError(conflict);
      return;
    }
    setIpError(null);
    setIpOctets(['', '', '', '']);
    const nextRules = draft.exitRules.map((r) =>
      r === focusedRule ? { ...r, targets: [...r.targets, cidr] } : r,
    );
    syncDraft(nextRules);
  };

  const handleAddSubnet = () => {
    if (!focusedRule) return;
    if (!subnetPreview) {
      setSubnetError('请完整填写网段的 4 段 IPv4 地址并选择掩码前缀');
      return;
    }
    const conflict = checkConflict(subnetPreview.cidr, focusedRule);
    if (conflict) {
      setSubnetError(conflict);
      return;
    }
    setSubnetError(null);
    setSubnetOctets(['', '', '', '']);
    const nextRules = draft.exitRules.map((r) =>
      r === focusedRule ? { ...r, targets: [...r.targets, subnetPreview.cidr] } : r,
    );
    syncDraft(nextRules);
  };

  const handleRemoveTarget = (target: string) => {
    if (!focusedRule) return;
    const nextRules = draft.exitRules.map((r) =>
      r === focusedRule ? { ...r, targets: r.targets.filter((t) => t !== target) } : r,
    );
    syncDraft(nextRules);
  };

  const handleImport = async () => {
    try {
      const updated = await api.importRulesSmartWithDialog();
      if (updated) {
        setDraft(updated);
        onConfigChange(updated);
        onNotify(`已导入规则（共 ${updated.exitRules.length} 个出口）`);
      }
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  const handleExport = async () => {
    try {
      const path = await api.exportRulesWithDialog(draft);
      if (path) onNotify(`已导出规则文件：${path}`);
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  const handleToggleAutostart = async (enabled: boolean) => {
    const next = { ...draft, autoStart: enabled };
    setDraft(next);
    onConfigChange(next);
    try {
      await api.setAutostart(enabled);
      onNotify(enabled ? '已开启开机自启' : '已关闭开机自启');
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  const handleToggleAutoApply = async (enabled: boolean) => {
    const next = { ...draft, autoApplyOnBoot: enabled };
    setDraft(next);
    onConfigChange(next);
    try {
      await api.saveConfig(next);
      onNotify(enabled ? '已开启开机自动分流' : '已关闭开机自动分流');
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  const handleToggleNotify = async (enabled: boolean) => {
    const next = { ...draft, notifyOnChange: enabled };
    setDraft(next);
    onConfigChange(next);
    try {
      await api.saveConfig(next);
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  const handleOpenPreview = async () => {
    setPreviewOpen(true);
    setPreviewLoading(true);
    setPreviewError(null);
    setPreviewPlan(null);
    try {
      const plan = await api.previewPlan(draft);
      setPreviewPlan(plan);
    } catch (e) {
      setPreviewError(String(e));
    } finally {
      setPreviewLoading(false);
    }
  };

  return (
    <div className="space-y-4 pb-6">
      {/* Compact conditional banners */}
      {!snapshot?.daemonConnected && (
        <div className="flex items-start gap-2.5 rounded-xl border border-amber-200 bg-amber-50 px-4 py-2.5 text-xs text-amber-800 dark:border-amber-800/70 dark:bg-amber-950/40 dark:text-amber-200">
          <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            后台服务未连接（只读模式），请通过安装包安装或启动{' '}
            <code className="rounded bg-amber-100 px-1 dark:bg-amber-900">NetSplit 后台服务</code>{' '}
            后再开关分流。
          </span>
        </div>
      )}

      {snapshot?.legacyStatePresent && (
        <div className="flex items-center justify-between gap-3 rounded-xl border border-amber-300 bg-amber-50 px-4 py-2.5 text-xs text-amber-900 dark:border-amber-700 dark:bg-amber-950/40 dark:text-amber-200">
          <span className="inline-flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            检测到旧版分流脚本残留状态，建议先安全清理再开启分流。
          </span>
          <button
            onClick={onCleanupLegacy}
            disabled={busy || !snapshot?.daemonConnected}
            className="shrink-0 rounded-lg bg-amber-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-amber-700 disabled:opacity-50"
          >
            安全清理
          </button>
        </div>
      )}

      {isStale && (
        <div className="flex items-center justify-between gap-3 rounded-xl border border-amber-300 bg-amber-50 px-4 py-2.5 text-xs text-amber-900 dark:border-amber-700 dark:bg-amber-950/40 dark:text-amber-200">
          <span className="inline-flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            检测到网络变化：{status.reason}
          </span>
          <button
            onClick={() => onSaveAndApply(draft)}
            disabled={busy || !canApply}
            className="shrink-0 rounded-lg bg-amber-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-amber-700 disabled:opacity-50"
          >
            重新应用
          </button>
        </div>
      )}

      {(snapshot?.vpnWarnings.length ?? 0) > 0 &&
        snapshot!.vpnWarnings.map((w) => (
          <div
            key={`${w.interfaceIndex}-${w.nextHop}`}
            className="flex items-start gap-2 rounded-xl border border-sky-200 bg-sky-50 px-4 py-2.5 text-xs text-sky-900 dark:border-sky-800/70 dark:bg-sky-950/40 dark:text-sky-200"
          >
            <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-sky-600" />
            <span>{w.message}</span>
          </div>
        ))}

      {/* Step 1: Multi-select physical network adapters */}
      <section className="rounded-2xl border border-slate-200 bg-white p-4 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h2 className="text-sm font-semibold">
            第一步：勾选指定流量出口网卡（可多选，共 {physicalAdapters.length} 个物理出口）
          </h2>
          <span className="text-[11px] text-slate-400">
            虚拟网卡 / VPN 已自动排除 · 未勾选的物理出口自动按「有线 &gt; Wi-Fi」承担其余流量
          </span>
        </div>

        <div className="mt-3 grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
          {physicalAdapters.length === 0 ? (
            <p className="col-span-full py-4 text-center text-xs text-slate-400">
              未检测到物理网卡或 Wi-Fi
            </p>
          ) : (
            physicalAdapters.map((a) => {
              const rule = draft.exitRules.find((r) => ruleMatchesAdapter(r, a)) ?? null;
              const isSelected = rule !== null;
              const isFocused = isSelected && focusedRule !== null && rule === focusedRule;
              const isPrimary = !isSelected && primaryDefault?.interfaceIndex === a.interfaceIndex;
              const isBackup = !isSelected && backupDefaults.some((b) => b.interfaceIndex === a.interfaceIndex);
              const pulsed = Boolean(pulsedIfaces[a.interfaceGuid]);

              return (
                <div
                  key={a.interfaceGuid}
                  onClick={() => {
                    if (isSelected) setFocusedKey(rule!.interfaceGuid || rule!.interfaceAlias);
                    else handleToggleAdapter(a);
                  }}
                  className={`flex cursor-pointer flex-col justify-between rounded-xl border p-3 transition ${
                    isFocused
                      ? 'border-blue-500 bg-blue-50/75 ring-2 ring-blue-500/40 dark:bg-blue-950/35'
                      : isSelected
                        ? 'border-blue-400 bg-blue-50/40 dark:border-blue-700 dark:bg-blue-950/20'
                        : isPrimary
                          ? 'border-emerald-300 bg-emerald-50/40 hover:border-emerald-400 dark:border-emerald-800 dark:bg-emerald-950/20'
                          : 'border-slate-200 hover:border-slate-300 dark:border-slate-800 dark:hover:border-slate-700'
                  } ${pulsed ? 'pulse-highlight border-blue-500' : ''}`}
                >
                  <div>
                    <div className="flex items-start justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <input
                          type="checkbox"
                          checked={isSelected}
                          onClick={(e) => e.stopPropagation()}
                          onChange={() => handleToggleAdapter(a)}
                          className="h-4 w-4 shrink-0 cursor-pointer rounded accent-blue-600"
                          title={isSelected ? '取消指定出口' : '勾选为指定出口'}
                        />
                        {a.isWifi ? (
                          <Wifi className="h-4 w-4 shrink-0 text-slate-500" />
                        ) : (
                          <Cable className="h-4 w-4 shrink-0 text-slate-500" />
                        )}
                        <span className="truncate text-sm font-semibold">{a.name}</span>
                      </div>
                      <span
                        className={`inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                          a.statusUp
                            ? 'bg-emerald-100 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300'
                            : 'bg-slate-100 text-slate-500 dark:bg-slate-800 dark:text-slate-400'
                        }`}
                      >
                        <span
                          className={`h-1.5 w-1.5 rounded-full ${
                            a.statusUp ? 'bg-emerald-500' : 'bg-slate-400'
                          }`}
                        />
                        {a.statusUp ? '已连接' : '未连接'}
                      </span>
                    </div>

                    <p className="mt-1 truncate pl-6 text-[11px] text-slate-500 dark:text-slate-400">
                      {a.description}
                    </p>
                    <div className="mt-1.5 space-y-0.5 pl-6 font-mono text-[11px] text-slate-600 dark:text-slate-300">
                      <p className="truncate">IP: {a.ipv4Addresses.join(', ') || '-'}</p>
                      <p className="truncate">网关: {a.ipv4Gateways.join(', ') || '-'}</p>
                    </div>
                  </div>

                  <div className="mt-2.5 flex items-center justify-between pl-6">
                    {isSelected ? (
                      <span className="inline-flex items-center gap-1 rounded-md bg-blue-600 px-2 py-0.5 text-[10px] font-medium text-white">
                        <Check className="h-3 w-3" />
                        指定出口（{rule!.targets.length} 条）
                      </span>
                    ) : isPrimary ? (
                      <span className="rounded-md bg-emerald-600 px-2 py-0.5 text-[10px] font-medium text-white">
                        {a.isWifi ? '其余流量主出口（Wi-Fi 接管）' : '其余流量主出口（有线优先）'}
                      </span>
                    ) : isBackup ? (
                      <span className="rounded-md border border-teal-300 bg-teal-50 px-2 py-0.5 text-[10px] font-medium text-teal-700 dark:border-teal-800 dark:bg-teal-950/50 dark:text-teal-300">
                        {a.isWifi ? '备选（有线拔出自动切换）' : '其余流量备选（有线）'}
                      </span>
                    ) : (
                      <span className="text-[10px] text-slate-400">勾选设为指定出口</span>
                    )}
                    <span className="font-mono text-[10px] text-slate-400">
                      跃点 {a.interfaceMetric}
                    </span>
                  </div>
                </div>
              );
            })
          )}
        </div>

        {/* Live auto-failover chain summary */}
        <div className="mt-3 flex flex-wrap items-center gap-2 rounded-xl bg-slate-50 px-3 py-2 text-xs text-slate-600 dark:bg-slate-800/60 dark:text-slate-300">
          <span className="font-medium text-slate-500 dark:text-slate-400">其余流量自动出口顺序：</span>
          {primaryDefault ? (
            <span className="inline-flex flex-wrap items-center gap-1.5">
              <span className="rounded-md bg-emerald-100 px-2 py-0.5 font-medium text-emerald-800 dark:bg-emerald-950 dark:text-emerald-300">
                {primaryDefault.name}（{primaryDefault.isWifi ? 'Wi-Fi' : '物理有线'}）
              </span>
              {backupDefaults.map((b) => (
                <span key={b.interfaceIndex} className="inline-flex items-center gap-1.5">
                  <ArrowRight className="h-3 w-3 text-slate-400" />
                  <span className="rounded-md bg-slate-200 px-2 py-0.5 text-slate-700 dark:bg-slate-700 dark:text-slate-200">
                    {b.name}（{b.isWifi ? 'Wi-Fi 备选' : '有线备选'}）
                  </span>
                </span>
              ))}
              <span className="ml-1 text-[11px] text-slate-400">
                （有线断开时自动切换到下一顺位，重插自动切回）
              </span>
            </span>
          ) : (
            <span className="text-rose-600">
              当前没有可用的其余物理出口，请至少保留一个已连接的未勾选网卡或 Wi-Fi
            </span>
          )}
        </div>
      </section>

      {/* Step 2: Separate Single IP & Subnet configuration per selected adapter */}
      <section className="rounded-2xl border border-slate-200 bg-white p-4 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold">
              第二步：为选定网卡设置单独 IP 与网段（跨网卡不可冲突）
            </h2>
            <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
              单独 IP 与网段分开录入，自动规范网段地址，无需手敲 <code className="font-mono">/32</code> 或计算掩码。
            </p>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={handleImport}
              className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2.5 py-1 text-xs text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
            >
              <Upload className="h-3 w-3" />
              导入
            </button>
            <button
              type="button"
              onClick={handleExport}
              disabled={totalTargets === 0}
              className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2.5 py-1 text-xs text-slate-600 hover:bg-slate-50 disabled:opacity-40 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
            >
              <Download className="h-3 w-3" />
              导出
            </button>
          </div>
        </div>

        {draft.exitRules.length === 0 ? (
          <div className="mt-3 rounded-xl border border-dashed border-slate-200 py-8 text-center text-xs text-slate-400 dark:border-slate-800">
            请先在上方勾选至少一张物理网卡作为指定流量出口
          </div>
        ) : (
          <div className="mt-3 space-y-3">
            {/* Adapter switcher tabs */}
            <div className="flex flex-wrap gap-1.5 border-b border-slate-100 pb-2.5 dark:border-slate-800">
              {draft.exitRules.map((rule) => {
                const key = rule.interfaceGuid || rule.interfaceAlias;
                const active = focusedRule === rule;
                return (
                  <button
                    key={key}
                    type="button"
                    onClick={() => {
                      setFocusedKey(key);
                      setIpError(null);
                      setSubnetError(null);
                    }}
                    className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                      active
                        ? 'bg-blue-600 text-white shadow-2xs'
                        : 'bg-slate-100 text-slate-600 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-300'
                    }`}
                  >
                    <span>{rule.interfaceAlias}</span>
                    <span
                      className={`rounded-full px-1.5 py-0.2 text-[10px] ${
                        active ? 'bg-white/25 text-white' : 'bg-slate-200 text-slate-600 dark:bg-slate-700 dark:text-slate-300'
                      }`}
                    >
                      {rule.targets.length}
                    </span>
                  </button>
                );
              })}
            </div>

            {/* Two cleanly separated input panels */}
            {focusedRule && (
              <div className="grid gap-3 md:grid-cols-2">
                {/* Left Card: Single IP */}
                <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3.5 dark:border-slate-800 dark:bg-slate-800/30">
                  <div className="flex items-center justify-between">
                    <h3 className="text-xs font-semibold text-slate-800 dark:text-slate-200">
                      单独 IP 设置
                    </h3>
                    <span className="text-[10px] text-slate-400">支持粘贴完整 IP</span>
                  </div>
                  <div className="mt-2.5 flex flex-wrap items-center gap-2">
                    <Ipv4SegmentInput
                      value={ipOctets}
                      onChange={(next) => {
                        setIpOctets(next);
                        setIpError(null);
                      }}
                      onEnter={handleAddSingleIp}
                      placeholders={['172', '16', '1', '10']}
                    />
                    <button
                      type="button"
                      onClick={handleAddSingleIp}
                      className="inline-flex items-center gap-1 rounded-xl bg-blue-600 px-3 py-2 text-xs font-medium text-white hover:bg-blue-700"
                    >
                      <Plus className="h-3.5 w-3.5" />
                      添加 IP
                    </button>
                  </div>
                  {ipError && <p className="mt-1.5 text-[11px] text-rose-600">{ipError}</p>}

                  <div className="mt-3 flex min-h-[28px] flex-wrap gap-1.5">
                    {singleIps.length === 0 ? (
                      <span className="text-[11px] text-slate-400">暂未添加单独 IP</span>
                    ) : (
                      singleIps.map((t) => (
                        <span
                          key={t}
                          className="inline-flex items-center gap-1.5 rounded-lg border border-blue-200 bg-white px-2.5 py-1 font-mono text-xs text-blue-800 dark:border-blue-800 dark:bg-slate-900 dark:text-blue-200"
                        >
                          {t.slice(0, -3)}
                          <button
                            type="button"
                            onClick={() => handleRemoveTarget(t)}
                            className="text-slate-400 hover:text-rose-500"
                            title="移除"
                          >
                            <X className="h-3 w-3" />
                          </button>
                        </span>
                      ))
                    )}
                  </div>
                </div>

                {/* Right Card: Subnet */}
                <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3.5 dark:border-slate-800 dark:bg-slate-800/30">
                  <div className="flex items-center justify-between">
                    <h3 className="text-xs font-semibold text-slate-800 dark:text-slate-200">
                      网段设置
                    </h3>
                    <span className="text-[10px] text-slate-400">自动归零主机位</span>
                  </div>
                  <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
                    <Ipv4SegmentInput
                      value={subnetOctets}
                      onChange={(next) => {
                        setSubnetOctets(next);
                        setSubnetError(null);
                      }}
                      onPrefixPaste={(p) => setSubnetPrefix(p)}
                      onEnter={handleAddSubnet}
                      placeholders={['172', '16', '0', '0']}
                    />
                    <span className="font-mono text-xs font-bold text-slate-400">/</span>
                    <select
                      value={subnetPrefix}
                      onChange={(e) => {
                        setSubnetPrefix(Number(e.target.value));
                        setSubnetError(null);
                      }}
                      className="rounded-xl border border-slate-200 bg-white px-2 py-2 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                    >
                      {COMMON_PREFIXES.map((p) => (
                        <option key={p.value} value={p.value}>
                          {p.label}
                        </option>
                      ))}
                      {Array.from({ length: 31 }, (_, i) => i + 1)
                        .filter((p) => !COMMON_PREFIXES.some((cp) => cp.value === p))
                        .map((p) => (
                          <option key={p} value={p}>
                            /{p}
                          </option>
                        ))}
                    </select>
                    <button
                      type="button"
                      onClick={handleAddSubnet}
                      className="inline-flex items-center gap-1 rounded-xl bg-slate-900 px-3 py-2 text-xs font-medium text-white hover:bg-slate-700 dark:bg-slate-100 dark:text-slate-900"
                    >
                      <Plus className="h-3.5 w-3.5" />
                      添加网段
                    </button>
                  </div>
                  {subnetPreview && !subnetError && (
                    <p className="mt-1.5 font-mono text-[11px] text-emerald-700 dark:text-emerald-400">
                      将添加：{subnetPreview.cidr}（{subnetPreview.startIp} ~ {subnetPreview.endIp}）
                    </p>
                  )}
                  {subnetError && <p className="mt-1.5 text-[11px] text-rose-600">{subnetError}</p>}

                  <div className="mt-3 flex min-h-[28px] flex-wrap gap-1.5">
                    {subnets.length === 0 ? (
                      <span className="text-[11px] text-slate-400">暂未添加网段</span>
                    ) : (
                      subnets.map((t) => (
                        <span
                          key={t}
                          className="inline-flex items-center gap-1.5 rounded-lg border border-indigo-200 bg-white px-2.5 py-1 font-mono text-xs text-indigo-800 dark:border-indigo-800 dark:bg-slate-900 dark:text-indigo-200"
                        >
                          {t}
                          <button
                            type="button"
                            onClick={() => handleRemoveTarget(t)}
                            className="text-slate-400 hover:text-rose-500"
                            title="移除"
                          >
                            <X className="h-3 w-3" />
                          </button>
                        </span>
                      ))
                    )}
                  </div>
                </div>
              </div>
            )}
          </div>
        )}
      </section>

      {/* Startup & Auto-split quick toggles + collapsible advanced */}
      <section className="rounded-2xl border border-slate-200 bg-white px-4 py-3 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex flex-wrap items-center gap-6">
            <div className="flex items-center gap-2.5">
              <Toggle checked={draft.autoStart} onChange={handleToggleAutostart} />
              <div>
                <p className="text-xs font-medium">开机自启</p>
                <p className="text-[10px] text-slate-400">登录后驻留托盘</p>
              </div>
            </div>
            <div className="flex items-center gap-2.5">
              <Toggle checked={draft.autoApplyOnBoot} onChange={handleToggleAutoApply} />
              <div>
                <p className="text-xs font-medium">开机自动分流</p>
                <p className="text-[10px] text-slate-400">后台服务等待网卡就绪后自动应用</p>
              </div>
            </div>
          </div>

          <button
            type="button"
            onClick={() => setAdvancedOpen((v) => !v)}
            className="inline-flex items-center gap-1 text-xs text-slate-500 hover:text-slate-800 dark:hover:text-slate-200"
          >
            高级选项
            {advancedOpen ? <ChevronUp className="h-3.5 w-3.5" /> : <ChevronDown className="h-3.5 w-3.5" />}
          </button>
        </div>

        {advancedOpen && (
          <div className="mt-3 space-y-3 border-t border-slate-100 pt-3 dark:border-slate-800">
            <div className="flex items-center justify-between rounded-lg border border-slate-100 px-3 py-2 dark:border-slate-800">
              <div>
                <p className="text-xs font-medium">网络变化 / 出口自动切换时发送系统通知</p>
                <p className="text-[10px] text-slate-400">例如有线拔出自动切换到 Wi-Fi 时弹出提示</p>
              </div>
              <Toggle checked={draft.notifyOnChange} onChange={handleToggleNotify} />
            </div>

            {draft.exitRules.length > 0 && (
              <div className="grid gap-2 sm:grid-cols-2">
                {draft.exitRules.map((rule) => (
                  <div key={rule.interfaceGuid || rule.interfaceAlias}>
                    <label className="text-[11px] font-medium text-slate-600 dark:text-slate-300">
                      「{rule.interfaceAlias}」手动网关（留空自动获取）
                    </label>
                    <input
                      value={rule.gatewayOverride ?? ''}
                      onChange={(e) => {
                        const val = e.target.value.trim() === '' ? null : e.target.value;
                        const nextRules = draft.exitRules.map((r) =>
                          r === rule ? { ...r, gatewayOverride: val } : r,
                        );
                        syncDraft(nextRules);
                      }}
                      placeholder="自动读取唯一 IPv4 网关"
                      className="mt-1 w-full rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                    />
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </section>

      {/* Bottom Action Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-slate-200 bg-white px-4 py-3 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="min-w-0 text-xs text-slate-600 dark:text-slate-300">
          {draft.exitRules.length > 0 ? (
            <span className="inline-flex flex-wrap items-center gap-1.5">
              <span>
                已选 <strong className="text-blue-700 dark:text-blue-300">{draft.exitRules.length}</strong> 个指定出口（共 {totalTargets} 条规则）
              </span>
              <span className="text-slate-300 dark:text-slate-700">｜</span>
              <span>
                其余流量 →{' '}
                <strong className="text-emerald-700 dark:text-emerald-400">
                  {primaryDefault?.name ?? '未检测到可用出口'}
                </strong>
              </span>
            </span>
          ) : (
            <span className="text-slate-400">请勾选指定流量出口网卡并添加 IP / 网段</span>
          )}
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={handleOpenPreview}
            disabled={draft.exitRules.length === 0 || totalTargets === 0}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
          >
            <Eye className="h-3.5 w-3.5" />
            预览变更
          </button>

          {isActive || isStale ? (
            <>
              <button
                type="button"
                onClick={() => onSaveAndApply(draft)}
                disabled={busy || !canApply}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-50"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                重新应用
              </button>
              <button
                type="button"
                onClick={onDisable}
                disabled={busy || !snapshot?.daemonConnected}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-medium text-white hover:bg-rose-700 disabled:opacity-50"
              >
                <Square className="h-3 w-3 fill-current" />
                关闭分流
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={() => onSaveAndApply(draft)}
              disabled={busy || !canApply}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-5 py-2 text-xs font-medium text-white shadow-xs hover:bg-blue-700 disabled:opacity-50"
            >
              <Play className="h-3 w-3 fill-current" />
              开启分流
            </button>
          )}
        </div>
      </div>

      {/* Multi-adapter Dry-Run Preview Modal */}
      {previewOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-[1px]">
          <div className="max-h-[85vh] w-full max-w-2xl overflow-y-auto rounded-2xl border border-slate-200 bg-white p-5 shadow-2xl dark:border-slate-700 dark:bg-slate-900">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold">变更预览（仅模拟，不修改网络）</h3>
              <button
                onClick={() => setPreviewOpen(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            {previewLoading && <p className="py-8 text-center text-xs text-slate-500">正在计算分流方案...</p>}

            {previewError && (
              <div className="mt-4 flex items-start gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800 dark:border-rose-800 dark:bg-rose-950/40 dark:text-rose-200">
                <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
                <span>{previewError}</span>
              </div>
            )}

            {previewPlan && (
              <div className="mt-4 space-y-4 text-xs">
                <div className="rounded-xl bg-emerald-50/70 p-3 dark:bg-emerald-950/30">
                  <p className="font-semibold text-emerald-800 dark:text-emerald-300">
                    其余流量自动出口顺序（有线优先，断开自动切换）
                  </p>
                  <p className="mt-1 text-slate-700 dark:text-slate-200">
                    {previewPlan.external.alias}（{previewPlan.external.isWifi ? 'Wi-Fi' : '物理有线'}，得分 {previewPlan.external.score}）
                    {previewPlan.backupExternals.map((b) => ` → ${b.alias}（${b.isWifi ? 'Wi-Fi' : '有线'}）`).join('')}
                  </p>
                </div>

                <div>
                  <p className="mb-1.5 font-semibold">网卡跃点数临时调整（关闭分流或重启后恢复）</p>
                  <div className="rounded-xl border border-slate-200 p-2.5 dark:border-slate-800">
                    {previewPlan.dedicated.map((dp) => (
                      <div key={dp.adapter.interfaceIndex} className="flex items-center justify-between py-1">
                        <span>
                          {dp.adapter.name}（指定出口，网关 {dp.gateway}）
                        </span>
                        <span className="inline-flex items-center gap-1 font-mono text-amber-600">
                          {dp.adapter.interfaceMetric}
                          <ArrowRight className="h-3 w-3" />
                          {dp.targetMetric}
                        </span>
                      </div>
                    ))}
                    {previewPlan.wifiMetrics.map((wm) => (
                      <div
                        key={wm.interfaceIndex}
                        className="flex items-center justify-between border-t border-slate-100 py-1 dark:border-slate-800"
                      >
                        <span>{wm.interfaceAlias}（让路有线，保持低于指定出口）</span>
                        <span className="inline-flex items-center gap-1 font-mono text-amber-600">
                          {wm.originalMetric}
                          <ArrowRight className="h-3 w-3" />
                          {wm.appliedMetric}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>

                <div>
                  <p className="mb-1.5 font-semibold">
                    待新增临时路由（{previewPlan.routesToAdd.length} 条）
                    {previewPlan.alreadyPresentRoutes.length > 0 && (
                      <span className="ml-2 font-normal text-slate-400">
                        （{previewPlan.alreadyPresentRoutes.length} 条已存在）
                      </span>
                    )}
                  </p>
                  {previewPlan.routesToAdd.length === 0 ? (
                    <p className="rounded-xl border border-slate-200 px-3 py-2 text-emerald-600 dark:border-slate-800">
                      所有目标均已存在指向对应网卡的路由，无需重复添加。
                    </p>
                  ) : (
                    <div className="max-h-44 overflow-y-auto rounded-xl border border-slate-200 font-mono dark:border-slate-800">
                      <table className="w-full text-left">
                        <thead className="bg-slate-50 text-slate-500 dark:bg-slate-800">
                          <tr>
                            <th className="px-3 py-1.5">目标 IP / 网段</th>
                            <th className="px-3 py-1.5">指定网卡</th>
                            <th className="px-3 py-1.5">下一跳网关</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-slate-100 dark:divide-slate-800">
                          {previewPlan.routesToAdd.map((r) => {
                            const ad = previewPlan.dedicated.find(
                              (d) => d.adapter.interfaceIndex === r.interfaceIndex,
                            );
                            return (
                              <tr key={`${r.interfaceIndex}-${r.destinationPrefix}`}>
                                <td className="px-3 py-1.5">{r.destinationPrefix}</td>
                                <td className="px-3 py-1.5 font-sans">{ad?.adapter.name ?? `#${r.interfaceIndex}`}</td>
                                <td className="px-3 py-1.5">{r.nextHop}</td>
                              </tr>
                            );
                          })}
                        </tbody>
                      </table>
                    </div>
                  )}
                </div>

                <div className="flex justify-end gap-2 pt-2">
                  <button
                    onClick={() => setPreviewOpen(false)}
                    className="rounded-xl border border-slate-200 px-4 py-1.5 text-xs hover:bg-slate-50 dark:border-slate-700"
                  >
                    关闭
                  </button>
                  <button
                    onClick={() => {
                      setPreviewOpen(false);
                      onSaveAndApply(draft);
                    }}
                    disabled={busy || !snapshot?.daemonConnected}
                    className="rounded-xl bg-blue-600 px-4 py-1.5 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-50"
                  >
                    确认并开启分流
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
