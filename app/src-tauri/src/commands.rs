use crate::{
    domain::{
        dashboard::{DashboardSnapshot, TrayPanelSnapshot},
        session::LocalSessionView,
    },
    monitor::AccountMonitor,
    sessions::service::SessionService,
    settings::{AntigravitySource, AppSettings, SettingsRuntime},
    storage::repository::AccountRepository,
};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tokio::sync::watch;

pub struct AppState {
    pub api_usage: crate::sessions::api_usage::ApiUsage,
    pub antigravity_live: crate::sessions::live_usage::LiveUsage,
    pub claude_live: crate::sessions::live_usage::LiveUsage,
    pub preview: bool,
    pub monitor: Arc<AccountMonitor>,
    pub sessions: Arc<SessionService>,
    pub repository: Arc<AccountRepository>,
    pub settings: SettingsRuntime,
    pub shutdown: watch::Sender<bool>,
}

pub(crate) fn provider_readings(
    app: &tauri::AppHandle,
    state: &AppState,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let home = app.path().home_dir().map_err(|error| error.to_string())?;
    let read = |name: &str| {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(home.join(name))
            .ok()?
            .take(65537)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 65536 {
            return None;
        }
        serde_json::from_slice::<serde_json::Value>(&bytes).ok()
    };
    let settings = state.settings.current();
    let claude = settings
        .subscription_enabled("claude")
        .then(|| state.claude_live.snapshot())
        .flatten()
        .or_else(|| {
            (!state.preview && settings.subscription_enabled("claude"))
                .then(|| read("quotadial-claude-quota.json"))
                .flatten()
        });
    let antigravity = settings
        .subscription_enabled("antigravity")
        .then(|| state.antigravity_live.snapshot())
        .flatten()
        .filter(|snapshot| {
            !cfg!(target_os = "macos")
                || match settings.antigravity_source {
                    Some(AntigravitySource::Cli) => snapshot["source"] == "cli",
                    Some(AntigravitySource::Desktop) => snapshot["source"] == "desktop",
                    None => false,
                }
        })
        .or_else(|| {
            (!state.preview && settings.subscription_enabled("antigravity"))
                .then(|| read("quotadial-antigravity-quota.json"))
                .flatten()
        });
    let mut subscriptions = serde_json::Map::new();
    if let Some(snapshot) = claude.as_ref() {
        subscriptions.insert(
            "claude".into(),
            serde_json::json!({
                "observedAt": snapshot["observedAt"],
                "source": snapshot["source"],
                "cached": snapshot["cached"],
                "groups": [{ "name": "Claude Code", "quotas": snapshot["windows"] }]
            }),
        );
    }
    if let Some(snapshot) = antigravity.as_ref() {
        subscriptions.insert("antigravity".into(), snapshot.clone());
    }
    for entry in &settings.custom_subscriptions {
        if entry.connector.is_some_and(|provider| provider.uses_api()) {
            if let Some(snapshot) = state.api_usage.snapshot(&entry.id) {
                subscriptions.insert(entry.id.clone(), snapshot);
            }
        } else if let (Some(remaining), Some(observed_at)) = (entry.remaining, entry.updated_at) {
            subscriptions.insert(entry.id.clone(), serde_json::json!({
                "observedAt": observed_at, "source": "manual",
                "groups": [{ "name": entry.name, "quotas": [{ "id": entry.window, "remaining": remaining, "resetsAt": 0 }] }]
            }));
        }
    }
    Ok(subscriptions)
}

