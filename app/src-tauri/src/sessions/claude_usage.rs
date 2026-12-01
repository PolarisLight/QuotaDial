use crate::domain::{
    account::DailyUsageBucket,
    dashboard::AccountUsageView,
    session::{
        LocalSessionView, MonthlyUsageSummary, SessionDiagnostics, SessionSummary, TokenBreakdown,
    },
};
use chrono::{Datelike, Local, Months, TimeZone};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsage {
    usage: AccountUsageView,
    sessions: LocalSessionView,
}

struct Observation {
    session: String,
    model: Option<String>,
    project: Option<String>,
    timestamp: i64,
    date: String,
    tokens: TokenBreakdown,
}

fn add_tokens(target: &mut TokenBreakdown, value: &TokenBreakdown) {
    target.input_tokens += value.input_tokens;
    target.cached_input_tokens += value.cached_input_tokens;
    target.output_tokens += value.output_tokens;
}

fn collect_files(root: &Path, earliest: SystemTime, depth: u8, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            collect_files(&path, earliest, depth - 1, files);
        } else if kind.is_file()
            && path.extension().is_some_and(|ext| ext == "jsonl")
            && entry
                .metadata()
                .and_then(|info| info.modified())
                .is_ok_and(|time| time >= earliest)
        {
            files.push(path);
        }
    }
}

fn observation(line: &str, from: i64) -> Option<(String, Observation)> {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if value["type"] != "assistant" {
        return None;
    }
    let timestamp = chrono::DateTime::parse_from_rfc3339(value["timestamp"].as_str()?).ok()?;
    if timestamp.timestamp() < from {
        return None;
    }
    let message = &value["message"];
    let id = message["id"].as_str()?.to_owned();
    let usage = message["usage"].as_object()?;
    let amount = |key: &str| {
        usage
            .get(key)
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(0, 1_000_000_000)
    };
    let cached = amount("cache_read_input_tokens");
    let tokens = TokenBreakdown {
        input_tokens: amount("input_tokens") + amount("cache_creation_input_tokens") + cached,
        cached_input_tokens: cached,
        output_tokens: amount("output_tokens"),
        reasoning_output_tokens: 0,
    };
    if tokens.total() == 0 {
        return None;
    }
    Some((
        id,
        Observation {
            session: value["sessionId"].as_str()?.to_owned(),
            model: message["model"].as_str().map(str::to_owned),
            project: value["cwd"].as_str().map(str::to_owned),
            timestamp: timestamp.timestamp(),
            date: timestamp.with_timezone(&Local).date_naive().to_string(),
            tokens,
        },
    ))
}

pub fn read(projects: &Path) -> Option<ClaudeUsage> {
    let now = Local::now();
    let first_day = now.date_naive().with_day(1)?;
    let month_start = Local
        .from_local_datetime(&first_day.and_hms_opt(0, 0, 0)?)
        .earliest()?
        .timestamp();
    let month_end = Local
        .from_local_datetime(
            &first_day
                .checked_add_months(Months::new(1))?
                .and_hms_opt(0, 0, 0)?,
        )
        .earliest()?
        .timestamp();
    let from = month_start.min(now.timestamp() - 14 * 86400);
    let mut files = Vec::new();
    collect_files(
        projects,
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(from as u64),
        4,
        &mut files,
    );
    let mut records = HashMap::<String, Observation>::new();
    let mut scanned = 0;
    for file in files {
        let Ok(file) = File::open(file) else { continue };
        scanned += 1;
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if let Some((id, item)) = observation(&line, from) {
                let entry = records.entry(id);
                entry
                    .and_modify(|existing| {
                        if item.tokens.total() >= existing.tokens.total()
                            && item.timestamp >= existing.timestamp
                        {
                            existing.tokens = item.tokens.clone();
                        }
                    })
                    .or_insert(item);
            }
        }
    }
    if records.is_empty() {
        return None;
    }

    let mut daily = BTreeMap::<String, i64>::new();
    let mut monthly = TokenBreakdown::default();
    let mut sessions = HashMap::<String, SessionSummary>::new();
    for item in records.into_values() {
        *daily.entry(item.date.clone()).or_default() += item.tokens.total();
        let session = sessions
            .entry(item.session.clone())
            .or_insert_with(|| SessionSummary {
                title: format!(
                    "Claude 会话 {}",
                    item.session.chars().take(8).collect::<String>()
                ),
                session_id: item.session,
                project_path: None,
                last_active_at: 0,
                primary_model: None,
                tokens: TokenBreakdown::default(),
                monthly_tokens: TokenBreakdown::default(),
                equivalent_cost_usd: None,
                monthly_equivalent_cost_usd: None,
                priced_tokens: 0,
                unpriced_tokens: 0,
                monthly_priced_tokens: 0,
                monthly_unpriced_tokens: 0,
                child_session_count: 0,
            });
        add_tokens(&mut session.tokens, &item.tokens);
        session.unpriced_tokens += item.tokens.total();
        if item.timestamp >= month_start && item.timestamp < month_end {
            add_tokens(&mut session.monthly_tokens, &item.tokens);
            add_tokens(&mut monthly, &item.tokens);
            session.monthly_unpriced_tokens += item.tokens.total();
        }
        if item.timestamp >= session.last_active_at {
            session.last_active_at = item.timestamp;
            session.primary_model = item.model;
            session.project_path = item.project;
        }
    }
    let mut sessions: Vec<_> = sessions.into_values().collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.last_active_at));
    Some(ClaudeUsage {
        usage: AccountUsageView {
            lifetime_tokens: None,
            peak_daily_tokens: daily.values().copied().max(),
            daily_usage_buckets: daily
                .into_iter()
                .map(|(start_date, tokens)| DailyUsageBucket { start_date, tokens })
                .collect(),
        },
        sessions: LocalSessionView {
            sessions,
            monthly_summary: MonthlyUsageSummary {
                period_start: month_start,
                period_end: month_end,
                unpriced_tokens: monthly.total(),
                tokens: monthly,
                ..Default::default()
            },
            diagnostics: SessionDiagnostics {
                scanned_files: scanned,
                last_imported_at: Some(now.timestamp()),
                ..Default::default()
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_cached_input_once_and_deduplicates_streamed_messages() {
        let root = tempfile::tempdir().unwrap();
        let timestamp = Local::now().to_rfc3339();
        let event = |output| {
            serde_json::json!({
                "type": "assistant", "timestamp": timestamp, "sessionId": "session-a",
                "message": {"id": "message-a", "usage": {
                    "input_tokens": 10, "cache_read_input_tokens": 20,
                    "cache_creation_input_tokens": 5, "output_tokens": output
                }}
            })
        };
        fs::write(
            root.path().join("session-a.jsonl"),
            format!("{}\n{}\n", event(3), event(8)),
        )
        .unwrap();
        let result = read(root.path()).unwrap();
        assert_eq!(result.usage.daily_usage_buckets[0].tokens, 43);
        assert_eq!(result.sessions.sessions[0].tokens.cached_input_tokens, 20);
    }
}
