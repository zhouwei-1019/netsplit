import { invoke } from '@tauri-apps/api/core';
import { open, save } from '@tauri-apps/plugin-dialog';
import type { DiagnosticsResult, LocalConfig, NetworkSnapshot, SplitPlan } from './types';

export const api = {
  getSnapshot: () => invoke<NetworkSnapshot>('get_snapshot'),
  getConfig: () => invoke<LocalConfig>('get_config'),
  saveConfig: (config: LocalConfig) => invoke<LocalConfig>('save_config', { config }),
  saveAndApplySplit: (config: LocalConfig) =>
    invoke<NetworkSnapshot>('save_and_apply_split', { config }),
  previewPlan: (overrideConfig?: LocalConfig | null) =>
    invoke<SplitPlan>('preview_plan', { overrideConfig: overrideConfig ?? null }),
  applySplit: () => invoke<NetworkSnapshot>('apply_split'),
  disableSplit: () => invoke<string>('disable_split'),
  cleanupLegacyState: () => invoke<string>('cleanup_legacy_state'),
  runDiagnostics: (internalTargets: string[], externalTargets: string[]) =>
    invoke<DiagnosticsResult>('run_diagnostics', { internalTargets, externalTargets }),
  getAutostart: () => invoke<boolean>('get_autostart'),
  setAutostart: (enabled: boolean) => invoke<boolean>('set_autostart', { enabled }),

  async importRulesSmartWithDialog(): Promise<LocalConfig | null> {
    const selected = await open({
      multiple: false,
      title: '导入分流规则文件 (JSON)',
      filters: [{ name: 'JSON 规则文件', extensions: ['json'] }],
    });
    if (!selected || typeof selected !== 'string') return null;
    return invoke<LocalConfig>('import_rules_smart', { path: selected });
  },

  async exportRulesWithDialog(config?: LocalConfig): Promise<string | null> {
    const dest = await save({
      title: '导出分流规则文件',
      defaultPath: 'netsplit-rules.json',
      filters: [{ name: 'JSON 规则文件', extensions: ['json'] }],
    });
    if (!dest) return null;
    return invoke<string>('export_rules_file', { path: dest, config: config ?? null });
  },

  async exportDiagnosticsWithDialog(): Promise<string | null> {
    const dest = await save({
      title: '导出诊断报告',
      defaultPath: `netsplit-diagnostics-${new Date().toISOString().slice(0, 10)}.json`,
      filters: [{ name: 'JSON 诊断报告', extensions: ['json'] }],
    });
    if (!dest) return null;
    return invoke<string>('export_diagnostics_file', { path: dest });
  },
};

export function prefixMask(prefix: number): number {
  if (prefix <= 0) return 0;
  if (prefix >= 32) return 0xffffffff;
  return (0xffffffff << (32 - prefix)) >>> 0;
}

export function u32ToIpv4(val: number): string {
  return [
    (val >>> 24) & 0xff,
    (val >>> 16) & 0xff,
    (val >>> 8) & 0xff,
    val & 0xff,
  ].join('.');
}

export function parseStrictIpv4(ipStr: string): number | null {
  const parts = ipStr.trim().split('.');
  if (parts.length !== 4) return null;
  let ipVal = 0;
  for (const part of parts) {
    if (!/^\d{1,3}$/.test(part) || (part.length > 1 && part.startsWith('0'))) {
      return null;
    }
    const n = Number(part);
    if (n > 255) return null;
    ipVal = (ipVal << 8) | n;
  }
  return ipVal >>> 0;
}

export function octetsToIpv4(octets: [string, string, string, string]): string | null {
  if (octets.some((o) => o === '')) return null;
  const nums = octets.map((o) => Number(o));
  if (nums.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return null;
  return nums.join('.');
}

/** Auto-zeros host bits and returns canonical CIDR + human-readable range preview. */
export function canonicalizeSubnetClient(
  octets: [string, string, string, string],
  prefix: number,
): { cidr: string; startIp: string; endIp: string; count: number } | null {
  const ipStr = octetsToIpv4(octets);
  if (!ipStr || prefix < 1 || prefix > 32) return null;
  const ipVal = parseStrictIpv4(ipStr);
  if (ipVal === null) return null;
  const mask = prefixMask(prefix);
  const netVal = (ipVal & mask) >>> 0;
  const bcastVal = (netVal | (~mask >>> 0)) >>> 0;
  const startIp = u32ToIpv4(netVal);
  const endIp = u32ToIpv4(bcastVal);
  const count = Math.pow(2, 32 - prefix);
  return {
    cidr: `${startIp}/${prefix}`,
    startIp,
    endIp,
    count,
  };
}

/** Checks if two IPv4/CIDR strings overlap (share at least one address). */
export function cidrsOverlap(a: string, b: string): boolean {
  const parse = (s: string): [number, number] | null => {
    const t = s.trim();
    const [ipS, pS] = t.includes('/') ? t.split('/') : [t, '32'];
    const p = Number(pS);
    if (!Number.isInteger(p) || p < 1 || p > 32) return null;
    const ip = parseStrictIpv4(ipS);
    if (ip === null) return null;
    return [(ip & prefixMask(p)) >>> 0, p];
  };
  const pa = parse(a);
  const pb = parse(b);
  if (!pa || !pb) return false;
  const minMask = prefixMask(Math.min(pa[1], pb[1]));
  return ((pa[0] & minMask) >>> 0) === ((pb[0] & minMask) >>> 0);
}
