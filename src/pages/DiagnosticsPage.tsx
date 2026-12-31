import { useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Play,
  RefreshCw,
  XCircle,
} from 'lucide-react';
import { api } from '../api';
import type { DiagnosticsResult, LocalConfig, NetworkSnapshot } from '../types';

interface Props {
  snapshot: NetworkSnapshot | null;
  config: LocalConfig;
  onRefresh: () => void;
  onNotify: (msg: string, isError?: boolean) => void;
}

export function DiagnosticsPage({ snapshot, onRefresh, onNotify }: Props) {
  const [target, setTarget] = useState('223.5.5.5:53');
  const [diag, setDiag] = useState<DiagnosticsResult | null>(null);
  const [running, setRunning] = useState(false);

  const handleProbe = async () => {
    const trimmed = target.trim();
    if (!trimmed) return;
    setRunning(true);
    try {
      const res = await api.runDiagnostics([trimmed], []);
      setDiag(res);
    } catch (e) {
      onNotify(String(e), true);
    } finally {
      setRunning(false);
    }
  };

  const handleExport = async () => {
    try {
      const path = await api.exportDiagnosticsWithDialog();
      if (path) onNotify(`已导出诊断报告：${path}`);
    } catch (e) {
      onNotify(String(e), true);
    }
  };

  return (
    <div className="space-y-4 pb-6">
      {/* Quick connectivity test */}
      <section className="rounded-2xl border border-slate-200 bg-white p-4 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold">出口与连通性测试</h2>
            <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
              检测任意 IP 或域名当前实际走哪张网卡以及 TCP 是否可达。
            </p>
          </div>
          <button
            onClick={handleExport}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 px-3 py-1.5 text-xs text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            <Download className="h-3.5 w-3.5" />
            导出诊断报告
          </button>
        </div>

        <div className="mt-3 flex gap-2">
          <input
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && handleProbe()}
            placeholder="输入 IP:端口 或 域名:端口，例如 172.16.0.1:443 或 223.5.5.5:53"
            className="w-full rounded-xl border border-slate-200 bg-white px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
          />
          <button
            onClick={handleProbe}
            disabled={running}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-50"
          >
            <Play className="h-3 w-3 fill-current" />
            {running ? '测试中...' : '测试出口与连通性'}
          </button>
        </div>

        {diag && diag.results.length > 0 && (
          <div className="mt-3 overflow-x-auto rounded-xl border border-slate-200 dark:border-slate-800">
            <table className="w-full text-left text-xs">
              <thead className="bg-slate-50 text-slate-500 dark:bg-slate-800">
                <tr>
                  <th className="px-3 py-2">目标</th>
                  <th className="px-3 py-2">解析 IP</th>
                  <th className="px-3 py-2">实际出口网卡</th>
                  <th className="px-3 py-2">状态</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 dark:divide-slate-800">
                {diag.results.map((r) => (
                  <tr key={r.target}>
                    <td className="px-3 py-2 font-mono">{r.target}</td>
                    <td className="px-3 py-2 font-mono text-slate-500">{r.resolvedIp ?? '-'}</td>
                    <td className="px-3 py-2 font-medium">{r.bestInterfaceAlias ?? '-'}</td>
                    <td className="px-3 py-2">
                      {r.reachable ? (
                        <span className="inline-flex items-center gap-1 text-emerald-600">
                          <CheckCircle2 className="h-3.5 w-3.5" />
                          可达（{r.latencyMs} ms）
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-rose-600">
                          <XCircle className="h-3.5 w-3.5" />
                          {r.error ?? '不可达'}
                        </span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {diag?.hints && diag.hints.length > 0 && (
          <div className="mt-2.5 space-y-1.5">
            {diag.hints.map((h, i) => (
              <div
                key={i}
                className="flex items-start gap-2 rounded-lg bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
              >
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>{h}</span>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Active IPv4 routes */}
      <section className="rounded-2xl border border-slate-200 bg-white p-4 shadow-xs dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center justify-between">
          <h3 className="text-sm font-semibold">当前关键 IPv4 路由（0.0.0.0/0 与已指定目标）</h3>
          <button
            onClick={onRefresh}
            className="inline-flex items-center gap-1 text-xs text-slate-500 hover:text-slate-800 dark:hover:text-slate-200"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            刷新
          </button>
        </div>

        <div className="mt-3 overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-slate-200 text-slate-500 dark:border-slate-800">
              <tr>
                <th className="py-2 pr-4">目标网段 / IP</th>
                <th className="py-2 pr-4">网卡名称</th>
                <th className="py-2 pr-4">下一跳网关</th>
                <th className="py-2">路由跃点数</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100 font-mono dark:divide-slate-800/70">
              {(snapshot?.relevantRoutes ?? []).length === 0 ? (
                <tr>
                  <td colSpan={4} className="py-4 text-center font-sans text-slate-400">
                    暂无相关路由记录
                  </td>
                </tr>
              ) : (
                snapshot!.relevantRoutes.map((r, i) => (
                  <tr key={`${r.destinationPrefix}-${r.interfaceIndex}-${i}`}>
                    <td className="py-2 pr-4 font-medium">{r.destinationPrefix}</td>
                    <td className="py-2 pr-4 font-sans">
                      {r.interfaceAlias || `#${r.interfaceIndex}`}
                    </td>
                    <td className="py-2 pr-4">{r.nextHop}</td>
                    <td className="py-2">{r.routeMetric}</td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </section>

      <div className="rounded-xl border border-slate-200 bg-slate-50 px-4 py-3 text-xs text-slate-500 dark:border-slate-800 dark:bg-slate-900/60 dark:text-slate-400">
        本工具仅管理 IPv4 临时路由与物理网络出口优先级，不修改系统 DNS、VPN、代理或 IPv6。重启后临时路由自动失效（若开启「开机自动分流」，后台服务会在开机后重新应用）。
      </div>
    </div>
  );
}