#[tauri::command]
pub fn read_provider_snapshots(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    include_trends: Option<bool>,
) -> Result<serde_json::Value, String> {
    let subscriptions = provider_readings(&app, &state)?;
    let mut trends = Vec::new();
    if include_trends.unwrap_or(false) {
        for (provider, snapshot) in &subscriptions {
            // Legacy imported snapshots can carry a single genuine observation.
            if snapshot["cached"] != true && snapshot["source"] != "cli" && snapshot["source"] != "api" {
                crate::sessions::live_usage::record_snapshot(&state.repository, provider, snapshot);
            }
            for point in crate::sessions::live_usage::quota_observations(provider, snapshot) {
                if let Ok(points) =
                    state
                        .repository
                        .provider_quota_history(provider, &point.limit_id, &point)
                {
                    let trend = crate::quota_trend::build_observed_trend(
                        &points,
                        point.window_duration_mins,
                    );
                    let forecast = crate::forecast::forecast(
                        &points,
                        chrono::Utc::now().timestamp(),
                        point.resets_at,
                    );
                    trends.push(serde_json::json!({
                        "provider": provider, "group": point.limit_id, "window": point.window_kind,
                        "resetsAt": point.resets_at, "history": trend.history, "pace": trend.pace, "forecast": forecast
                    }));
                }
            }
        }
    }
    Ok(serde_json::json!({ "subscriptions": subscriptions, "trends": trends }))
}

