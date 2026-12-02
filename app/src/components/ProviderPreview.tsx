import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowRight, ArrowSquareOut, GearSix, Power, Wallet } from "@phosphor-icons/react";
import { type CSSProperties, useEffect, useState } from "react";
import { backend } from "../lib/backend";
import { useTraySnapshot } from "../hooks/useTraySnapshot";
import type { AccountUsageView, DashboardSnapshot, ExhaustionForecast, LocalSessionView, QuotaHistoryPoint, QuotaPace, QuotaView } from "../types/dashboard";
import type { AppSettings } from "../types/settings";
import { BrandMark } from "./BrandMark";
import { DashboardView } from "./Dashboard";
import "./ProviderPreview.css";

import { activeSubscriptions, quotaWindows, subscriptionPresets, type SubscriptionId, type WindowId } from "../lib/subscriptions";
type Quota = { id: WindowId; remaining: number; resetsAt: number; resetApproximate?: boolean; remainingCount?: number | null; totalCount?: number | null };
type Balance = { currency: string; total: string; granted: string | null; toppedUp: string | null };
type Snapshot = { observedAt: number; windows: Quota[] };
type Group = { name: string; quotas: Quota[] };
type SubscriptionSnapshot = {
  observedAt?: number;
  source?: string;
  cached?: boolean;
  groups: Group[];
  balances?: Balance[];
  available?: boolean;
  usage?: AccountUsageView;
  sessions?: LocalSessionView;
};
type ProviderInputs = {
  claude: Snapshot | null;
  antigravity: (SubscriptionSnapshot & { observedAt: number }) | null;
  subscriptions?: Record<string, SubscriptionSnapshot & { observedAt: number }>;
  trends?: { provider: string; group: string; window: WindowId; resetsAt: number;
    history: QuotaHistoryPoint[]; pace: QuotaPace | null; forecast: ExhaustionForecast | null }[];
};
type ProviderLocalUsage = { usage: AccountUsageView; sessions: LocalSessionView };
type LocalProvider = "claude" | "antigravity";
const sessionReaders: Record<LocalProvider, string> = {
  claude: "read_claude_local_usage",
  antigravity: "read_antigravity_local_usage",
};
const localUsageCache = new Map<LocalProvider, { time: number; request: Promise<ProviderLocalUsage | null> }>();

function readLocalUsage(provider: LocalProvider, refreshMs: number) {
  const cached = localUsageCache.get(provider);
  if (cached && Date.now() - cached.time < refreshMs) return cached.request;
  const request = invoke<ProviderLocalUsage | null>(sessionReaders[provider]);
  localUsageCache.set(provider, { time: Date.now(), request });
  void request.catch(() => {
    if (localUsageCache.get(provider)?.request === request) localUsageCache.delete(provider);
  });
  return request;
}

function validQuotas(quotas: Quota[]): boolean {
  return Array.isArray(quotas) && quotas.length > 0 && quotas.every(value =>
    Object.hasOwn(quotaWindows, value?.id) &&
    Number.isFinite(value.remaining) && value.remaining >= 0 && value.remaining <= 100 &&
    Number.isSafeInteger(value.resetsAt) && value.resetsAt >= 0);
}

const windowLabel = (id: WindowId) => `${quotaWindows[id].label}额度`;
const observedAt = Math.floor(Date.now() / 1000);

function sampleQuotas(weekly: number, short?: number): Quota[] {
  const quotas: Quota[] = [{ id: "seven_day", remaining: weekly, resetsAt: observedAt + 2 * 86400 }];
  if (short !== undefined) {
    quotas.push({ id: "five_hour", remaining: short, resetsAt: observedAt + 2 * 3600 });
  }
  return quotas;
}

const demoGroups: Partial<Record<SubscriptionId, Group[]>> = {
  overview: [{ name: "Codex", quotas: sampleQuotas(46) }],
  claude: [{ name: "Claude Code", quotas: sampleQuotas(81, 64) }],
  antigravity: [
    { name: "Gemini Models", quotas: sampleQuotas(58, 84) },
    { name: "Gemini Flash", quotas: sampleQuotas(91, 96) },
    { name: "Claude / GPT", quotas: sampleQuotas(65, 32) },
  ],
};

