use super::{api_credentials, live_usage};
use crate::{
    settings::{CustomSubscription, SettingsRuntime, SubscriptionConnector::*},
    storage::repository::AccountRepository,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{Arc, RwLock},
};
use tokio::{io::AsyncWriteExt, sync::watch};

#[derive(Clone, Default)]
pub struct ApiUsage(Arc<RwLock<HashMap<String, ApiResult>>>);

#[derive(Clone, Default)]
struct ApiResult {
    snapshot: Option<Value>,
    error: Option<&'static str>,
}

impl ApiUsage {
    pub fn snapshot(&self, id: &str) -> Option<Value> {
        self.0.read().ok()?.get(id)?.snapshot.clone()
    }

    pub fn status(&self, preview: bool, id: &str) -> &'static str {
        if api_credentials::read(preview, id).is_none() {
            return "待连接 API Key";
        }
        let Ok(results) = self.0.read() else {
            return "等待采集";
        };
        match results.get(id) {
            Some(entry) if entry.error.is_some() => entry.error.unwrap_or("采集失败"),
            Some(entry) if entry.snapshot.is_some() => "已连接",
            _ => "等待采集",
        }
    }

    pub fn remove(&self, preview: bool, id: &str) {
        api_credentials::delete(preview, id);
        if let Ok(mut results) = self.0.write() {
            results.remove(id);
        }
    }

    fn publish(&self, repository: &AccountRepository, id: &str, snapshot: Value) {
        live_usage::record_snapshot(repository, id, &snapshot);
        if let Ok(mut results) = self.0.write() {
            results.insert(
                id.into(),
                ApiResult {
                    snapshot: Some(snapshot),
                    error: None,
                },
            );
        }
    }

    pub async fn connect(
        &self,
        settings: &SettingsRuntime,
        repository: &AccountRepository,
        preview: bool,
        id: &str,
        key: &str,
    ) -> Result<(), &'static str> {
        let entry = settings
            .current()
            .custom_subscriptions
            .into_iter()
            .find(|entry| entry.id == id)
            .filter(|entry| entry.connector.is_some_and(|provider| provider.uses_api()))
            .ok_or("请先保存 API 订阅")?;
        let key = key.trim();
        if !(8..=1024).contains(&key.len())
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_./+=~".contains(&c))
        {
            return Err("API Key 格式无效");
        }
        let snapshot = fetch(&entry, key).await?;
        if !settings
            .current()
            .custom_subscriptions
            .iter()
            .any(|item| item.id == id && item.connector == entry.connector)
        {
            return Err("订阅已移除");
        }
        let previous = api_credentials::read(preview, id);
        if previous.as_deref().is_some_and(|old| old != key) {
            repository
                .clear_provider_quota(id)
                .map_err(|_| "无法清除上一账号的额度历史")?;
        }
        api_credentials::write(preview, id, key)?;
        self.publish(repository, id, snapshot);
        Ok(())
    }

    pub async fn run(
        self,
        settings: SettingsRuntime,
        repository: Arc<AccountRepository>,
        preview: bool,
        mut shutdown: watch::Receiver<bool>,
    ) {
        loop {
            if *shutdown.borrow() {
                break;
            }
            let config = settings.current();
            for entry in config
                .custom_subscriptions
                .iter()
                .filter(|entry| entry.connector.is_some_and(|provider| provider.uses_api()))
            {
                let Some(key) = api_credentials::read(preview, &entry.id) else {
                    continue;
                };
                let result = tokio::select! {
                    result = fetch(entry, &key) => result,
                    _ = shutdown.changed() => return,
                };
                if api_credentials::read(preview, &entry.id).as_deref() != Some(&key) {
                    continue;
                }
                match result {
                    Ok(snapshot) => self.publish(&repository, &entry.id, snapshot),
                    Err(error) => {
                        if let Ok(mut results) = self.0.write() {
                            results.entry(entry.id.clone()).or_default().error = Some(error);
                        }
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(config.account_refresh_duration()) => {},
                _ = shutdown.changed() => break,
            }
        }
    }
}

async fn request(url: &'static str, key: &str) -> Result<Value, &'static str> {
    #[cfg(windows)]
    let executable =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("找不到系统 curl")?)
            .join("System32/curl.exe");
    #[cfg(not(windows))]
    let executable = std::path::PathBuf::from("/usr/bin/curl");
    let mut command = tokio::process::Command::new(executable);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .args([
            "-q",
            "--config",
            "-",
            "--fail",
            "--silent",
            "--proto",
            "=https",
            "--max-time",
            "12",
            "--max-filesize",
            "262144",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "无法启动额度请求")?;
    let mut input = child.stdin.take().ok_or("无法发送额度请求")?;
    let header = format!("header = \"Authorization: Bearer {key}\"\n");
    input
        .write_all(header.as_bytes())
        .await
        .map_err(|_| "无法发送额度请求")?;
    drop(input);
    let output = child.wait_with_output().await.map_err(|_| "额度请求失败")?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(22) => "API 拒绝请求，请核对 Key 和区域",
            _ => "额度接口连接失败",
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "额度接口返回了无法识别的数据")
}

async fn fetch(entry: &CustomSubscription, key: &str) -> Result<Value, &'static str> {
    if entry.connector == Some(Deepseek) {
        let response = request("https://api.deepseek.com/user/balance", key).await?;
        return parse_deepseek(&response, chrono::Utc::now().timestamp_millis());
    }
    let endpoints = match entry.connector {
        Some(Minimax) => [
            "https://api.minimax.io/v1/token_plan/remains",
            "https://api.minimax.io/v1/api/openplatform/coding_plan/remains",
        ],
        Some(MinimaxCn) => [
            "https://api.minimaxi.com/v1/token_plan/remains",
            "https://api.minimaxi.com/v1/api/openplatform/coding_plan/remains",
        ],
        _ => return Err("此订阅使用控制台查看额度"),
    };
    let mut error = "套餐未返回可读取的配额";
    for url in endpoints {
        match request(url, key)
            .await
            .and_then(|value| parse_minimax(&value, chrono::Utc::now().timestamp_millis()))
        {
            Ok(snapshot) => return Ok(snapshot),
            Err(cause) => error = cause,
        }
        if error == "额度接口连接失败" {
            break;
        }
    }
    Err(error)
}

