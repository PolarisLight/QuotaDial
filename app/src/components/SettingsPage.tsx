import { ArrowLeft, Bell, ChartDonut, Monitor, Power, Timer } from "@phosphor-icons/react";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AppSettings, CustomSubscription, SubscriptionConnector } from "../types/settings";
import { quotaWindows, subscriptionPresets, subscriptions } from "../lib/subscriptions";

export function SettingsPage({
  settings,
  onSave,
  onBack,
  manageSubscriptions = false,
}: {
  settings: AppSettings;
  onSave: (settings: AppSettings) => Promise<void>;
  onBack: () => void;
  manageSubscriptions?: boolean;
}) {
  const [draft, setDraft] = useState(settings);
  const [message, setMessage] = useState<string | null>(null);
  const draftRef = useRef(settings);
  const saveQueue = useRef(Promise.resolve());
  const revision = useRef(0);
  const confirmationTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    draftRef.current = settings;
    setDraft(settings);
  }, [settings]);
  useEffect(
    () => () => {
      if (confirmationTimer.current !== null) {
        clearTimeout(confirmationTimer.current);
      }
    },
    [],
  );

  const clearConfirmationTimer = () => {
    if (confirmationTimer.current !== null) {
      clearTimeout(confirmationTimer.current);
      confirmationTimer.current = null;
    }
  };

  const showSavedConfirmation = () => {
    clearConfirmationTimer();
    setMessage("已保存");
    confirmationTimer.current = setTimeout(() => {
      setMessage(null);
      confirmationTimer.current = null;
    }, 1_600);
  };

  const validationMessage = (value: AppSettings) => {
    if (
      value.quotaWarningEnabled &&
      value.quotaCriticalEnabled &&
      value.criticalRemainingPercent >= value.warningRemainingPercent
    ) {
      return "紧急阈值必须低于提醒阈值";
    }
    return null;
  };

  const patch = <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => {
    const previous = draftRef.current;
    const next = { ...previous, [key]: value };
    draftRef.current = next;
    setDraft(next);
    const invalid = validationMessage(next);
    if (invalid) {
      setMessage(invalid);
      return;
    }
    const currentRevision = ++revision.current;
    clearConfirmationTimer();
    setMessage(null);
    saveQueue.current = saveQueue.current
      .catch(() => undefined)
      .then(() => onSave(next))
      .then(() => {
        if (revision.current === currentRevision) showSavedConfirmation();
      })
      .catch(error => {
        if (revision.current === currentRevision) {
          clearConfirmationTimer();
          draftRef.current = previous;
          setDraft(previous);
          setMessage(
            `保存失败：${error instanceof Error ? error.message : String(error)}`,
          );
        }
      });
  };

  return (
    <div className="settings-page">
      <header className="settings-header">
        <button className="settings-back" type="button" onClick={onBack}>
          <ArrowLeft size={17} /> 返回概览
        </button>
        <span className="eyebrow">QuotaDial</span>
        <h1>设置</h1>
        <p>管理订阅连接、刷新频率和系统通知。</p>
      </header>

      {manageSubscriptions && <SubscriptionSettings settings={draft} onChange={patch}
        savedAntigravitySource={settings.antigravitySource} />}
      <SettingsSection icon={<Monitor size={19} />} title="外观与额度">
        <SettingRow label="外观">
          <select
            aria-label="外观"
            value={draft.theme}
            onChange={event =>
              patch("theme", event.target.value as AppSettings["theme"])
            }
          >
            <option value="system">跟随系统</option>
            <option value="light">浅色</option>
            <option value="dark">深色</option>
          </select>
        </SettingRow>
        <SettingRow label="默认节奏指标">
          <select
            aria-label="默认节奏指标"
            value={draft.paceMode}
            onChange={event =>
              patch("paceMode", event.target.value as AppSettings["paceMode"])
            }
          >
            <option value="suggested">配速建议</option>
            <option value="recentRate">近期消耗率</option>
          </select>
        </SettingRow>
        <SettingRow label="月订阅价格">
          <label className="subscription-price">
            <span>US$</span>
            <input
              aria-label="月订阅价格"
              type="number"
              min={0.01}
              max={10_000}
              step={1}
              value={draft.monthlySubscriptionUsd}
              onChange={event =>
                patch("monthlySubscriptionUsd", Number(event.target.value))
              }
            />
            <span>/月</span>
          </label>
        </SettingRow>
      </SettingsSection>

      <SettingsSection icon={<Timer size={19} />} title="自动刷新">
        <SettingRow label="账号额度刷新">
          <select
            aria-label="账号额度刷新"
            value={draft.accountRefreshMins}
            onChange={event =>
              patch(
                "accountRefreshMins",
                Number(event.target.value) as 1 | 5 | 15,
              )
            }
          >
            <option value={1}>每 1 分钟</option>
            <option value={5}>每 5 分钟</option>
            <option value={15}>每 15 分钟</option>
          </select>
        </SettingRow>
        <SettingRow label="本机会话扫描">
          <select
            aria-label="本机会话扫描"
            value={draft.sessionScanMins}
            onChange={event =>
              patch(
                "sessionScanMins",
                Number(event.target.value) as 5 | 10 | 30,
              )
            }
          >
            <option value={5}>每 5 分钟</option>
            <option value={10}>每 10 分钟</option>
            <option value={30}>每 30 分钟</option>
          </select>
        </SettingRow>
      </SettingsSection>

      <SettingsSection icon={<Power size={19} />} title="启动">
        <Toggle
          label="开机启动"
          checked={draft.launchAtLogin}
          onChange={value => patch("launchAtLogin", value)}
        />
      </SettingsSection>

      <SettingsSection icon={<Bell size={19} />} title="通知">
        <Threshold
          label="额度不足提醒"
          inputLabel="额度提醒阈值"
          checked={draft.quotaWarningEnabled}
          value={draft.warningRemainingPercent}
          onChecked={value => patch("quotaWarningEnabled", value)}
          onValue={value => patch("warningRemainingPercent", value)}
        />
        <Threshold
          label="额度紧急提醒"
          inputLabel="紧急提醒阈值"
          checked={draft.quotaCriticalEnabled}
          value={draft.criticalRemainingPercent}
          onChecked={value => patch("quotaCriticalEnabled", value)}
          onValue={value => patch("criticalRemainingPercent", value)}
        />
        <Toggle
          label="额度重置完成"
          checked={draft.resetNotificationEnabled}
          onChange={value => patch("resetNotificationEnabled", value)}
        />
        <Toggle
          label={`数据超过 ${draft.staleAfterMins} 分钟未更新`}
          checked={draft.staleNotificationEnabled}
          onChange={value => patch("staleNotificationEnabled", value)}
        />
      </SettingsSection>

      {message && (
        <div className="settings-save-row">
          <span role="status">{message}</span>
        </div>
      )}
    </div>
  );
}