#[tauri::command]
pub fn open_provider_dashboard(app: tauri::AppHandle, provider: String) -> Result<(), String> {
    if provider.is_empty()
        || provider.len() > 64
        || !provider
            .bytes()
            .all(|value| value.is_ascii_lowercase() || value.is_ascii_digit() || value == b'-')
    {
        return Err("Unknown provider".into());
    }
    crate::tray::show_main_window(&app);
    app.emit_to("main", "dashboard://provider", provider)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn read_claude_local_usage(
    app: tauri::AppHandle,
) -> Result<Option<crate::sessions::claude_usage::ClaudeUsage>, String> {
    let projects = app
        .path()
        .home_dir()
        .map_err(|error| error.to_string())?
        .join(".claude")
        .join("projects");
    tauri::async_runtime::spawn_blocking(move || crate::sessions::claude_usage::read(&projects))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn read_antigravity_local_usage(
    app: tauri::AppHandle,
) -> Result<Option<crate::sessions::antigravity_sessions::LocalUsage>, String> {
    let home = app.path().home_dir().map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || crate::sessions::antigravity_sessions::read(&home))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn subscription_statuses(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let home = app.path().home_dir().map_err(|error| error.to_string())?;
    let now = chrono::Utc::now().timestamp_millis();
    let settings = state.settings.current();
    let interval = settings.account_refresh_duration().as_millis() as i64;
    let status = |provider, data: &crate::sessions::live_usage::LiveUsage| {
        if cfg!(target_os = "macos")
            && provider == "antigravity"
            && settings.antigravity_source.is_none()
        {
            return "请选择连接方式";
        }
        if let Some(status) = data.status() {
            return status;
        }
        #[cfg(target_os = "macos")]
        let desktop = provider == "antigravity"
            && settings.antigravity_source == Some(AntigravitySource::Desktop);
        #[cfg(not(target_os = "macos"))]
        let desktop = false;
        if !desktop && crate::sessions::live_usage::provider_executable(&home, provider).is_none() {
            return "未检测到 CLI";
        }
        let recent = if cfg!(any(target_os = "macos", windows)) && provider == "claude" {
            interval.max(300_000)
        } else {
            interval
        } + 40_000;
        let snapshot = data.snapshot();
        if snapshot.as_ref().is_some_and(|value| value["cached"] == true) {
            return "上次记录";
        }
        match snapshot.and_then(|value| value["observedAt"].as_i64()) {
            Some(time) if now - time <= recent => "已连接",
            Some(_) => "额度更新超时",
            None => "等待采集或登录",
        }
    };
    let codex = state.monitor.snapshot();
    let mut result = serde_json::json!({
        "overview": if codex.connection_error.is_some() { "连接异常" } else if codex.is_stale { "等待采集" } else { "已连接" },
        "claude": status("claude", &state.claude_live),
        "antigravity": status("antigravity", &state.antigravity_live),
    });
    for entry in state.settings.current().custom_subscriptions {
        if entry.connector.is_some_and(|provider| provider.uses_api()) {
            result[entry.id.as_str()] =
                serde_json::json!(state.api_usage.status(state.preview, &entry.id));
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn connect_subscription_api_key(
    state: tauri::State<'_, AppState>,
    id: String,
    api_key: String,
) -> Result<(), String> {
    state
        .api_usage
        .connect(
            &state.settings,
            &state.repository,
            state.preview,
            &id,
            &api_key,
        )
        .await
        .map_err(str::to_owned)
}

#[tauri::command]
pub async fn open_subscription_login(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    provider: String,
    action: Option<String>,
) -> Result<String, String> {
    let home = app.path().home_dir().map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    if provider == "antigravity" {
        use crate::sessions::macos_antigravity as desktop;
        match state.settings.current().antigravity_source {
            None => return Err("请先选择 Antigravity 的连接方式".into()),
            Some(AntigravitySource::Cli) => {
                if action.as_deref() == Some("install") {
                    let opened = tokio::process::Command::new("/usr/bin/open")
                        .arg("https://antigravity.google/docs/getting-started?tab=cli")
                        .status()
                        .await
                        .map_err(|_| "无法打开 CLI 安装说明")?;
                    return if opened.success() {
                        Ok("已打开 Google 官方安装说明。安装并登录 CLI 后，QuotaDial 会自动读取额度。".into())
                    } else {
                        Err("无法打开 CLI 安装说明".into())
                    };
                }
                return if crate::sessions::live_usage::provider_executable(&home, "antigravity")
                    .is_some()
                {
                    Ok("已检测到 Antigravity CLI。首次使用时请在 CLI 中完成 Google 登录，额度会自动更新。".into())
                } else {
                    Err("尚未检测到 Antigravity CLI，可先点「安装 CLI」。".into())
                };
            }
            Some(AntigravitySource::Desktop) => {}
        }
        let bundle = desktop::bundle(&home).ok_or("请先安装 Antigravity 桌面版")?;
        if !desktop::trusted(action.as_deref() == Some("authorize")) {
            state.antigravity_live.set_status(Some("待授权辅助功能"));
            return Ok(
                "请在系统设置 → 隐私与安全性 → 辅助功能中允许 QuotaDial，再点「授权并连接桌面版」。"
                    .into(),
            );
        }
        let opened = tokio::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg(bundle)
            .status()
            .await
            .map_err(|_| "无法打开 Antigravity 桌面版")?;
        if !opened.success() {
            return Err("无法打开 Antigravity 桌面版".into());
        }
        return match tokio::task::spawn_blocking(move || desktop::read(&home)).await {
            Ok(Ok(value)) => {
                state
                    .antigravity_live
                    .publish(&state.repository, "antigravity", value);
                Ok("已读取 Antigravity 桌面版显示的额度。".into())
            }
            _ => Ok(
                "已打开 Antigravity。登录后打开 Settings → Models，QuotaDial 会自动读入模型额度。"
                    .into(),
            ),
        };
    }
    #[cfg(windows)]
    if provider == "antigravity" || provider == "claude" {
        if action.as_deref() == Some("install") {
            let url = if provider == "claude" {
                "https://code.claude.com/docs/en/setup#install-on-native-windows"
            } else {
                "https://antigravity.google/docs/getting-started?tab=cli"
            };
            let explorer = std::env::var_os("WINDIR")
                .map(std::path::PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or("找不到 Windows 目录")?
                .join("explorer.exe");
            tokio::process::Command::new(explorer)
                .arg(url)
                .spawn()
                .map_err(|_| "无法打开官方安装说明")?;
            return Ok("已打开官方安装说明。安装完成后可在这里发起登录。".into());
        }
        if provider == "antigravity" {
            use crate::sessions::{antigravity_live, live_usage};
            use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

            let exe = live_usage::provider_executable(&home, "antigravity")
                .ok_or("尚未检测到 Antigravity CLI，请先打开官方安装说明。")?;
            if action.as_deref() == Some("check") {
                let value = live_usage::read_cli_usage(
                    "antigravity",
                    &exe,
                    live_usage::ANTIGRAVITY_USAGE_ARGS,
                    antigravity_live::parse_usage,
                )
                .await
                .ok_or("Antigravity CLI 暂未返回额度。请先在 CLI 中完成 Google 登录和初始设置。")?;
                state.antigravity_live.publish(&state.repository, "antigravity", value);
                return Ok("已读取 Antigravity CLI 的模型额度。".into());
            }
            let mut child = tokio::process::Command::new(exe)
                .current_dir(&home)
                .creation_flags(CREATE_NEW_CONSOLE)
                .spawn()
                .map_err(|_| "无法打开 Antigravity CLI")?;
            tauri::async_runtime::spawn(async move { let _ = child.wait().await; });
            return Ok("已打开 Antigravity CLI。完成 Google 登录和初始设置后，可点「检查连接」读取额度。".into());
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    if provider == "claude" {
        let exe = crate::sessions::live_usage::provider_executable(&home, "claude")
            .ok_or("未检测到官方 Claude Code，请先安装 CLI。")?;
        crate::sessions::claude_quota::login(&exe).await?;
        let probe_dir = app
            .path()
            .app_data_dir()
            .map_err(|error| error.to_string())?
            .join("ClaudeQuotaProbe");
        return match crate::sessions::claude_quota::read(&exe, probe_dir).await {
            Ok(value) => {
                state
                    .claude_live
                    .publish(&state.repository, "claude", value);
                Ok("Claude 网页授权已完成，额度已更新。".into())
            }
            Err(status) => {
                state.claude_live.set_status(Some(status));
                Ok(format!("Claude 网页授权已完成。{status}"))
            }
        };
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (state, action);
    let (candidates, args, hint): (Vec<std::ffi::OsString>, &[&str], &str) = match provider.as_str()
    {
        "overview" => (
            crate::app_server::process::codex_candidates(),
            &["login"],
            "codex login",
        ),
        "claude" => (
            crate::sessions::live_usage::provider_executable(&home, "claude")
                .map(std::path::PathBuf::into_os_string)
                .into_iter()
                .collect(),
            &["auth", "login"],
            "claude auth login",
        ),
        "antigravity" => (
            crate::sessions::live_usage::provider_executable(&home, "antigravity")
                .map(std::path::PathBuf::into_os_string)
                .into_iter()
                .collect(),
            &[],
            "agy",
        ),
        _ => return Err("此订阅没有账号登录入口".into()),
    };
    #[cfg(windows)]
    for exe in candidates {
        let mut command = tokio::process::Command::new(exe);
        command
            .creation_flags(0x00000010)
            .args(args)
            .current_dir(&home);
        if let Ok(mut child) = command.spawn() {
            tauri::async_runtime::spawn(async move {
                let _ = child.wait().await;
            });
            return Ok("登录窗口已打开。完成后额度会自动更新。".into());
        }
    }
    #[cfg(not(windows))]
    let _ = (candidates, args);
    Err(format!("请在系统终端运行 {hint} 完成登录"))
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedQuota {
    id: String,
    remaining: f64,
    resets_at: i64,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct ImportedQuotaGroup {
    name: String,
    quotas: Vec<ImportedQuota>,
}

#[tauri::command]
pub fn save_antigravity_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    groups: Vec<ImportedQuotaGroup>,
) -> Result<serde_json::Value, String> {
    if groups.is_empty()
        || groups.len() > 30
        || groups.iter().any(|group| {
            group.name.trim().is_empty()
                || group.name.len() > 120
                || group.quotas.is_empty()
                || group.quotas.len() > 2
                || group.quotas.iter().any(|quota| {
                    !matches!(quota.id.as_str(), "seven_day" | "five_hour")
                        || !(0.0..=100.0).contains(&quota.remaining)
                        || quota.resets_at < 0
                })
        })
    {
        return Err("Invalid Antigravity quota groups".into());
    }
    let observed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis() as u64;
    let snapshot = serde_json::json!({ "observedAt": observed_at, "groups": groups });
    let home = if state.preview {
        app.path().app_data_dir()
    } else {
        app.path().home_dir()
    }
    .map_err(|error| error.to_string())?;
    let path = home.join("quotadial-antigravity-quota.json");
    std::fs::write(path, snapshot.to_string()).map_err(|error| error.to_string())?;
    Ok(snapshot)
}

#[tauri::command]
pub fn get_app_settings(state: tauri::State<'_, AppState>) -> AppSettings {
    state.settings.current()
}

#[tauri::command]
pub fn save_app_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    use tauri_plugin_autostart::ManagerExt;

    settings.validate()?;
    if !state.preview {
        let autolaunch = app.autolaunch();
        let autolaunch_enabled = autolaunch.is_enabled().map_err(|error| error.to_string())?;
        if settings.launch_at_login != autolaunch_enabled {
            if settings.launch_at_login {
                autolaunch.enable().map_err(|error| error.to_string())?;
            } else {
                autolaunch.disable().map_err(|error| error.to_string())?;
            }
        }
    }
    state
        .repository
        .save_settings(&settings)
        .map_err(|error| error.to_string())?;
    for entry in &settings.custom_subscriptions {
        if !entry.connector.is_some_and(|provider| provider.uses_api()) {
            if let (Some(remaining), Some(observed_at)) = (entry.remaining, entry.updated_at) {
                crate::sessions::live_usage::record_snapshot(
                    &state.repository,
                    &entry.id,
                    &serde_json::json!({
                        "observedAt": observed_at, "source": "manual",
                        "groups": [{ "name": entry.name, "quotas": [{ "id": entry.window, "remaining": remaining, "resetsAt": 0 }] }]
                    }),
                );
            }
        }
    }
    let previous = state.settings.current();
    state.settings.update(settings.clone());
    for entry in previous.custom_subscriptions {
        if entry.connector.is_some_and(|provider| provider.uses_api())
            && !settings
                .custom_subscriptions
                .iter()
                .any(|item| item.id == entry.id && item.connector == entry.connector)
        {
            state.api_usage.remove(state.preview, &entry.id);
        }
    }
    Ok(settings)
}

#[tauri::command]
pub async fn rescan_sessions(
    state: tauri::State<'_, AppState>,
) -> Result<LocalSessionView, String> {
    state
        .sessions
        .rescan()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_dashboard_snapshot(
    state: tauri::State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    Ok(state.monitor.snapshot())
}

#[tauri::command]
pub async fn get_tray_snapshot(
    state: tauri::State<'_, AppState>,
) -> Result<TrayPanelSnapshot, String> {
    Ok(TrayPanelSnapshot::from(&state.monitor.snapshot()))
}

#[tauri::command]
pub async fn refresh_account(
    state: tauri::State<'_, AppState>,
) -> Result<DashboardSnapshot, String> {
    state
        .monitor
        .refresh()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn refresh_tray_snapshot(
    state: tauri::State<'_, AppState>,
) -> Result<TrayPanelSnapshot, String> {
    state
        .monitor
        .refresh()
        .await
        .map(|snapshot| TrayPanelSnapshot::from(&snapshot))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn open_dashboard(app: tauri::AppHandle, destination: Option<String>) {
    if destination.as_deref() == Some("settings") {
        crate::tray::show_settings(&app);
    } else {
        crate::tray::show_main_window(&app);
    }
}

#[tauri::command]
pub fn hide_tray_panel(app: tauri::AppHandle) {
    crate::tray::hide_tray_panel(&app);
}

#[tauri::command]
pub fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}