fn parse_deepseek(value: &Value, observed: i64) -> Result<Value, &'static str> {
    let balance = value["balance_infos"]
        .as_array()
        .ok_or("未返回 DeepSeek 余额")?;
    let amount = |item: &Value, name: &str| {
        item[name]
            .as_str()
            .filter(|value| value.parse::<f64>().is_ok_and(f64::is_finite))
            .map(str::to_owned)
    };
    let balances: Vec<_> = balance.iter().filter_map(|item| {
        let currency = item["currency"].as_str()?;
        if !matches!(currency, "CNY" | "USD") { return None };
        Some(json!({ "currency": currency, "total": amount(item, "total_balance")?,
            "granted": amount(item, "granted_balance"), "toppedUp": amount(item, "topped_up_balance") }))
    }).collect();
    if balances.is_empty() {
        return Err("未返回可识别的 DeepSeek 余额");
    }
    Ok(
        json!({ "source": "api", "observedAt": observed, "groups": [], "balances": balances,
        "available": value["is_available"].as_bool() }),
    )
}

fn parse_minimax(value: &Value, observed: i64) -> Result<Value, &'static str> {
    let data = value.get("data").unwrap_or(value);
    if [value, data].iter().any(|value| {
        value["base_resp"]["status_code"]
            .as_i64()
            .is_some_and(|status| status != 0)
    }) {
        return Err("MiniMax 拒绝查询，请核对套餐 Key 和区域");
    }
    let items = data["model_remains"]
        .as_array()
        .ok_or("套餐未返回可读取的配额")?;
    let mut groups = Vec::new();
    for item in items.iter().take(30) {
        let Some(name) = item["model_name"]
            .as_str()
            .filter(|name| !name.is_empty() && name.len() <= 120)
        else {
            continue;
        };
        let integer = |field: &str| {
            item[field]
                .as_i64()
                .or_else(|| item[field].as_str()?.parse().ok())
        };
        let reset = |field: &str| {
            integer(field).filter(|at| *at > 0).map_or(0, |at| {
                if at >= 100_000_000_000 {
                    at / 1000
                } else {
                    at
                }
            })
        };
        let decimal = |field: &str| {
            item[field]
                .as_f64()
                .or_else(|| item[field].as_str()?.trim_end_matches('%').parse().ok())
        };
        let mut quotas = Vec::new();
        for (id, prefix, end) in [
            ("seven_day", "current_weekly", "weekly_end_time"),
            ("five_hour", "current_interval", "end_time"),
        ] {
            // The legacy schema calls the remaining counter "usage_count".
            let counts = integer(&format!("{prefix}_total_count"))
                .filter(|total| *total > 0)
                .zip(integer(&format!("{prefix}_usage_count")))
                .filter(|(total, remaining)| (0..=(*total)).contains(remaining));
            let explicit = decimal(&format!("{prefix}_remaining_percent"))
                .filter(|remaining| (0.0..=100.0).contains(remaining));
            let from_used = decimal(&format!("{prefix}_used_percent"))
                .zip(decimal(&format!("{prefix}_total_percent")))
                .filter(|(used, total)| {
                    total.is_finite() && *total > 0.0 && (0.0..=*total).contains(used)
                })
                .map(|(used, total)| 100.0 * (1.0 - used / total));
            if let Some(remaining) = explicit
                .or_else(|| {
                    counts.map(|(total, remaining)| 100.0 * remaining as f64 / total as f64)
                })
                .or(from_used)
            {
                quotas.push(json!({"id": id, "remaining": remaining, "resetsAt": reset(end),
                    "remainingCount": counts.map(|(_, remaining)| remaining), "totalCount": counts.map(|(total, _)| total)}));
            }
        }
        if !quotas.is_empty() {
            groups.push(json!({ "name": name, "quotas": quotas }));
        }
    }
    if groups.is_empty() {
        return Err("套餐未返回可读取的配额");
    }
    // Text/model groups precede ancillary video, image, and audio services.
    groups.sort_by_key(|group| {
        let name = group["name"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        !(name == "general"
            || name.contains("minimax-m")
            || name.starts_with("m2.")
            || name.contains("text")
            || name.contains("llm"))
    });
    Ok(json!({ "source": "api", "observedAt": observed, "groups": groups }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_deepseek_balance_without_converting_to_percent() {
        let data = json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "1.25",
            "granted_balance": "0.25", "topped_up_balance": "1.00"}]});
        let result = parse_deepseek(&data, 5000).unwrap();
        assert_eq!(result["balances"][0]["total"], "1.25");
        assert_eq!(result["groups"], json!([]));
    }

    #[test]
    fn parses_minimax_remaining_count_and_ignores_placeholder_limits() {
        let data = json!({"base_resp": {"status_code":0}, "model_remains": [{"model_name":"MiniMax-M2",
            "current_interval_total_count":100, "current_interval_usage_count":20, "end_time":1796155200000_i64,
            "current_weekly_total_count":0, "current_weekly_usage_count":0 }]});
        let result = parse_minimax(&data, 5000).unwrap();
        let quotas = result["groups"][0]["quotas"].as_array().unwrap();
        assert_eq!(quotas.len(), 1);
        assert_eq!(quotas[0]["remaining"], 20.0);
        assert_eq!(quotas[0]["resetsAt"], 1796155200);
        assert!(parse_minimax(&json!({"base_resp":{"status_code":1004}}), 5000).is_err());
    }
}