function SubscriptionSettings({ settings, onChange, savedAntigravitySource }: {
  settings: AppSettings;
  savedAntigravitySource?: AppSettings["antigravitySource"];
  onChange: <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => void;
}) {
  const [statuses, setStatuses] = useState<Record<string, string>>({});
  const [loginMessage, setLoginMessage] = useState("");
  const [loginSubmitting, setLoginSubmitting] = useState<string>();
  const [form, setForm] = useState<{ id?: string; connector?: SubscriptionConnector; name: string; window: CustomSubscription["window"]; remaining: string }>();
  const [keyEntry, setKeyEntry] = useState<string>();
  const [apiKey, setApiKey] = useState("");
  const [connecting, setConnecting] = useState(false);
  const formPreset = form?.connector ? subscriptionPresets[form.connector] : undefined;
  const disabled = settings.disabledSubscriptions ?? [];
  const custom = settings.customSubscriptions ?? [];
  const native = "__TAURI_INTERNALS__" in window;
  const mac = navigator.platform.startsWith("Mac");
  const windows = navigator.platform.startsWith("Win");
  const runConnection = (id: string, action?: "install" | "authorize" | "check") => {
    setLoginSubmitting(id);
    setLoginMessage((mac || windows) && id === "claude" && !action ? "请在打开的 Claude 官方网页完成授权…" : "");
    void invoke<string>("open_subscription_login", { provider: id, action })
      .then(message => setLoginMessage(message))
      .catch(error => setLoginMessage(String(error)))
      .finally(() => setLoginSubmitting(undefined));
  };

  useEffect(() => {
    if (!native) return;
    let active = true;
    const refresh = () => {
      void invoke<Record<string, string>>("subscription_statuses").then(value => {
        if (active) setStatuses(value);
      }).catch(() => {
        if (active) setStatuses({});
      });
    };
    refresh();
    const timer = window.setInterval(refresh, 5000);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [native]);

  return <SettingsSection icon={<ChartDonut size={19} />} title="订阅管理">
    <p className="settings-field-note">启用的订阅会显示在总览和菜单栏。</p>
    {subscriptions.map(({ id, name, source, icon: Icon }) => {
      const removed = disabled.includes(id);
      const choosesAntigravitySource = mac && id === "antigravity";
      const windowsAntigravity = windows && id === "antigravity";
      const connectionSource = settings.antigravitySource ?? "";
      const loginLabel = (mac || windows) && id === "claude" ? "用 Claude 账号登录" : "登录管理";
      const connectionDisabled = !native || loginSubmitting !== undefined
        || (choosesAntigravitySource && connectionSource !== (savedAntigravitySource ?? ""));
      return <div key={id} className="setting-row subscription-setting-row">
        <div className="subscription-setting-name"><Icon size={19} />
          <div><strong>{name}</strong><small>{choosesAntigravitySource
            ? connectionSource === "desktop" ? "Antigravity 桌面版" : connectionSource === "cli" ? "Antigravity CLI" : "Gemini 等模型额度"
            : windowsAntigravity ? "Antigravity CLI" : source} · {removed ? "未启用" : choosesAntigravitySource && !connectionSource ? "请选择连接方式"
              : statuses[id] ?? (native ? "正在检查" : "未连接")}</small></div>
        </div>
        <div className="subscription-setting-actions">
          {!removed && (choosesAntigravitySource ? <>
            <select aria-label="Antigravity 连接方式" value={connectionSource} onChange={event => {
              const selected = event.target.value;
              setLoginMessage("");
              onChange("antigravitySource", selected === "cli" || selected === "desktop" ? selected : null);
            }}>
              <option value="">选择连接方式</option>
              <option value="cli">使用 CLI</option>
              <option value="desktop">绑定桌面版</option>
            </select>
            {connectionSource === "cli" && <>
              <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id, "install")}>安装 CLI</button>
              <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id)}>检查连接</button>
            </>}
            {connectionSource === "desktop" && (
              <button type="button" title="允许 QuotaDial 读取 Antigravity 桌面版的模型额度"
                disabled={connectionDisabled} onClick={() => runConnection(id, "authorize")}>
                {statuses[id] === "已连接" ? "打开桌面版" : "授权并连接桌面版"}
              </button>
            )}
          </> : windowsAntigravity ? <>
            <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id, "install")}>安装 CLI</button>
            <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id)}>通过 CLI 登录</button>
            <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id, "check")}>检查连接</button>
          </> : <>
            {windows && id === "claude" && statuses[id] === "未检测到 CLI" &&
              <button type="button" disabled={connectionDisabled} onClick={() => runConnection(id, "install")}>安装 Claude Code</button>}
            <button type="button" aria-label={`${name} ${loginLabel}`} disabled={connectionDisabled}
              onClick={() => runConnection(id)}>{loginSubmitting === id ? "连接中…" : loginLabel}</button>
          </>)}
          <button type="button" aria-label={`${removed ? "添加" : "移除"} ${name}`} aria-pressed={!removed} onClick={() => onChange(
            "disabledSubscriptions", removed ? disabled.filter(value => value !== id) : [...disabled, id],
          )}>{removed ? "启用" : "已启用"}</button>
        </div>
      </div>;
    })}
    {custom.map(entry => {
      const preset = entry.connector ? subscriptionPresets[entry.connector] : undefined;
      return <div className="setting-row subscription-setting-row" key={entry.id}>
        <div className="subscription-setting-name"><ChartDonut size={19} />
          <div><strong>{entry.name}</strong><small>{preset?.api
            ? statuses[entry.id] ?? "待连接 API Key"
            : `${quotaWindows[entry.window].label} · ${entry.remaining === null ? "待填写额度" : `剩余 ${entry.remaining}% · 手动更新`}`}</small></div>
        </div>
        <div className="subscription-setting-actions">
          {preset && <a href={preset.consoleUrl} target="_blank" rel="noreferrer">控制台</a>}
          {preset?.api && <button type="button" disabled={!native || connecting} onClick={() => {
            setKeyEntry(entry.id); setApiKey(""); setLoginMessage("");
          }}>连接 API Key</button>}
          <button type="button" aria-label={`编辑 ${entry.name}`} onClick={() => setForm({
            id: entry.id, connector: entry.connector ?? undefined, name: entry.name, window: entry.window, remaining: entry.remaining?.toString() ?? "",
          })}>编辑</button>
          <button type="button" aria-label={`移除 ${entry.name}`} onClick={() => {
            if (form?.id === entry.id) setForm(undefined);
            if (keyEntry === entry.id) { setKeyEntry(undefined); setApiKey(""); }
            onChange("customSubscriptions", custom.filter(value => value.id !== entry.id));
          }}>移除</button>
        </div>
      </div>;
    })}
    {keyEntry && <form className="setting-row subscription-setting-form" onSubmit={event => {
      event.preventDefault();
      if (connecting || !apiKey.trim()) return;
      setConnecting(true);
      setLoginMessage("");
      void invoke("connect_subscription_api_key", { id: keyEntry, apiKey })
        .then(() => {
          setStatuses(previous => ({ ...previous, [keyEntry]: "已连接" }));
          setKeyEntry(undefined);
          setLoginMessage("API Key 已验证并保存。");
        })
        .catch(error => setLoginMessage(String(error)))
        .finally(() => { setApiKey(""); setConnecting(false); });
    }}>
      <span>{custom.find(entry => entry.id === keyEntry)?.name}</span>
      <input aria-label="API Key" type="password" autoComplete="off" spellCheck={false} required
        maxLength={1024} value={apiKey} onChange={event => setApiKey(event.target.value)} placeholder="粘贴 API Key" disabled={connecting} />
      <div className="subscription-setting-actions"><button type="submit" disabled={connecting}>验证并保存</button>
        <button type="button" disabled={connecting} onClick={() => { setKeyEntry(undefined); setApiKey(""); }}>取消</button></div>
    </form>}
    {form ? <form className="setting-row subscription-setting-form" onSubmit={event => {
      event.preventDefault();
      const name = form.name.trim();
      if (!name) return;
      const entry: CustomSubscription = {
        id: form.id ?? `custom-${crypto.randomUUID()}`, name, window: form.window, connector: form.connector,
        remaining: form.remaining === "" ? null : Number(form.remaining),
        updatedAt: form.remaining === "" ? null : Date.now(),
      };
      onChange("customSubscriptions", form.id ? custom.map(value => value.id === form.id ? entry : value) : [...custom, entry]);
      setForm(undefined);
    }}>
      {!form.id && <select aria-label="订阅来源" value={form.connector ?? ""} onChange={event => {
        const connector = event.target.value as SubscriptionConnector | "";
        const preset = connector ? subscriptionPresets[connector] : undefined;
        setForm({ connector: connector || undefined, name: preset?.name ?? "", window: preset?.windows[0] ?? "monthly", remaining: "" });
      }}>
        <option value="">自定义 · 手动额度</option>
        {Object.entries(subscriptionPresets).map(([id, preset]) => <option key={id} value={id}>{preset.name}</option>)}
      </select>}
      <input aria-label="订阅名称" placeholder="订阅名称" maxLength={40} required value={form.name}
        onChange={event => setForm({ ...form, name: event.target.value })} />
      {!formPreset?.api && <><select aria-label="额度周期" value={form.window}
        onChange={event => setForm({ ...form, window: event.target.value as CustomSubscription["window"] })}>
        {Object.entries(quotaWindows).map(([id, window]) => <option key={id} value={id}>{window.label}</option>)}
      </select>
      <input aria-label="剩余额度百分比" placeholder="剩余 %（选填）" type="number" min={0} max={100} step="any"
        value={form.remaining} onChange={event => setForm({ ...form, remaining: event.target.value })} /></>}
      <div className="subscription-setting-actions"><button type="submit">保存订阅</button>
        <button type="button" onClick={() => setForm(undefined)}>取消</button></div>
    </form> : <div className="setting-row subscription-setting-row">
      <span>添加 API 余额、套餐额度或手动订阅</span>
      <div className="subscription-setting-actions">
        <button type="button" onClick={() => setForm({ name: "", window: "monthly", remaining: "" })}>添加订阅</button>
      </div>
    </div>}
    {loginMessage && <div className="setting-row" role="status">{loginMessage}</div>}
  </SettingsSection>;
}

