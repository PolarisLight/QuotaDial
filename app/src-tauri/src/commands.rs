use crate::{
    domain::{
        dashboard::{DashboardSnapshot, TrayPanelSnapshot},
        session::LocalSessionView,
    },
    monitor::AccountMonitor,
    sessions::service::SessionService,
    settings::{AppSettings, SettingsRuntime},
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

#[tauri::command]
pub fn read_provider_snapshots(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    include_trends: Option<bool>,
) -> Result<serde_json::Value, String> {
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
    let mut trends = Vec::new();
    if include_trends.unwrap_or(false) {
        for (provider, snapshot) in &subscriptions {
            // Legacy imported snapshots can carry a single genuine observation.
            if snapshot["source"] != "cli" && snapshot["source"] != "api" {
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
    let recent = state
        .settings
        .current()
        .account_refresh_duration()
        .as_millis() as i64
        + 40_000;
    let status = |provider, data: &crate::sessions::live_usage::LiveUsage| {
        if !crate::sessions::live_usage::provider_executable(&home, provider).is_file() {
            return "未检测到 CLI";
        }
        match data
            .snapshot()
            .and_then(|value| value["observedAt"].as_i64())
        {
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
    provider: String,
) -> Result<(), String> {
    let home = app.path().home_dir().map_err(|error| error.to_string())?;
    let (candidates, args, hint): (Vec<std::ffi::OsString>, &[&str], &str) = match provider.as_str()
    {
        "overview" => (
            crate::app_server::process::codex_candidates(),
            &["login"],
            "codex login",
        ),
        "claude" => (
            vec![
                crate::sessions::live_usage::provider_executable(&home, "claude").into_os_string(),
            ],
            &["auth", "login"],
            "claude auth login",
        ),
        "antigravity" => (
            vec![
                crate::sessions::live_usage::provider_executable(&home, "antigravity")
                    .into_os_string(),
            ],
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
            return Ok(());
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
