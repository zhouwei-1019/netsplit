import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { RefreshCw, Route, Split, Stethoscope } from 'lucide-react';
import { api } from './api';
import { SplitPage } from './pages/SplitPage';
import { DiagnosticsPage } from './pages/DiagnosticsPage';
import type { LocalConfig, NetworkSnapshot, PageKey } from './types';

const DEFAULT_CONFIG: LocalConfig = {
  schemaVersion: 2,
  ruleName: '',
  exitRules: [],
  networks: [],
  internalInterfaceGuid: null,
  internalInterfaceAlias: '',
  gatewayOverride: null,
  probes: { internal: [], external: ['223.5.5.5:53'] },
  notifyOnChange: true,
  autoStart: true,
  autoApplyOnBoot: false,
};

export default function App() {
  const [page, setPage] = useState<PageKey>('split');
  const [snapshot, setSnapshot] = useState<NetworkSnapshot | null>(null);
  const [config, setConfig] = useState<LocalConfig>(DEFAULT_CONFIG);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState<{ msg: string; isError: boolean } | null>(null);

  const notify = useCallback((msg: string, isError = false) => {
    setToast({ msg, isError });
    setTimeout(() => {
      setToast((cur) => (cur?.msg === msg ? null : cur));
    }, 4500);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const [snap, cfg, autostart] = await Promise.all([
        api.getSnapshot(),
        api.getConfig(),
        api.getAutostart().catch(() => false),
      ]);
      setSnapshot(snap);
      setConfig({ ...cfg, autoStart: autostart });
    } catch (e) {
      notify(String(e), true);
    }
  }, [notify]);

  useEffect(() => {
    refresh();
    const unsubNet = listen<NetworkSnapshot>('network-changed', (ev) => {
      setSnapshot(ev.payload);
    });
    const unsubNav = listen<string>('navigate', (ev) => {
      if (ev.payload === 'diagnostics') setPage('diagnostics');
      else setPage('split');
    });
    return () => {
      unsubNet.then((f) => f());
      unsubNav.then((f) => f());
    };
  }, [refresh]);

  const handleSaveAndApply = async (draft: LocalConfig) => {
    setBusy(true);
    try {
      const snap = await api.saveAndApplySplit(draft);
      setConfig(draft);
      setSnapshot(snap);
      notify('分流已开启');
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  };

  const handleDisable = async () => {
    setBusy(true);
    try {
      const msg = await api.disableSplit();
      await refresh();
      notify(msg);
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  };

  const handleCleanupLegacy = async () => {
    setBusy(true);
    try {
      const msg = await api.cleanupLegacyState();
      await refresh();
      notify(msg);
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  };

  const statusPill = (() => {
    switch (snapshot?.status.kind) {
      case 'active':
        return {
          text: '分流运行中',
          dot: 'bg-emerald-500',
          cls: 'bg-emerald-50 text-emerald-700 border-emerald-200 dark:bg-emerald-950/50 dark:text-emerald-300 dark:border-emerald-800',
        };
      case 'staleNetworkChanged':
        return {
          text: '网络已变化',
          dot: 'bg-amber-500',
          cls: 'bg-amber-50 text-amber-700 border-amber-200 dark:bg-amber-950/50 dark:text-amber-300 dark:border-amber-800',
        };
      case 'legacyDetected':
        return {
          text: '待清理旧记录',
          dot: 'bg-amber-500',
          cls: 'bg-amber-50 text-amber-700 border-amber-200 dark:bg-amber-950/50 dark:text-amber-300 dark:border-amber-800',
        };
      case 'error':
        return {
          text: '状态异常',
          dot: 'bg-rose-500',
          cls: 'bg-rose-50 text-rose-700 border-rose-200 dark:bg-rose-950/50 dark:text-rose-300 dark:border-rose-800',
        };
      default:
        return {
          text: '未开启',
          dot: 'bg-slate-400',
          cls: 'bg-slate-100 text-slate-600 border-slate-200 dark:bg-slate-800 dark:text-slate-300 dark:border-slate-700',
        };
    }
  })();

  return (
    <div className="flex h-full flex-col overflow-hidden bg-slate-50 text-slate-900 dark:bg-slate-950 dark:text-slate-100">
      {/* Compact top header */}
      <header className="flex shrink-0 items-center justify-between gap-4 border-b border-slate-200 bg-white px-5 py-3 dark:border-slate-800 dark:bg-slate-900">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-600 text-white shadow-xs">
            <Split className="h-4 w-4" />
          </div>
          <div className="leading-tight">
            <div className="flex items-center gap-2">
              <span className="text-sm font-semibold">NetSplit</span>
              <span
                className={`rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                  snapshot?.daemonConnected
                    ? 'bg-emerald-50 text-emerald-700 dark:bg-emerald-950/60 dark:text-emerald-300'
                    : 'bg-amber-50 text-amber-700 dark:bg-amber-950/60 dark:text-amber-300'
                }`}
              >
                {snapshot?.daemonConnected ? '服务就绪' : '只读模式'}
              </span>
            </div>
            <p className="text-[11px] text-slate-400">网络出口分流工具</p>
          </div>
        </div>

        {/* 2-tab pill switcher */}
        <nav className="flex rounded-xl bg-slate-100 p-1 dark:bg-slate-800">
          <button
            onClick={() => setPage('split')}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3.5 py-1.5 text-xs font-medium transition ${
              page === 'split'
                ? 'bg-white text-slate-900 shadow-2xs dark:bg-slate-900 dark:text-white'
                : 'text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200'
            }`}
          >
            <Route className="h-3.5 w-3.5" />
            出口分流
          </button>
          <button
            onClick={() => setPage('diagnostics')}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3.5 py-1.5 text-xs font-medium transition ${
              page === 'diagnostics'
                ? 'bg-white text-slate-900 shadow-2xs dark:bg-slate-900 dark:text-white'
                : 'text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200'
            }`}
          >
            <Stethoscope className="h-3.5 w-3.5" />
            路由与诊断
          </button>
        </nav>

        <div className="flex items-center gap-2">
          <span
            className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium ${statusPill.cls}`}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${statusPill.dot}`} />
            {statusPill.text}
          </span>
          <button
            onClick={refresh}
            disabled={busy}
            title="刷新网卡与路由状态"
            className="rounded-lg border border-slate-200 p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800 dark:border-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${busy ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </header>

      {/* Main content */}
      <main className="relative flex-1 overflow-y-auto px-5 py-4">
        {toast && (
          <div
            className={`fixed right-5 top-16 z-50 max-w-md rounded-xl border px-4 py-2.5 text-xs font-medium shadow-lg ${
              toast.isError
                ? 'border-rose-200 bg-rose-50 text-rose-800 dark:border-rose-800 dark:bg-rose-950 dark:text-rose-200'
                : 'border-emerald-200 bg-emerald-50 text-emerald-800 dark:border-emerald-800 dark:bg-emerald-950 dark:text-emerald-200'
            }`}
          >
            {toast.msg}
          </div>
        )}

        <div className="mx-auto max-w-4xl">
          {page === 'split' ? (
            <SplitPage
              snapshot={snapshot}
              config={config}
              busy={busy}
              onConfigChange={setConfig}
              onSaveAndApply={handleSaveAndApply}
              onDisable={handleDisable}
              onCleanupLegacy={handleCleanupLegacy}
              onNotify={notify}
            />
          ) : (
            <DiagnosticsPage
              snapshot={snapshot}
              config={config}
              onRefresh={refresh}
              onNotify={notify}
            />
          )}
        </div>
      </main>
    </div>
  );
}