function demoClaudeUsage(): ProviderLocalUsage {
  const sessions = toDashboardSnapshot(undefined, observedAt, false).localSessions;
  const dailyUsageBuckets = [82_000, 138_000, 115_000, 206_000, 172_000].map((tokens, index) => {
    const day = new Date((observedAt - (4 - index) * 86400) * 1000);
    const startDate = [day.getFullYear(), String(day.getMonth() + 1).padStart(2, "0"), String(day.getDate()).padStart(2, "0")].join("-");
    return { startDate, tokens };
  });
  const tokens = { inputTokens: 148_000, cachedInputTokens: 92_000, outputTokens: 24_000, reasoningOutputTokens: 0 };
  sessions.monthlySummary = { ...sessions.monthlySummary, tokens, unpricedTokens: 172_000 };
  sessions.sessions = [{
    sessionId: "preview-claude-session", title: "梳理模型评测记录", projectPath: "D:/Work/model-eval",
    lastActiveAt: observedAt, primaryModel: "Claude Sonnet", tokens, monthlyTokens: tokens,
    equivalentCostUsd: null, monthlyEquivalentCostUsd: null, pricedTokens: 0, monthlyPricedTokens: 0,
    unpricedTokens: 172_000, monthlyUnpricedTokens: 172_000, childSessionCount: 0,
  }];
  return { usage: { lifetimeTokens: null, peakDailyTokens: 206_000, dailyUsageBuckets }, sessions };
}

function toDashboardSnapshot(quota: Quota | undefined, sampleTime: number, sample: boolean): DashboardSnapshot {
  const primaryQuota: QuotaView | null = quota ? {
    limitId: quota.id,
    label: windowLabel(quota.id),
    windowKind: "primary",
    usedPercent: 100 - quota.remaining,
    remainingPercent: quota.remaining,
    windowDurationMins: quotaWindows[quota.id].minutes,
    resetsAt: quota.resetsAt,
    planType: null,
  } : null;
  return {
    observedAt: sampleTime,
    isStale: false,
    connectionError: null,
    accountUsageError: null,
    primaryQuota,
    otherQuotas: [],
    accountUsage: null,
    forecast: null,
    quotaPace: null,
    quotaHistory: sample && quota ? [0.65, 0.48, 0.21, 0].map((fraction, index) => ({
      observedAt: sampleTime - (3 - index) * (quota.id === "seven_day" ? 28800 : 1800),
      remainingPercent: quota.remaining + (100 - quota.remaining) * fraction,
    })) : [],
    localSessions: {
      sessions: [],
      monthlySummary: {
        periodStart: new Date(new Date().getFullYear(), new Date().getMonth(), 1).getTime() / 1000,
        periodEnd: new Date(new Date().getFullYear(), new Date().getMonth() + 1, 1).getTime() / 1000,
        tokens: { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningOutputTokens: 0 },
        equivalentCostUsd: null,
        pricedTokens: 0,
        unpricedTokens: 0,
      },
      diagnostics: { scannedFiles: 0, skippedLines: 0, lastImportedAt: null, lastError: null },
    },
  };
}

function quotaPercent(quota: Quota | undefined) {
  return quota ? `${Math.round(quota.remaining)}%` : "—";
}

const dateFormatter = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false,
});

function dateTime(milliseconds: number) {
  return dateFormatter.format(milliseconds);
}

function shortReset(quota?: Quota) {
  return quota ? quota.resetsAt > 0 ? `${quota.resetApproximate ? "约 " : ""}${dateTime(quota.resetsAt * 1000)} 重置` : "重置时间未知" : "";
}

