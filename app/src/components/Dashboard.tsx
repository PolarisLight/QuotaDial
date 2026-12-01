import { activeSubscriptions, isSubscriptionId } from "../lib/subscriptions";
import { ArrowClockwise, CloudSlash, WarningCircle } from "@phosphor-icons/react";
import { type ReactNode, useEffect, useState } from "react";
import { useDashboard } from "../hooks/useDashboard";
import { backend } from "../lib/backend";
import { summarizeMonthlyValue } from "../lib/costSummary";
import type { DashboardSnapshot } from "../types/dashboard";
import {
  DEFAULT_APP_SETTINGS,
  type AppSettings,
} from "../types/settings";
import { AppSidebar, type DashboardDestination, type ProviderDestination } from "./AppSidebar";
import { QuotaCard } from "./QuotaCard";
import { SessionDetails } from "./SessionDetails";
import { SettingsPage } from "./SettingsPage";
import { UsageForecastPanel } from "./UsageForecastPanel";

interface DashboardViewProps {
  snapshot: DashboardSnapshot | null;
  loading: boolean;
  refreshing: boolean;
  error: string | null;
  onRefresh: () => void;
  settings?: AppSettings;
  version?: string;
  destination?: DashboardDestination;
  onNavigate?: (destination: DashboardDestination) => void;
  onSaveSettings?: (settings: AppSettings) => Promise<void>;
  preview?: { provider: string; source: string; status?: string; controls: ReactNode; onBack: () => void;
    usageScope?: string; sessionUnavailable?: string; showSessionTitles?: boolean; onRescan?: () => Promise<void>; quotaMetrics?: { label: string; value: string }[]; };
  embedded?: boolean;
  providerPage?: ReactNode;
  homePage?: ReactNode;
  multiProvider?: boolean;
}

export function DashboardView({
  snapshot,
  loading,
  refreshing,
  error,
  onRefresh,
  settings = DEFAULT_APP_SETTINGS,
  version = "0.1.3",
  destination = "overview",
  onNavigate = () => undefined,
  onSaveSettings = async () => undefined,
  preview,
  embedded,
  providerPage,
  homePage,
  multiProvider,
}: DashboardViewProps) {
  const overviewPage = (
        <div
          className={`page-scroll ${destination !== "overview" ? "inactive" : ""}`}
          data-page="overview"
          aria-hidden={destination !== "overview"}
          style={{
            overflowY: "auto",
            overscrollBehaviorY: "none",
            visibility: destination === "overview" ? "visible" : "hidden",
            pointerEvents: destination === "overview" ? "auto" : "none",
          }}
        >
          <>
            {preview && !embedded && <button className="provider-detail-back" type="button" onClick={preview.onBack}>← 额度总览</button>}
            <header className="page-header">
              <div>
                <span className="eyebrow">{preview ? preview.source : "Codex 使用情况"}</span>
                <h1>{preview ? `${preview.provider} 使用详情` : multiProvider ? "Codex 使用概览" : "使用概览"}</h1>
                <p>{preview ? "更新记录、消耗趋势与本机会话" : "账号额度与 Token，覆盖所有设备。"}</p>
              </div>
              {snapshot && (
                <div
                  className={`connection-status ${snapshot.isStale ? "stale" : ""}`}
                >
                  <span />
                  {preview ? (preview.status ?? "布局预览")
                    : snapshot.isStale ? (snapshot.connectionError ? "数据已过期" : snapshot.observedAt ? "上次记录 · 正在刷新" : "正在刷新")
                    : "账号已连接"}
                </div>
              )}
            </header>
            {preview?.controls}

            {loading && !snapshot ? (
              <DashboardSkeleton />
            ) : !snapshot ? (
              <ConnectionError error={error} onRefresh={onRefresh} />
            ) : (
              <>
                {(snapshot.connectionError || error) && (
                  <div className="status-banner" role="status">
                    <WarningCircle size={18} />
                    <span>{snapshot.connectionError ?? error}</span>
                    <button
                      type="button"
                      onClick={onRefresh}
                      disabled={refreshing}
                    >
                      <ArrowClockwise size={16} />
                      重试
                    </button>
                  </div>
                )}

                <section className="account-grid" aria-label="账号使用概览">
                  {snapshot.primaryQuota ? (
                    <QuotaCard
                      quota={snapshot.primaryQuota}
                      observedAt={snapshot.observedAt}
                      refreshing={refreshing}
                      monthlyValue={preview ? undefined : summarizeMonthlyValue(
                        snapshot.localSessions.monthlySummary,
                        settings.monthlySubscriptionUsd,
                      )}
                      onRefresh={onRefresh}
                      hideRefresh={Boolean(preview)}
                      extraMetrics={preview?.quotaMetrics}
                    />
                  ) : (
                    <div className="panel inline-empty">
                      <strong>账号额度暂不可用</strong>
                    </div>
                  )}
                  <UsageForecastPanel
                    usage={snapshot.accountUsage}
                    usageError={snapshot.accountUsageError}
                    forecast={snapshot.forecast}
                    history={snapshot.quotaHistory}
                    pace={snapshot.quotaPace}
                    quota={snapshot.primaryQuota}
                    observedAt={snapshot.observedAt}
                    external={Boolean(preview)}
                    usageScope={preview?.usageScope}
                    paceMode={settings.paceMode}
                    onPaceModeChange={paceMode =>
                      void onSaveSettings({ ...settings, paceMode })
                    }
                  />
                </section>
                {preview?.sessionUnavailable ? (
                  <section className="panel external-session-note"><h2>项目与会话</h2><p>{preview.sessionUnavailable}</p></section>
                ) : <SessionDetails view={snapshot.localSessions} showTitles={preview?.showSessionTitles} onRescan={preview?.onRescan} />}
              </>
            )}
          </>
        </div>
  );
  if (embedded) return overviewPage;
  return (
    <div className="app-window"
      style={{ width: "100vw", height: "100vh", margin: 0, overflow: "hidden", gridTemplateColumns: preview ? "minmax(0, 1fr)" : undefined }}>
      {!preview && <AppSidebar destination={destination} version={version} onNavigate={onNavigate}
        multiProvider={multiProvider} settings={settings} />}
      <main className="content" style={{ height: "100%", overflow: "hidden" }}>
        {overviewPage}
        {homePage}
        {providerPage}
        {!preview && <div
          className={`page-scroll ${destination !== "settings" ? "inactive" : ""}`}
          data-page="settings"
          aria-hidden={destination !== "settings"}
          style={{
            overflowY: "auto",
            overscrollBehaviorY: "none",
            visibility: destination === "settings" ? "visible" : "hidden",
            pointerEvents: destination === "settings" ? "auto" : "none",
          }}
        >
          <SettingsPage
            settings={settings}
            onBack={() => onNavigate(multiProvider ? "home" : "overview")}
            onSave={onSaveSettings}
            manageSubscriptions={multiProvider && destination === "settings"}
          />
        </div>}
      </main>
    </div>
  );
}

