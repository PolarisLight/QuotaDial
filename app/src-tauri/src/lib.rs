pub mod app_server;
pub mod commands;
pub mod domain;
pub mod error;
pub mod forecast;
pub mod monitor;
pub mod notifications;
pub mod quota_trend;
pub mod sessions;
pub mod settings;
#[cfg(test)]
mod settings_contract_tests;
pub mod storage;
pub mod tray;
pub mod tray_icon;

use commands::AppState;
use domain::dashboard::TrayPanelSnapshot;
use monitor::{AccountMonitor, CodexAccountSource};
use sessions::{discovery::codex_home, service::SessionService};
use std::{ffi::OsStr, sync::Arc};
use storage::repository::AccountRepository;
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
use tauri_plugin_notification::NotificationExt;

pub fn run_preview() {
    run_app(true);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_app(false);
}

fn run_app(preview: bool) {
    let mut context = tauri::generate_context!();
    #[cfg(target_os = "macos")]
    context
        .config_mut()
        .app
        .windows
        .retain(|window| window.label != "tray-panel");
    if preview {
        let config = context.config_mut();
        config.identifier.push_str(".preview");
        config.app.windows.retain(|window| window.label == "main");
        let window = config
            .app
            .windows
            .first_mut()
            .expect("preview requires a main window");
        window.title = "QuotaDial 预览版 · 真实数据".into();
        window.url = tauri::WebviewUrl::App("index.html?desktopPreview=1".into());
    }
    let started_by_autostart = !preview && is_autostart_launch(std::env::args_os());
    let mut builder = tauri::Builder::default();
    if !preview {
        builder = builder
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                Some(vec!["--autostart"]),
            ))
            .plugin(tauri_plugin_notification::init());
    }
    builder
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard_snapshot,
            commands::get_tray_snapshot,
            commands::read_provider_snapshots,
            commands::connect_subscription_api_key,
            commands::read_claude_local_usage,
            commands::read_antigravity_local_usage,
            commands::open_subscription_login,
            commands::subscription_statuses,
            commands::open_provider_dashboard,
            commands::save_antigravity_snapshot,
            commands::refresh_account,
            commands::refresh_tray_snapshot,
            commands::rescan_sessions,
            commands::get_app_settings,
            commands::save_app_settings,
            commands::open_dashboard,
            commands::hide_tray_panel,
            commands::quit_app
        ])
        .on_window_event(move |window, event| {
            if !preview && tray::should_hide_on_close(window.label()) {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            if window.label() == "tray-panel" && matches!(event, tauri::WindowEvent::Focused(false))
            {
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            let app_data = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data)?;
            let repository = Arc::new(AccountRepository::open(
                &app_data.join("account-observations.sqlite3"),
            )?);
            let settings = settings::SettingsRuntime::new(repository.load_settings()?);
            if !preview && settings.current().launch_at_login {
                app.autolaunch().enable()?;
            }
            let source = Arc::new(CodexAccountSource::new());
            let sessions = Arc::new(SessionService::new(repository.clone(), codex_home()?));
            let monitor = Arc::new(AccountMonitor::new(
                source,
                repository.clone(),
                sessions.clone(),
            ));
            let (shutdown, _) = tokio::sync::watch::channel(false);
            let api_usage = sessions::api_usage::ApiUsage::default();
            tauri::async_runtime::spawn(api_usage.clone().run(
                settings.clone(),
                repository.clone(),
                preview,
                shutdown.subscribe(),
            ));
            let (provider_updates, mut provider_changes) = tokio::sync::watch::channel(());
            let antigravity_live = sessions::live_usage::LiveUsage::with_cache(
                app_data.join("antigravity-cli-quota.json"),
                Some(app_data.join("antigravity-desktop-quota.json")),
                cfg!(target_os = "macos") && settings.current().antigravity_source == Some(settings::AntigravitySource::Desktop),
                provider_updates.clone(),
            );
            let claude_live = sessions::live_usage::LiveUsage::with_cache(
                app_data.join("claude-cli-quota.json"), None, false, provider_updates,
            );
            let provider_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while provider_changes.changed().await.is_ok() {
                    let _ = provider_app.emit_to("main", "providers://updated", ());
                    if !cfg!(target_os = "macos") {
                        let _ = provider_app.emit_to("tray-panel", "providers://updated", ());
                    }
                }
            });
            let home = app.path().home_dir()?;
            tauri::async_runtime::spawn(sessions::live_usage::poll(
                "antigravity",
                home.clone(),
                sessions::live_usage::ANTIGRAVITY_USAGE_ARGS,
                sessions::antigravity_live::parse_usage,
                antigravity_live.clone(),
                repository.clone(),
                shutdown.subscribe(),
                settings.subscribe(),
            ));
            #[cfg(not(any(target_os = "macos", windows)))]
            tauri::async_runtime::spawn(sessions::live_usage::poll(
                "claude",
                home,
                &["-p", "/usage", "--no-session-persistence"],
                sessions::live_usage::parse_claude,
                claude_live.clone(),
                repository.clone(),
                shutdown.subscribe(),
                settings.subscribe(),
            ));
            #[cfg(any(target_os = "macos", windows))]
            tauri::async_runtime::spawn(sessions::claude_quota::poll(
                home,
                app_data.join("ClaudeQuotaProbe"),
                claude_live.clone(),
                repository.clone(),
                shutdown.subscribe(),
                settings.subscribe(),
            ));
            // Subscribe before the monitor starts so its first completed refresh cannot
            // race past the webview event forwarder.
            let mut snapshots = monitor.subscribe();
            let monitor_task = monitor.clone();
            tauri::async_runtime::spawn(
                monitor_task.run_with_settings(shutdown.subscribe(), settings.subscribe()),
            );
            let session_task = sessions.clone();
            tauri::async_runtime::spawn(sessions::price_sync::run(
                repository.clone(),
                sessions.clone(),
                shutdown.subscribe(),
            ));
            tauri::async_runtime::spawn(
                session_task.run_with_settings(shutdown.subscribe(), settings.subscribe()),
            );

            let session_monitor = monitor.clone();
            let mut session_updates = sessions.subscribe();
            tauri::async_runtime::spawn(async move {
                while session_updates.changed().await.is_ok() {
                    session_monitor.apply_local_sessions(session_updates.borrow().clone());
                }
            });

            let app_handle = app.handle().clone();
            let notification_repository = repository.clone();
            let notification_settings = settings.clone();
            tauri::async_runtime::spawn(async move {
                let mut tracker = notifications::NotificationTracker::default();
                while snapshots.changed().await.is_ok() {
                    let snapshot = snapshots.borrow().clone();
                    let _ = app_handle.emit_to("main", "dashboard://updated", snapshot.clone());
                    let _ = app_handle.emit_to(
                        if preview { "main" } else { "tray-panel" },
                        "tray://updated",
                        TrayPanelSnapshot::from(&snapshot),
                    );
                    if preview
                        || !notification_settings
                            .current()
                            .subscription_enabled("overview")
                        || (snapshot.is_stale && snapshot.connection_error.is_none())
                    {
                        continue;
                    }
                    let now = chrono::Utc::now().timestamp();
                    for event in tracker.evaluate(&snapshot, &notification_settings.current(), now)
                    {
                        if notification_repository
                            .notification_was_delivered(&event.key)
                            .unwrap_or(false)
                        {
                            continue;
                        }
                        if app_handle
                            .notification()
                            .builder()
                            .title(event.title)
                            .body(event.body)
                            .show()
                            .is_ok()
                        {
                            let _ = notification_repository
                                .mark_notification_delivered(&event.key, now);
                        }
                    }
                }
            });

            app.manage(AppState {
                api_usage,
                antigravity_live,
                claude_live,
                preview,
                monitor,
                sessions,
                repository,
                settings,
                shutdown,
            });
            if !preview {
                let state = app.state::<AppState>();
                tray::build(app.handle(), state.monitor.clone(), state.settings.clone())?;
            }
            if !started_by_autostart {
                if let Some(window) = app.get_webview_window("main") {
                    window.show()?;
                    window.set_focus()?;
                }
            }
            Ok(())
        })
        .run(context)
        .expect("error while running tauri application");
}

fn is_autostart_launch<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .any(|argument| argument.as_ref() == OsStr::new("--autostart"))
}

#[cfg(test)]
mod startup_tests {
    use super::is_autostart_launch;

    #[test]
    fn recognizes_hidden_autostart_launches() {
        assert!(is_autostart_launch(["quotadial", "--autostart"]));
        assert!(!is_autostart_launch(["quotadial"]));
    }
}