export function ProviderPreview({ compact, live = false, initialProvider = null, embedded = false, overview = false,
  codex, onNavigate, settings, onSaveSettings }: {
  compact: boolean; live?: boolean; initialProvider?: SubscriptionId | null; embedded?: boolean; overview?: boolean;
  codex?: DashboardSnapshot | null; onNavigate?: (id: SubscriptionId) => void;
  settings?: AppSettings; onSaveSettings?: (settings: AppSettings) => Promise<void>;
}) {
  const [selected, setSelected] = useState(initialProvider);
  const [trayPage, setTrayPage] = useState(0);
  const [groupName, setGroupName] = useState<string>();
  const [windowId, setWindowId] = useState<WindowId>("seven_day");
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [importError, setImportError] = useState(false);
  const [inputs, setInputs] = useState<ProviderInputs>();
  const tray = useTraySnapshot(live && compact);
  const [readError, setReadError] = useState(false);
  const [antigravityText, setAntigravityText] = useState("");
  const [saveStatus, setSaveStatus] = useState("");
  const [loadedSettings, setLoadedSettings] = useState<AppSettings>();
  const activeSettings = settings ?? loadedSettings;
  const registry = activeSubscriptions(activeSettings);
  const [localUsage, setLocalUsage] = useState<Partial<Record<LocalProvider, ProviderLocalUsage | null>>>({});
  const localClaude = live ? localUsage.claude : demoClaudeUsage();
  const localAnti = localUsage.antigravity;
  const claudeOff = activeSettings?.disabledSubscriptions?.includes("claude");
  const antiOff = activeSettings?.disabledSubscriptions?.includes("antigravity");
  const scanMs = (activeSettings?.sessionScanMins ?? 5) * 60_000;
  useEffect(() => {
    if (!live) return;
    let active = true;
    const refresh = () => {
      for (const provider of ["claude", "antigravity"] as const) {
        if ((!overview && selected !== provider) || (provider === "claude" ? claudeOff : antiOff)) continue;
        const setUsage = (value: ProviderLocalUsage | null) => {
          if (active) setLocalUsage(previous => ({ ...previous, [provider]: value }));
        };
        void readLocalUsage(provider, scanMs).then(setUsage).catch(() => setUsage(null));
      }
    };
    refresh();
    const timer = window.setInterval(refresh, scanMs);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [live, overview, selected, claudeOff, antiOff, scanMs]);
  useEffect(() => {
    if (!live || !compact || settings) return;
    let active = true;
    const refresh = () => void backend.getAppSettings().then(value => {
      if (active) setLoadedSettings(value);
    }).catch(() => undefined);
    refresh();
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(refresh, 5000);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      window.clearInterval(timer);
    };
  }, [live, compact, settings]);
  useEffect(() => {
    if (!live || !compact) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") void backend.hideTrayPanel();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [compact, live]);
  useEffect(() => {
    if (!live) return;
    let active = true;
    let requestId = 0;
    const subscription = "__TAURI_INTERNALS__" in window
      ? listen("providers://updated", () => void refresh()).catch(() => undefined)
      : undefined;
    async function refresh() {
      const request = ++requestId;
      try {
        const external = await invoke<ProviderInputs>("read_provider_snapshots", { includeTrends: selected !== null });
        if (!active || request !== requestId) return;
        setInputs(external);
        setReadError(false);
      } catch {
        if (active && request === requestId) setReadError(true);
      }
    }
    void refresh();
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(() => void refresh(), 5000);
    return () => {
      active = false;
      void subscription?.then(unlisten => unlisten?.());
      window.removeEventListener("focus", refresh);
      window.clearInterval(timer);
    };
  }, [live, selected]);
  const claudeSource = inputs?.subscriptions?.claude;
  const claude = live ? inputs?.claude ?? (claudeSource && {
    observedAt: claudeSource.observedAt, windows: claudeSource.groups?.[0]?.quotas,
  }) : snapshot;
  const validClaude = claude && Number.isFinite(claude.observedAt) && validQuotas(claude.windows) ? claude : null;
  const anti = inputs?.subscriptions?.antigravity ?? inputs?.antigravity;
  const antiGroups = anti && Number.isFinite(anti.observedAt) && Array.isArray(anti.groups)
    ? anti.groups.filter(group => typeof group?.name === "string" && validQuotas(group.quotas))
      .sort((a, b) => Number(b.name === "Gemini Models") - Number(a.name === "Gemini Models"))
    : [];
  const codexWeek = [codex?.primaryQuota, ...(codex?.otherQuotas ?? []), tray.snapshot?.weeklyQuota, tray.snapshot?.primaryQuota]
    .find(quota => quota?.windowDurationMins === 10080);
  const sourceData: Partial<Record<SubscriptionId, SubscriptionSnapshot>> = {
    ...inputs?.subscriptions,
    overview: { observedAt: (codex?.observedAt ?? tray.snapshot?.observedAt ?? 0) * 1000,
      groups: codexWeek ? [{ name: "Codex", quotas: [
        { id: "seven_day", remaining: codexWeek.remainingPercent, resetsAt: codexWeek.resetsAt },
      ] }] : [] },
    claude: { observedAt: validClaude?.observedAt, source: claudeSource?.source, cached: claudeSource?.cached,
      groups: validClaude ? [{ name: "Claude Code", quotas: validClaude.windows }] : [] },
    antigravity: { observedAt: anti?.observedAt, source: anti?.source, cached: anti?.cached, groups: antiGroups },
  };
  for (const custom of activeSettings?.customSubscriptions ?? []) {
    if (custom.remaining === null || (custom.connector && subscriptionPresets[custom.connector].api)) continue;
    sourceData[custom.id as SubscriptionId] = {
      observedAt: custom.updatedAt ?? undefined, source: "manual",
      groups: [{ name: custom.name, quotas: [{ id: custom.window, remaining: custom.remaining, resetsAt: 0 }] }],
    };
  }
  const sources = registry.map(subscription => ({
    ...subscription,
    liveSource: ["cli", "api", "desktop"].includes(sourceData[subscription.id]?.source ?? ""),
    desktopSource: sourceData[subscription.id]?.source === "desktop",
    cached: sourceData[subscription.id]?.cached,
    balances: sourceData[subscription.id]?.balances,
    available: sourceData[subscription.id]?.available,
    observed: sourceData[subscription.id]?.observedAt,
    groups: live || subscription.id.startsWith("custom-") || (subscription.id === "overview" && codexWeek)
      ? (sourceData[subscription.id]?.groups ?? []).filter(group => typeof group?.name === "string" && validQuotas(group.quotas))
      : demoGroups[subscription.id] ?? [],
  }));
  const provider = sources.find(source => source.id === selected);

  if (provider?.connector === "deepseek") {
    return <div className="page-scroll balance-detail">
      <header className="page-header">
        <div><span className="eyebrow">DeepSeek 官方 API</span><h1>{provider.name} 余额</h1>
          <p>{provider.observed ? `采集于 ${dateTime(provider.observed)}` : "请在订阅管理中连接 API Key。"}</p>
        </div>
      </header>
      {provider.balances?.map(balance => <section className="panel" key={balance.currency}>
        <span>账户总余额 · {balance.currency}</span>
        <strong>{balance.total}</strong>
        <dl>
          <div><dt>充值余额</dt><dd>{balance.toppedUp ?? "—"}</dd></div>
          <div><dt>赠送余额</dt><dd>{balance.granted ?? "—"}</dd></div>
          <div><dt>账户状态</dt><dd>{provider.available === undefined ? "—" : provider.available ? "可用" : "暂不可用"}</dd></div>
        </dl>
      </section>)}
      <a href={subscriptionPresets.deepseek.consoleUrl} target="_blank" rel="noreferrer">打开 DeepSeek 开放平台</a>
    </div>;
  }
  if (provider) {
    const imported = selected === "claude" ? validClaude : undefined;
    const isCustom = provider.id.startsWith("custom-");
    const group = provider.groups.find(group => group.name === groupName)
      ?? provider.groups.find(group => group.name === provider.primaryGroup)
      ?? (provider.primaryGroup ? undefined : provider.groups[0]);
    const quotas = imported?.windows ?? group?.quotas ?? [];
    const quota = quotas.find(value => value.id === windowId) ?? quotas[0];
    const collectedAt = provider.observed;
    const quotaSnapshot = toDashboardSnapshot(quota, collectedAt ? Math.floor(collectedAt / 1000) : observedAt, !live && !imported);
    const sourceUsage = sourceData[provider.id];
    if (sourceUsage?.usage) quotaSnapshot.accountUsage = sourceUsage.usage;
    if (sourceUsage?.sessions) quotaSnapshot.localSessions = sourceUsage.sessions;
    const trend = inputs?.trends?.find(value => value.provider === provider.id
      && value.group === group?.name && value.window === quota?.id && value.resetsAt === quota?.resetsAt);
    if (trend) {
      quotaSnapshot.quotaHistory = trend.history;
      quotaSnapshot.forecast = trend.forecast;
      quotaSnapshot.quotaPace = trend.pace;
    }
    if (selected === "claude" && localClaude) {
      quotaSnapshot.accountUsage = localClaude.usage;
      quotaSnapshot.localSessions = localClaude.sessions;
    } else if (live && selected === "antigravity") {
      if (localAnti) {
        quotaSnapshot.accountUsage = localAnti.usage;
        quotaSnapshot.localSessions = localAnti.sessions;
      } else {
        quotaSnapshot.accountUsageError = localAnti === undefined ? "正在读取本机 Antigravity 用量。" : "尚未找到本机 Antigravity 用量记录。";
      }
    }
    const quotaMetrics = [
      ...(provider.modelGroups && group ? [{ label: "模型组", value: group.name }] : []),
      ...(quota?.remainingCount != null && quota.totalCount != null ? [{
        label: "剩余额度", value: `${quota.remainingCount.toLocaleString("zh-CN")} / ${quota.totalCount.toLocaleString("zh-CN")}`,
      }] : []),
      { label: "采集时间", value: collectedAt ? dateTime(collectedAt) : !live ? dateTime(observedAt * 1000) : "待采集" },
    ];
    if (selected === "claude" && localClaude) {
      const { inputTokens, outputTokens } = localClaude.sessions.monthlySummary.tokens;
      quotaMetrics.push({ label: "本月本机 Token", value: new Intl.NumberFormat("zh-CN").format(inputTokens + outputTokens) });
      quotaMetrics.push({ label: "本月本机会话", value: String(localClaude.sessions.sessions.filter(session =>
        session.monthlyTokens.inputTokens + session.monthlyTokens.outputTokens > 0).length) });
    }
    return (
      <DashboardView
        snapshot={quotaSnapshot}
        embedded={embedded}
        settings={settings}
        onSaveSettings={onSaveSettings}
        loading={false} refreshing={false} error={null} onRefresh={() => undefined}
        preview={{
          provider: provider.name,
          usageScope: selected === "claude" || selected === "antigravity" ? "Token · 本机" : undefined,
          quotaMetrics,
          showSessionTitles: selected === "antigravity",
          onRescan: live && (selected === "antigravity" || selected === "claude") ? async () => {
            try {
              const value = await readLocalUsage(selected, 0);
              setLocalUsage(previous => ({ ...previous, [selected]: value }));
            } catch {
              setReadError(true);
            }
          } : undefined,
          sessionUnavailable: isCustom ? (provider.connector && subscriptionPresets[provider.connector].api
            ? "套餐接口提供模型组额度。逐会话用量由使用该 Key 的客户端记录。"
            : "订阅额度由控制台查看并手动填写。")
            : live && selected === "antigravity" && !localAnti
              ? (localAnti === undefined ? "正在读取本机 Antigravity 会话。" : "尚未找到本机 Antigravity 会话记录。")
            : live && selected === "claude" && localUsage.claude === undefined ? "正在读取本机 Claude Code 会话。" : undefined,
          source: live ? (provider.desktopSource ? "Antigravity 桌面版 · 模型额度"
            : provider.liveSource ? (isCustom ? "套餐 API · 自动刷新" : "官方 CLI · 自动刷新") : provider.source)
            : imported ? "已导入额度快照" : `示例数据 · ${provider.source}`,
          status: live ? (!quota ? "待采集"
            : quota.resetsAt > 0 && quota.resetsAt <= Date.now() / 1000 ? "上次记录" : "已读取额度") : undefined,
          onBack: () => setSelected(null),
          controls: (
            <div className="provider-detail-controls">
              {provider.connector && <a href={subscriptionPresets[provider.connector].consoleUrl} target="_blank" rel="noreferrer">打开供应商控制台</a>}
              {provider.modelGroups && provider.groups.length > 0 ? (
                <div className="provider-model-groups" aria-label="模型组额度">
                  {provider.groups.map(value => (
                    <section className="provider-model-group" key={value.name}>
                      <h2>{value.name}</h2>
                      <div role="group" aria-label={value.name}>
                        {value.quotas.map(window => (
                          <button type="button" key={window.id}
                            aria-pressed={group === value && quota?.id === window.id}
                            onClick={() => { setGroupName(value.name); setWindowId(window.id); }}>
                            <small>{windowLabel(window.id)}</small>
                            <strong>{quotaPercent(window)}</strong>
                          </button>
                        ))}
                      </div>
                    </section>
                  ))}
                </div>
              ) : quotas.length > 1 && (
                <div role="group" aria-label="额度窗口">
                  {quotas.map(value => (
                    <button type="button" key={value.id} aria-pressed={quota.id === value.id}
                      onClick={() => setWindowId(value.id)}>{windowLabel(value.id)}</button>
                  ))}
                </div>
              )}
              {live && selected === "antigravity" && (
                <details>
                  <summary>更新 Antigravity 额度</summary>
                  <form onSubmit={async event => {
                    event.preventDefault();
                    const groups = antigravityText.trim().split(/\r?\n/).map(line => {
                      const [name, weekly, short, weekReset, shortResetText] = line.split(",").map(value => value.trim());
                      function resetTime(value: string | undefined) {
                        if (!value) return 0;
                        return Date.parse(value.replace(" ", "T")) / 1000;
                      }
                      const quotas: Quota[] = [];
                      if (weekly) quotas.push({ id: "seven_day", remaining: Number(weekly), resetsAt: resetTime(weekReset) });
                      if (short) quotas.push({ id: "five_hour", remaining: Number(short), resetsAt: resetTime(shortResetText) });
                      return { name, quotas };
                    });
                    if (groups.some(group => !group.name || !validQuotas(group.quotas))) {
                      setSaveStatus("请检查模型组和剩余百分比");
                      return;
                    }
                    try {
                      const saved = await invoke<NonNullable<ProviderInputs["antigravity"]>>("save_antigravity_snapshot", { groups });
                      setInputs(previous => ({
                        claude: previous?.claude ?? null, antigravity: saved,
                        subscriptions: { ...previous?.subscriptions, antigravity: saved },
                        trends: previous?.trends,
                      }));
                      setSaveStatus("已保存");
                    } catch {
                      setSaveStatus("保存失败");
                    }
                  }}>
                    <label>每行填写模型组、一周剩余百分比、5 小时剩余百分比，用英文逗号隔开
                      <textarea value={antigravityText} onChange={event => setAntigravityText(event.target.value)} rows={3}
                        placeholder="Gemini Models,89,95,2026-12-08 15:11,2026-12-02 04:03" required />
                    </label>
                    <small>最后两列可填本地重置时间，格式为 YYYY-MM-DD HH:mm。</small>
                    <button type="submit">保存额度</button>
                    {saveStatus && <small role="status">{saveStatus}</small>}
                  </form>
                </details>
              )}
              {selected === "claude" && !live && !embedded && (
                <label>导入 Claude Code 额度快照
                  <input type="file" accept=".json,application/json" onChange={async event => {
                    const file = event.currentTarget.files?.[0];
                    if (!file) return;
                    try {
                      const data = JSON.parse(await file.text()) as Snapshot;
                      if (!Number.isFinite(data?.observedAt) || !Array.isArray(data.windows) ||
                        !data.windows.length || !data.windows.every(value =>
                          Object.hasOwn(quotaWindows, value?.id) &&
                          Number.isFinite(value.remaining) && value.remaining >= 0 && value.remaining <= 100 &&
                          Number.isSafeInteger(value.resetsAt) && value.resetsAt > 0)) {
                        throw new Error("Invalid quota snapshot");
                      }
                      setSnapshot(data);
                      setImportError(false);
                    } catch {
                      setImportError(true);
                    }
                  }} />
                  {importError && <span role="alert">无法读取额度快照</span>}
                </label>
              )}
            </div>
          ),
        }}
      />
    );
  }

  const open = (id: SubscriptionId) => {
    if (onNavigate) onNavigate(id);
    else if (live && compact) void invoke("open_provider_dashboard", { provider: id }).catch(() => setReadError(true));
    else {
      setGroupName(undefined);
      setWindowId("seven_day");
      setSelected(id);
    }
  };

  const rows = sources.map(({ id, name, groups, windows, source, observed, modelGroups, liveSource, primaryGroup, connector, balances, cached }) => {
    const mainGroup = primaryGroup ? groups.find(group => group.name === primaryGroup) : groups[0];
    const quotas = mainGroup?.quotas ?? [];
    const weekly = quotas.find(value => value.id === windows[0]);
    const short = quotas.find(value => value.id === windows[1]);
    const refreshMins = Math.max(activeSettings?.accountRefreshMins ?? 1,
      id === "claude" && /^(Mac|Win)/.test(navigator.platform) ? 5 : 1);
    const stale = cached || (id === "overview" && (codex?.isStale ?? tray.snapshot?.isStale))
      || (liveSource && observed && Date.now() - observed > refreshMins * 60_000 + 40_000)
      || [weekly, short].some(quota => quota && quota.resetsAt > 0 && quota.resetsAt <= Date.now() / 1000);
    return { id, name, groups, weekly, short, observed, stale, modelGroups, source, windows, liveSource, primaryGroup,
      isBalance: connector === "deepseek", balance: balances?.[0],
    };
  });
  const groupedRows = rows.filter(row => row.modelGroups && row.groups.length > 0);
  const trayPageSize = 3;
  const pageCount = Math.ceil(rows.length / trayPageSize);
  const currentPage = Math.min(trayPage, Math.max(0, pageCount - 1));
  const visibleRows = overview ? rows : rows.slice(currentPage * trayPageSize, (currentPage + 1) * trayPageSize);
  const groupedPreview = overview ? groupedRows : groupedRows
    .filter(row => visibleRows.includes(row) && !(compact && row.id === "antigravity"))
    .slice(0, 1);
  const desktopPreview = new URLSearchParams(window.location.search).has("desktopPreview");
  const tokenLabel = (usage?: AccountUsageView | null) => {
    const latest = usage?.dailyUsageBuckets.at(-1);
    return latest ? `${new Intl.NumberFormat("zh-CN", { notation: "compact", maximumFractionDigits: 1 }).format(latest.tokens)} · ${latest.startDate.slice(5)}` : "—";
  };
  const usageById: Record<string, AccountUsageView | null | undefined> = Object.fromEntries(
    Object.entries(sourceData).map(([id, source]) => [id, source?.usage]),
  );
  usageById.overview = codex?.accountUsage;
  usageById.claude = localClaude?.usage;
  usageById.antigravity = localAnti?.usage;

  return (
    <section className={overview ? "page-scroll subscriptions-home" : `subscriptions-flyout${compact ? " flyout-compact" : ""}${live ? " flyout-native" : ""}`}>
      <header className={overview ? "page-header subscriptions-header" : "flyout-header"}>
        {overview ? (
          <div><span className="eyebrow">QuotaDial</span><h1>订阅总览</h1><p>查看各订阅余额、重置时间及最近用量。</p></div>
        ) : <div className="flyout-brand"><span className="brand-mark"><BrandMark /></span><strong>额度速览</strong></div>}
        {!live && <small className="source-note">示例数据 {overview &&
          <a href={"__TAURI_INTERNALS__" in window ? "?preview=tray" : "tray-preview.html"}>托盘预览</a>}</small>}
        {desktopPreview && overview && <a className="source-note" href="?desktopPreview=1&view=tray">托盘预览</a>}
        {!overview && live && !desktopPreview && <button className="provider-tool-button" type="button" title="设置" aria-label="设置"
          onClick={() => void backend.openDashboard("settings").catch(() => setReadError(true))}><GearSix size={17} /></button>}
      </header>

      <div className="subscription-matrix" aria-label="各软件剩余额度">
        <div className="subscription-columns" aria-hidden="true">
          <span>订阅</span><span>主要额度</span><span>次要额度</span>
          {overview && <span>数据状态</span>}<span />
        </div>
        {visibleRows.length === 0 && <p className="source-note">在设置中添加订阅</p>}
        {visibleRows.map(row => {
          const { id, name, weekly, short, observed, stale, windows, balance, isBalance } = row;
          const balanceLabel = balance ? `${balance.currency} ${balance.total}` : "—";
          const outer = weekly ?? short;
          const dual = Boolean(weekly && short);
          const style = {
            "--quota-remaining": `${(outer?.remaining ?? 0) * 3.6}deg`,
            "--short-remaining": `${(short?.remaining ?? 0) * 3.6}deg`,
          } as CSSProperties;
          const manual = id.startsWith("custom-") && !row.liveSource;
          const status = !outer && !balance ? "待采集" : stale ? "上次记录" : manual ? "手动额度" : "已采集";
          return (
            <button key={id} type="button" className="subscription-row"
              aria-label={isBalance ? `${name} 使用详情，余额 ${balanceLabel}` :
                `${name} 使用详情，${quotaWindows[windows[0]].label} ${quotaPercent(weekly)}${short ? `，${quotaWindows[short.id].label} ${quotaPercent(short)}` : ""}`}
              onClick={() => open(id)}>
              <span className="subscription-name">
                {isBalance ? <Wallet size={24} aria-hidden="true" /> :
                  <span className={`provider-dial${dual ? " dual" : ""}${!weekly ? " short" : ""}`} style={style} aria-hidden="true" />}
                <span><strong>{name}</strong><small className={stale ? "source-stale" : ""}>
                  {row.primaryGroup ? "Gemini 模型组" : overview ? row.source : status}
                </small></span>
              </span>
              <span className="subscription-window"><strong>{isBalance ? balanceLabel : quotaPercent(weekly)}</strong>
                {compact && !isBalance && weekly && <progress aria-label={`${quotaWindows[weekly.id].label}已用`} max={100} value={100 - weekly.remaining} />}
                <small>{isBalance ? "账户余额" : `${quotaWindows[windows[0]].label} ${shortReset(weekly)}`}</small></span>
              <span className="subscription-window"><strong>{quotaPercent(short)}</strong>
                {compact && short && <progress aria-label={`${quotaWindows[short.id].label}已用`} max={100} value={100 - short.remaining} />}
                <small>{short ? `${quotaWindows[short.id].label} ${shortReset(short)}` : ""}</small></span>
              {overview && <span className="subscription-observation"><strong className={stale ? "source-stale" : ""}>{status}</strong>
                <small>{observed ? dateTime(observed) : !live ? dateTime(observedAt * 1000) : "—"}</small></span>}
              <ArrowRight size={overview ? 17 : 13} />
            </button>
          );
        })}
      </div>

      {groupedPreview.map(row => (
        <section key={row.id} className="model-summary" aria-label={`${row.name} 模型组额度`}>
          <header><h2>{row.name} 模型组</h2><span>{row.windows.map(id => quotaWindows[id].label).join(" / ")}</span></header>
          <ul>{row.groups.slice(0, overview ? undefined : 3).map(group => (
            <li key={group.name}>
              <strong title={group.name}>{group.name}</strong>
              {row.windows.map(window => {
                const quota = group.quotas.find(value => value.id === window);
                return <span className="model-window" key={window}>
                  <b>{quotaPercent(quota)}</b><small>{quota?.resetsAt ? shortReset(quota) : "—"}</small>
                </span>;
              })}
            </li>
          ))}</ul>
          {!overview && row.groups.length > 3 && <small>另有 {row.groups.length - 3} 组，点击订阅查看。</small>}
        </section>
      ))}

      {overview ? (
        <section className="recent-subscription-usage">
          <h2>最近 Token 用量</h2>
          <div>
            {registry.map(subscription => (
              <section key={subscription.id}><h3>{subscription.name} {(subscription.usage === "local" || subscription.id === "antigravity") && <small>本机</small>}</h3>
                {subscription.id.startsWith("custom-") ? <span>{subscription.source}</span>
                  : <strong>{tokenLabel(usageById[subscription.id])}</strong>}
              </section>
            ))}
          </div>
        </section>
      ) : (
        <footer className="flyout-footer">
          <span>{readError ? "额度读取失败" : "外圈 主要额度 · 内圈 次要额度"}</span>
          {live && !desktopPreview ? (
            <div className="provider-tools">
              {pageCount > 1 && <button className="provider-tool-button" style={{ width: "auto", paddingInline: 6 }}
                type="button" aria-label="下一页订阅" onClick={() => setTrayPage((currentPage + 1) % pageCount)}>
                {currentPage + 1}/{pageCount} →
              </button>}
              <button className="provider-tool-button" type="button" aria-label="打开主窗口" title="打开主窗口"
                onClick={() => void backend.openDashboard().catch(() => setReadError(true))}><ArrowSquareOut size={16} /></button>
              <button className="provider-tool-button" type="button" aria-label="退出 QuotaDial" title="退出 QuotaDial"
                onClick={() => void backend.quitApp().catch(() => setReadError(true))}><Power size={16} /></button>
            </div>
          ) : <>{pageCount > 1 && <button type="button" className="provider-tool-button" style={{ width: "auto" }}
            aria-label="下一页订阅" onClick={() => setTrayPage((currentPage + 1) % pageCount)}>{currentPage + 1}/{pageCount} →</button>}
            <a href={desktopPreview ? "?desktopPreview=1" : "?preview=main"} target="_top">主窗口预览</a></>}
        </footer>
      )}
    </section>
  );
}
