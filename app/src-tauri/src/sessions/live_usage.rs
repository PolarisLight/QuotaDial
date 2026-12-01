use crate::storage::repository::{AccountRepository, RateObservation};
use chrono::{Datelike, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::sync::watch;

#[derive(Default, Clone)]
pub struct LiveUsage(pub Arc<RwLock<Option<Value>>>);

impl LiveUsage {
    pub fn snapshot(&self) -> Option<Value> {
        self.0.read().ok().and_then(|value| value.clone())
    }
}

fn reset_timestamp(raw: &str, now: i64) -> i64 {
    let Some((label, zone)) = raw.rsplit_once(" (") else {
        return 0;
    };
    let offset = match zone.trim_end_matches(')') {
        "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Taipei" => 8 * 3600,
        "UTC" | "Etc/UTC" => 0,
        _ => return 0,
    };
    let offset = FixedOffset::east_opt(offset).unwrap();
    let Some(now) = offset.timestamp_opt(now, 0).single() else {
        return 0;
    };
    let normalized;
    let label = if !label.contains(':') {
        let Some(suffix) = label.get(label.len().saturating_sub(2)..) else {
            return 0;
        };
        if !matches!(suffix, "am" | "pm") {
            return 0;
        }
        normalized = format!("{}:00{suffix}", &label[..label.len() - 2]);
        normalized.as_str()
    } else {
        label
    };
    [now.year() - 1, now.year(), now.year() + 1]
        .into_iter()
        .filter_map(|year| {
            let input = format!("{year} {label}");
            let naive = NaiveDateTime::parse_from_str(&input, "%Y %b %e, %I:%M%p").ok()?;
            Some(offset.from_local_datetime(&naive).single()?.timestamp())
        })
        .min_by_key(|candidate| (*candidate - now.timestamp()).abs())
        .unwrap_or(0)
}

pub fn parse_claude(output: &str, observed_at: i64) -> Option<Value> {
    let mut windows = Vec::new();
    for line in output.lines().map(str::trim) {
        let Some((id, value)) = line
            .strip_prefix("Current session: ")
            .map(|value| ("five_hour", value))
            .or_else(|| {
                line.strip_prefix("Current week (all models): ")
                    .map(|value| ("seven_day", value))
            })
        else {
            continue;
        };
        let Some((percent, tail)) = value.split_once("% used") else {
            continue;
        };
        let Some(used) = percent
            .parse::<f64>()
            .ok()
            .filter(|value| (0.0..=100.0).contains(value))
        else {
            continue;
        };
        let reset = tail
            .split_once("resets ")
            .map_or(0, |(_, reset)| reset_timestamp(reset, observed_at / 1000));
        windows.push(json!({"id":id,"remaining":100.0-used,"resetsAt":reset}));
    }
    (!windows.is_empty())
        .then(|| json!({"observedAt": observed_at, "source":"cli", "windows": windows}))
}

pub fn provider_executable(home: &std::path::Path, provider: &str) -> PathBuf {
    match (cfg!(windows), provider) {
        (true, "antigravity") => home.join("AppData/Local/agy/bin/agy.exe"),
        (true, "claude") => {
            home.join("AppData/Roaming/npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe")
        }
        (false, "antigravity") => home.join(".gemini/bin/agy"),
        _ => home.join(".local/bin/claude"),
    }
}

pub fn quota_observations(provider: &str, snapshot: &Value) -> Vec<RateObservation> {
    let Some(observed_at) = snapshot["observedAt"]
        .as_i64()
        .map(|ms| ms / 1000)
        .filter(|time| *time > 0)
    else {
        return Vec::new();
    };
    let claude = json!([{ "name": "Claude Code", "quotas": snapshot["windows"] }]);
    let groups = if provider == "claude" && snapshot.get("groups").is_none() {
        &claude
    } else {
        &snapshot["groups"]
    };
    let mut observations = Vec::new();
    for group in groups.as_array().into_iter().flatten().take(30) {
        let Some(name) = group["name"].as_str() else {
            continue;
        };
        for window in group["quotas"].as_array().into_iter().flatten() {
            let (Some(window_id), Some(remaining), Some(resets_at)) = (
                window["id"].as_str(),
                window["remaining"].as_f64(),
                window["resetsAt"].as_i64(),
            ) else {
                continue;
            };
            let duration = match window_id {
                "seven_day" => 10080,
                "five_hour" => 300,
                "daily" => 1440,
                "monthly" => 43200,
                _ => continue,
            };
            if !(0.0..=100.0).contains(&remaining) || resets_at < 0 {
                continue;
            }
            observations.push(RateObservation {
                observed_at,
                resets_at,
                limit_id: name.into(),
                window_kind: window_id.into(),
                window_duration_mins: duration,
                used_percent: 100.0 - remaining,
            });
        }
    }
    observations
}

pub fn record_snapshot(repository: &AccountRepository, provider: &str, snapshot: &Value) {
    for point in quota_observations(provider, snapshot) {
        if let Err(error) = repository.record_provider_quota(provider, &point.limit_id, &point) {
            log::warn!("Could not store provider quota observation: {error}");
        }
    }
}

pub async fn poll(
    provider: &'static str,
    exe: PathBuf,
    args: &'static [&'static str],
    parse: fn(&str, i64) -> Option<Value>,
    data: LiveUsage,
    repository: Arc<AccountRepository>,
    mut shutdown: watch::Receiver<bool>,
    mut settings: watch::Receiver<crate::settings::AppSettings>,
) {
    loop {
        if *shutdown.borrow() {
            break;
        }
        if !settings.borrow().subscription_enabled(provider) || !exe.is_file() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(60)) => {},
                _ = settings.changed() => {},
                _ = shutdown.changed() => break,
            }
            continue;
        }
        let mut command = tokio::process::Command::new(&exe);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let output = command
            .current_dir(std::env::temp_dir())
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .args(args)
            .output();
        let collected = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(24), output) => result,
            _ = shutdown.changed() => break,
        };
        if let Ok(Ok(result)) = collected {
            if result.status.success() {
                if let Some(value) = parse(
                    &String::from_utf8_lossy(&result.stdout),
                    Utc::now().timestamp_millis(),
                ) {
                    record_snapshot(&repository, provider, &value);
                    if let Ok(mut state) = data.0.write() {
                        *state = Some(value);
                    }
                }
            }
        }
        let deadline = tokio::time::Instant::now() + settings.borrow().account_refresh_duration();
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                _ = settings.changed() => {
                    if !settings.borrow().subscription_enabled(provider) { break; }
                },
                _ = shutdown.changed() => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_current_windows_and_full_hour_reset() {
        let now = Utc
            .with_ymd_and_hms(2026, 12, 1, 20, 0, 0)
            .unwrap()
            .timestamp_millis();
        let value = parse_claude("Current session: 25% used · resets Dec 2, 3:40am (Asia/Shanghai)\nCurrent week (all models): 51% used · resets Dec 7, 4am (Asia/Shanghai)", now).unwrap();
        assert_eq!(value["windows"][0]["remaining"], 75.0);
        assert_eq!(value["windows"][1]["remaining"], 49.0);
        assert_eq!(
            value["windows"][1]["resetsAt"],
            Utc.with_ymd_and_hms(2026, 12, 6, 20, 0, 0)
                .unwrap()
                .timestamp()
        );
    }
}