function DashboardSkeleton() {
  return (
    <div className="dashboard-skeleton" aria-label="正在加载账号数据">
      <div className="skeleton-card">
        <i />
        <b />
        <span />
        <span />
      </div>
      <div className="skeleton-card">
        <i />
        <b />
        <span />
        <span />
      </div>
      <div className="skeleton-wide" />
    </div>
  );
}

function ConnectionError({
  error,
  onRefresh,
}: {
  error: string | null;
  onRefresh: () => void;
}) {
  return (
    <section className="connection-error">
      <span>
        <CloudSlash size={28} />
      </span>
      <h2>无法读取 Codex 账号</h2>
      <p>{error ?? "请确认 Codex CLI 已安装并登录。"}</p>
      <button className="primary-button" type="button" onClick={onRefresh}>
        重新连接
      </button>
    </section>
  );
}

export function Dashboard({ renderProvider, renderHome, initialDestination }: {
  renderProvider?: (destination: ProviderDestination, settings: AppSettings, saveSettings: (settings: AppSettings) => Promise<void>) => ReactNode;
  renderHome?: (snapshot: DashboardSnapshot | null, navigate: (destination: DashboardDestination) => void, settings: AppSettings) => ReactNode;
  initialDestination?: DashboardDestination;
} = {}) {
  const dashboard = useDashboard();
  const [requestedDestination, setDestination] = useState<DashboardDestination>(initialDestination ?? (renderHome ? "home" : "overview"));
  const [settings, setSettings] = useState(DEFAULT_APP_SETTINGS);
  const [version, setVersion] = useState("0.1.3");
  useEffect(() => {
    void backend.getAppSettings().then(setSettings);
    void backend.getAppVersion().then(setVersion);
  }, []);
  const multiProvider = Boolean(renderProvider);
  const destination = multiProvider && isSubscriptionId(requestedDestination)
    && !activeSubscriptions(settings).some(entry => entry.id === requestedDestination)
    ? "home" : requestedDestination;
  useEffect(() => {
    if (!multiProvider) return;
    const listening = backend.onOpenProvider(id => {
      if (isSubscriptionId(id)) setDestination(id);
    });
    return () => { void listening.then(dispose => dispose()).catch(() => undefined); };
  }, [multiProvider]);
  useEffect(() => {
    if (settings.theme === "system") {
      delete document.documentElement.dataset.theme;
    } else {
      document.documentElement.dataset.theme = settings.theme;
    }
  }, [settings.theme]);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void backend.onOpenSettings(() => setDestination("settings")).then(value => {
      if (active) unlisten = value;
      else value();
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void backend.onFocusSection(section => focusDashboardSection(section)).then(
      dispose => {
        if (active) {
          unlisten = dispose;
        } else {
          dispose();
        }
      },
    );
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const saveSettings = async (value: AppSettings) => setSettings(await backend.saveAppSettings(value));
  return (
    <DashboardView
      multiProvider={multiProvider}
      providerPage={isSubscriptionId(destination) && destination !== "overview" ? renderProvider?.(destination, settings, saveSettings) : undefined}
      homePage={destination === "home" ? renderHome?.(dashboard.snapshot, setDestination, settings) : undefined}
      snapshot={dashboard.snapshot}
      loading={dashboard.loading}
      refreshing={dashboard.refreshing}
      error={dashboard.error}
      onRefresh={() => void dashboard.refresh()}
      settings={settings}
      version={version}
      destination={destination}
      onNavigate={setDestination}
      onSaveSettings={saveSettings}
    />
  );
}

export function focusDashboardSection(section: string) {
  const target = document.querySelector<HTMLElement>(
    `[data-section="${section}"]`,
  );
  if (!target) return;
  target.scrollIntoView?.({ behavior: "smooth", block: "center" });
  target.classList.add("section-focused");
  window.setTimeout(() => target.classList.remove("section-focused"), 1_400);
}
