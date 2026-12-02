use crate::storage::repository::{AccountRepository, RateObservation};
use chrono::{Datelike, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct LiveUsage {
    snapshot: Arc<RwLock<Option<Value>>>,
    status: Arc<RwLock<Option<&'static str>>>,
    cli_cache: Arc<PathBuf>,
    desktop_cache: Option<Arc<PathBuf>>,
    updates: watch::Sender<()>,
    publish_lock: Arc<std::sync::Mutex<()>>,
}

impl LiveUsage {
    pub fn with_cache(
        cli_cache: PathBuf,
        desktop_cache: Option<PathBuf>,
        use_desktop: bool,
        updates: watch::Sender<()>,
    ) -> Self {
        let snapshot = if use_desktop {
            desktop_cache
                .as_deref()
                .and_then(|path| cached_snapshot(path, "desktop"))
        } else {
            cached_snapshot(&cli_cache, "cli")
        };
        Self {
            snapshot: Arc::new(RwLock::new(snapshot)),
            status: Arc::default(),
            cli_cache: Arc::new(cli_cache),
            desktop_cache: desktop_cache.map(Arc::new),
            updates,
            publish_lock: Arc::default(),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.updates.subscribe()
    }
    pub fn snapshot(&self) -> Option<Value> {
        self.snapshot.read().ok()?.clone()
    }

    pub fn status(&self) -> Option<&'static str> {
        *self.status.read().ok()?
    }

    pub fn set_status(&self, status: Option<&'static str>) {
        if let Ok(mut current) = self.status.write() {
            *current = status;
        }
    }

    pub fn publish(&self, repository: &AccountRepository, provider: &str, value: Value) {
        let Ok(_publish) = self.publish_lock.lock() else {
            return;
        };
        let Ok(mut snapshot) = self.snapshot.write() else {
            return;
        };
        if snapshot.as_ref().is_some_and(|previous| {
            previous["source"] == value["source"]
                && previous["observedAt"].as_i64() > value["observedAt"].as_i64()
        }) {
            return;
        }
        *snapshot = Some(value.clone());
        drop(snapshot);
        self.set_status(None);
        self.updates.send_replace(());
        record_snapshot(repository, provider, &value);
        let cache = match value["source"].as_str() {
            Some("cli") => Some(&self.cli_cache),
            Some("desktop") => self.desktop_cache.as_ref(),
            _ => None,
        };
        if let Some(path) = cache {
            let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            if let Err(error) = std::fs::write(&temp, value.to_string())
                .and_then(|_| std::fs::rename(&temp, path.as_ref()))
            {
                let _ = std::fs::remove_file(temp);
                log::warn!("Could not save {provider} quota snapshot: {error}");
            }
        }
    }
}

fn cached_snapshot(path: &std::path::Path, source: &str) -> Option<Value> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(65_537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65_536 {
        return None;
    }
    let mut value: Value = serde_json::from_slice(&bytes).ok()?;
    if value["source"] != source || !value["observedAt"].as_i64().is_some_and(|time| time > 0) {
        return None;
    }
    value["cached"] = json!(true);
    Some(value)
}

pub(super) fn reset_timestamp(raw: &str, now: i64) -> i64 {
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

pub fn provider_executable(home: &std::path::Path, provider: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let (binary, override_var, candidates) = match provider {
            "antigravity" => (
                "agy.exe",
                "QUOTADIAL_AGY_PATH",
                vec![local.join("agy/bin/agy.exe")],
            ),
            "claude" => (
                "claude.exe",
                "QUOTADIAL_CLAUDE_PATH",
                vec![
                    home.join(".local/bin/claude.exe"),
                    local.join("Microsoft/WinGet/Links/claude.exe"),
                    roaming.join("npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
                ],
            ),
            _ => return None,
        };
        std::env::var_os(override_var)
            .map(PathBuf::from)
            .into_iter()
            .chain(candidates)
            .chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .map(|directory| directory.join(binary)),
            )
            .find(|path| path.is_absolute() && path.is_file())
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let (binary, override_var) = match provider {
            "antigravity" => ("agy", "QUOTADIAL_AGY_PATH"),
            "claude" => ("claude", "QUOTADIAL_CLAUDE_PATH"),
            _ => return None,
        };
        use std::os::unix::fs::PermissionsExt;
        std::env::var_os(override_var)
            .map(PathBuf::from)
            .into_iter()
            .chain([home.join(".local/bin").join(binary)])
            .chain(std::env::split_paths(&path).map(|directory| directory.join(binary)))
            .chain(
                ["/opt/homebrew/bin", "/usr/local/bin"]
                    .map(|directory| PathBuf::from(directory).join(binary)),
            )
            .chain((provider == "antigravity").then(|| home.join(".gemini/bin/agy")))
            .find(|path| {
                path.is_absolute()
                    && path.metadata().is_ok_and(|metadata| {
                        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                    })
            })
    }
}

pub(crate) const ANTIGRAVITY_USAGE_ARGS: &[&str] = &["-p", "/usage", "--print-timeout", "15s"];

pub(crate) async fn read_cli_usage(
    provider: &str,
    exe: &std::path::Path,
    args: &[&str],
    parse: fn(&str, i64) -> Option<Value>,
) -> Option<Value> {
    let mut command = tokio::process::Command::new(exe);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    if provider == "antigravity" {
        command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    }
    let output = command
        .current_dir(std::env::temp_dir())
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .args(args)
        .output();
    let result = tokio::time::timeout(Duration::from_secs(24), output)
        .await
        .ok()?
        .ok()?;
    if !result.status.success() {
        return None;
    }
    parse(
        &String::from_utf8_lossy(&result.stdout),
        Utc::now().timestamp_millis(),
    )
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
            if window["resetApproximate"] == true {
                continue;
            }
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
    home: PathBuf,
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
        let source = settings.borrow().antigravity_source;
        #[cfg(target_os = "macos")]
        let desktop_read = if provider == "antigravity"
            && settings.borrow().subscription_enabled(provider)
            && source == Some(crate::settings::AntigravitySource::Desktop)
        {
            let home = home.clone();
            match tokio::task::spawn_blocking(move || super::macos_antigravity::read(&home)).await {
                Ok(Ok(value)) => {
                    data.publish(&repository, provider, value);
                    true
                }
                Ok(Err(status)) => {
                    data.set_status(Some(status));
                    false
                }
                Err(_) => false,
            }
        } else {
            #[cfg(target_os = "macos")]
            if provider == "antigravity" {
                data.set_status(None);
            }
            false
        };
        #[cfg(not(target_os = "macos"))]
        let desktop_read = false;
        let use_cli = !(cfg!(target_os = "macos") && provider == "antigravity")
            || source == Some(crate::settings::AntigravitySource::Cli);
        let exe = (settings.borrow().subscription_enabled(provider) && use_cli)
            .then(|| provider_executable(&home, provider))
            .flatten();
        if !desktop_read && exe.is_none() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {},
                _ = settings.changed() => {},
                _ = shutdown.changed() => break,
            }
            continue;
        }
        if let Some(exe) = exe.filter(|_| !desktop_read) {
            let collected = tokio::select! {
                result = read_cli_usage(provider, &exe, args, parse) => result,
                _ = shutdown.changed() => break,
            };
            if let Some(value) = collected {
                data.publish(&repository, provider, value);
            }
        }
        let deadline = tokio::time::Instant::now() + settings.borrow().account_refresh_duration();
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                _ = settings.changed() => {
                    if !settings.borrow().subscription_enabled(provider)
                        || settings.borrow().antigravity_source != source { break; }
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
    fn restores_last_real_quota_and_notifies_immediately_on_fresh_collection() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-cli-quota.json");
        let (updates, mut changes) = watch::channel(());
        let connection = AccountRepository::open_in_memory().unwrap();
        let store = LiveUsage::with_cache(path.clone(), None, false, updates.clone());
        let initial = json!({"observedAt": 1000, "source": "cli", "windows": [
            {"id": "five_hour", "remaining": 96, "resetsAt": 0}
        ]});
        store.publish(&connection, "claude", initial.clone());
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();

        let restored = LiveUsage::with_cache(path, None, false, updates);
        let cached = restored.snapshot().unwrap();
        assert_eq!(cached["cached"], true);
        assert_eq!(cached["windows"], initial["windows"]);
        let mut fresh = initial;
        fresh["observedAt"] = json!(2000);
        restored.publish(&connection, "claude", fresh.clone());
        assert_eq!(restored.snapshot(), Some(fresh));
        assert!(changes.has_changed().unwrap());
    }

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
