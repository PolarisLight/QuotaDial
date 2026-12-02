use crate::{
    commands::{open_provider_dashboard, provider_readings, AppState},
    domain::dashboard::DashboardSnapshot,
    settings::AppSettings,
};
use serde_json::{Map, Value};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    AppHandle, Manager,
};

type MenuRow = (Option<String>, String);

pub(super) fn menu_rows(
    app: &AppHandle,
    settings: &AppSettings,
    snapshot: &DashboardSnapshot,
) -> Vec<MenuRow> {
    let state = app.state::<AppState>();
    let readings = provider_readings(app, &state).unwrap_or_default();
    rows(
        settings,
        snapshot,
        &readings,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn rows(
    settings: &AppSettings,
    snapshot: &DashboardSnapshot,
    readings: &Map<String, Value>,
    now: i64,
) -> Vec<MenuRow> {
    let mut rows = Vec::new();
    if settings.subscription_enabled("overview") {
        let mut values: Vec<_> = [(10_080, "一周"), (300, "5 小时")]
            .iter()
            .filter_map(|(minutes, label)| {
                let quota = snapshot
                    .primary_quota
                    .iter()
                    .chain(&snapshot.other_quotas)
                    .find(|quota| quota.window_duration_mins == *minutes)?;
                quota_text(label, quota.remaining_percent)
            })
            .collect();
        if values.is_empty() {
            if let Some(quota) = snapshot.primary_quota.as_ref() {
                values.extend(quota_text(&quota.label, quota.remaining_percent));
            }
        }
        append_quotas(&mut rows, "overview", "Codex", values, snapshot.is_stale);
    }
    let providers = [("claude", "Claude Code"), ("antigravity", "Antigravity")]
        .into_iter()
        .filter(|(id, _)| settings.subscription_enabled(id))
        .chain(
            settings
                .custom_subscriptions
                .iter()
                .map(|entry| (entry.id.as_str(), entry.name.as_str())),
        );
    for (id, name) in providers {
        let gemini_only = id == "antigravity";
        let name = if gemini_only {
            "Antigravity · Gemini"
        } else {
            name
        };
        let Some(reading) = readings.get(id) else {
            rows.push((Some(id.into()), title(name, Vec::new(), false)));
            continue;
        };
        let stale = reading["cached"] == true
            || reading["source"] != "manual"
                && reading["observedAt"].as_i64().is_some_and(|observed| {
                    now.saturating_sub(observed)
                        > settings.stale_after_mins.saturating_mul(60_000) as i64
                });
        let balances: Vec<_> = reading["balances"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|balance| {
                Some(format!(
                    "{} {}",
                    balance["currency"].as_str()?,
                    balance["total"].as_str()?
                ))
            })
            .collect();
        let groups: Vec<_> = reading["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|group| !gemini_only || group["name"] == "Gemini Models")
            .filter_map(|group| {
                let quotas = group["quotas"].as_array()?;
                let values: Vec<_> = [
                    ("seven_day", "一周"),
                    ("five_hour", "5 小时"),
                    ("daily", "每日"),
                    ("monthly", "月度"),
                ]
                .iter()
                .filter_map(|(id, label)| {
                    let quota = quotas.iter().find(|quota| quota["id"] == *id)?;
                    quota_text(label, quota["remaining"].as_f64()?)
                })
                .collect();
                (!values.is_empty()).then(|| (group["name"].as_str().unwrap_or(name), values))
            })
            .collect();
        if groups.len() > 1 {
            rows.push((Some(id.into()), quota_title(name, stale)));
            for (group, values) in groups {
                rows.push((None, format!("    {group}")));
                rows.extend(values.into_iter().map(|text| (Some(id.into()), text)));
            }
        } else if let Some((_, values)) = groups.into_iter().next() {
            append_quotas(&mut rows, id, name, values, stale);
        } else {
            rows.push((Some(id.into()), title(name, balances, stale)));
        }
    }
    rows
}

fn quota_text(label: &str, remaining: f64) -> Option<String> {
    (0.0..=100.0).contains(&remaining).then(|| {
        let used = 100.0 - remaining;
        let eighths = (used * 0.64).round() as usize;
        let (filled, partial) = (eighths / 8, eighths % 8);
        let bar = format!(
            "{}{}{}",
            "█".repeat(filled),
            ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"][partial],
            "░".repeat(8 - filled - usize::from(partial > 0))
        );
        format!("    {label}已用 {bar} {used:.0}%")
    })
}

fn append_quotas(
    rows: &mut Vec<MenuRow>,
    provider: &str,
    name: &str,
    quotas: Vec<String>,
    stale: bool,
) {
    let label = if quotas.is_empty() {
        title(name, Vec::new(), stale)
    } else {
        quota_title(name, stale)
    };
    rows.push((Some(provider.into()), label));
    rows.extend(quotas.into_iter().map(|text| (Some(provider.into()), text)));
}

fn quota_title(name: &str, stale: bool) -> String {
    if stale {
        format!("{name} · 上次记录")
    } else {
        name.into()
    }
}

fn title(name: &str, values: Vec<String>, stale: bool) -> String {
    if values.is_empty() {
        format!("{name}   等待额度")
    } else {
        let suffix = if stale { " · 上次记录" } else { "" };
        format!("{name}   {}{suffix}", values.join(" · "))
    }
}

pub(super) fn menu(app: &AppHandle, rows: &[MenuRow]) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    if rows.is_empty() {
        menu.append(&MenuItem::new(
            app,
            "请在设置中启用订阅",
            false,
            None::<&str>,
        )?)?;
    }
    for (index, (provider, text)) in rows.iter().enumerate() {
        if let Some(provider) = provider {
            // Quota rows and their subscription title open the same details page.
            let id = format!("quota-provider/{index}/{provider}");
            menu.append(&MenuItem::with_id(app, id, text, true, None::<&str>)?)?;
        } else {
            menu.append(&MenuItem::new(app, text, false, None::<&str>)?)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    if rows.iter().any(|(id, _)| id.as_deref() == Some("overview")) {
        menu.append(&MenuItem::with_id(
            app,
            "quota-refresh",
            "刷新 Codex",
            true,
            None::<&str>,
        )?)?;
    }
    for (id, title) in [
        ("quota-overview", "打开仪表盘"),
        ("quota-settings", "设置…"),
        ("quota-quit", "退出 QuotaDial"),
    ] {
        menu.append(&MenuItem::with_id(app, id, title, true, None::<&str>)?)?;
    }
    Ok(menu)
}

pub(super) fn handle_menu(app: &AppHandle, id: &str) {
    match id {
        "quota-overview" => super::show_main_window(app),
        "quota-refresh" => {
            let state = app.state::<AppState>();
            let monitor = state.monitor.clone();
            let sessions = state.sessions.clone();
            tauri::async_runtime::spawn(async move {
                let _ = tokio::join!(monitor.refresh(), sessions.rescan());
            });
        }
        "quota-settings" => super::show_settings(app),
        "quota-quit" => app.exit(0),
        provider => {
            if let Some((_, provider)) = provider
                .strip_prefix("quota-provider/")
                .and_then(|item| item.split_once('/'))
            {
                let _ = open_provider_dashboard(app.clone(), provider.to_owned());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppSettings;
    use serde_json::json;

    #[test]
    fn native_menu_uses_enabled_subscriptions_and_keeps_both_claude_windows() {
        let settings = AppSettings {
            disabled_subscriptions: vec!["overview".into(), "antigravity".into()],
            ..AppSettings::default()
        };
        let readings = json!({"claude": {
            "observedAt": 1000, "source": "cli", "groups": [{ "name":"Claude Code", "quotas":[
                {"id":"five_hour","remaining":96.0},
                {"id":"seven_day","remaining":48.0}
            ]}]
        }});
        let result = rows(
            &settings,
            &Default::default(),
            readings.as_object().unwrap(),
            1000,
        );
        assert_eq!(
            result
                .iter()
                .map(|(_, label)| label.as_str())
                .collect::<Vec<_>>(),
            [
                "Claude Code",
                "    一周已用 ████▏░░░ 52%",
                "    5 小时已用 ▍░░░░░░░ 4%",
            ]
        );
        assert!(result.iter().all(|(id, _)| id.as_deref() == Some("claude")));
    }

    #[test]
    fn antigravity_menu_shows_only_its_gemini_quota() {
        let settings = AppSettings {
            disabled_subscriptions: vec!["overview".into(), "claude".into()],
            ..AppSettings::default()
        };
        let mut readings = json!({"antigravity": {"groups": [
            {"name": "Claude and GPT models", "quotas": [{"id":"seven_day", "remaining":13}]},
            {"name": "Gemini Models", "quotas": [{"id":"seven_day", "remaining":89}]}
        ]}});
        let menu = rows(
            &settings,
            &Default::default(),
            readings.as_object().unwrap(),
            0,
        );
        assert_eq!(menu.len(), 2);
        assert_eq!(menu[0].1, "Antigravity · Gemini");
        assert!(menu[1].1.ends_with("11%"));
        assert!(menu
            .iter()
            .all(|(id, _)| id.as_deref() == Some("antigravity")));

        readings["antigravity"]["groups"]
            .as_array_mut()
            .unwrap()
            .pop();
        let menu = rows(
            &settings,
            &Default::default(),
            readings.as_object().unwrap(),
            0,
        );
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0].1, "Antigravity · Gemini   等待额度");
    }
}