function SettingsSection({
  icon,
  title,
  children,
}: {
  icon: React.ReactNode;
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section className="settings-section">
      <h2>{icon}{title}</h2>
      <div>{children}</div>
    </section>
  );
}

function SettingRow({
  label,
  children,
}: {
  label: string;
  children: React.ReactNode;
}) {
  return (
    <div className="setting-row">
      <span>{label}</span>
      {children}
    </div>
  );
}

function Toggle({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label className="setting-row setting-toggle">
      <span>{label}</span>
      <input
        aria-label={label}
        type="checkbox"
        checked={checked}
        onChange={event => onChange(event.target.checked)}
      />
    </label>
  );
}

function Threshold({
  label,
  inputLabel,
  checked,
  value,
  onChecked,
  onValue,
}: {
  label: string;
  inputLabel: string;
  checked: boolean;
  value: number;
  onChecked: (checked: boolean) => void;
  onValue: (value: number) => void;
}) {
  return (
    <div className="setting-row notification-threshold">
      <label>
        <input
          type="checkbox"
          checked={checked}
          onChange={event => onChecked(event.target.checked)}
        />
        <span>{label}</span>
      </label>
      <span>
        剩余
        <input
          aria-label={inputLabel}
          type="number"
          min={1}
          max={99}
          value={value}
          onChange={event => onValue(Number(event.target.value))}
        />
        %
      </span>
    </div>
  );
}
