use crate::domain::{
    account::DailyUsageBucket,
    dashboard::AccountUsageView,
    session::{LocalSessionView, MonthlyUsageSummary, SessionSummary, TokenBreakdown},
};
use chrono::{Datelike, Local, Months, TimeZone};
use rusqlite::{Connection, OpenFlags, Result};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    time::Duration,
};

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalUsage {
    usage: AccountUsageView,
    sessions: LocalSessionView,
}

#[derive(Clone, Copy)]
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let (byte, rest) = data.split_first()?;
        *data = rest;
        if shift == 63 && *byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if *byte < 128 {
            return Some(value);
        }
    }
    None
}

// These tags follow Antigravity's CortexStepGeneratorMetadata, ChatModelMetadata,
// ModelUsageStats, CortexStepMetadata and CortexTrajectoryMetadata descriptors.
// Only the usage, model, timestamp and workspace fields are consumed.
fn fields(mut data: &[u8]) -> impl Iterator<Item = (u64, Field<'_>)> {
    std::iter::from_fn(move || {
        let result = (|| {
            let key = varint(&mut data)?;
            let field = match key & 7 {
                0 => Field::Number(varint(&mut data)?),
                wire @ (1 | 2 | 5) => {
                    let length = match wire {
                        1 => 8,
                        5 => 4,
                        _ => usize::try_from(varint(&mut data)?).ok()?,
                    };
                    let (bytes, rest) = data.split_at_checked(length)?;
                    data = rest;
                    Field::Bytes(bytes)
                }
                _ => return None,
            };
            Some((key >> 3, field))
        })();
        if result.is_none() {
            data = &[];
        }
        result
    })
}

fn bytes(data: &[u8], tag: u64) -> Option<&[u8]> {
    fields(data).find_map(|(number, field)| match field {
        Field::Bytes(value) if number == tag => Some(value),
        _ => None,
    })
}

fn number(data: &[u8], tag: u64) -> i64 {
    fields(data)
        .find_map(|(number, field)| match field {
            Field::Number(value) if number == tag => i64::try_from(value).ok(),
            _ => None,
        })
        .unwrap_or(0)
}

fn timestamp(data: &[u8], tag: u64) -> Option<i64> {
    let seconds = number(bytes(data, tag)?, 1);
    (seconds > 0 && Local.timestamp_opt(seconds, 0).single().is_some()).then_some(seconds)
}

fn add(total: &mut TokenBreakdown, value: &TokenBreakdown) {
    total.input_tokens += value.input_tokens;
    total.cached_input_tokens += value.cached_input_tokens;
    total.output_tokens += value.output_tokens;
    total.reasoning_output_tokens += value.reasoning_output_tokens;
}

struct Generation {
    time: Option<i64>,
    model: Option<String>,
    tokens: TokenBreakdown,
}

fn conversation_titles(directory: &Path) -> Result<HashMap<String, String>> {
    let db = Connection::open_with_flags(
        directory.join("conversation_summaries.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(Duration::from_millis(400))?;
    let mut statement =
        db.prepare("SELECT conversation_id, title FROM conversation_summaries WHERE title != ''")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect()
}

fn read_db(path: &Path) -> Result<(String, Option<String>, i64, Vec<Generation>)> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(400))?;
    let transaction = db.unchecked_transaction()?;
    let id: String = transaction.query_row(
        "SELECT cascade_id FROM trajectory_meta LIMIT 1",
        [],
        |row| row.get(0),
    )?;
    let trajectory: Vec<u8> = transaction.query_row(
        "SELECT data FROM trajectory_metadata_blob LIMIT 1",
        [],
        |row| row.get(0),
    )?;
    let project = bytes(&trajectory, 7)
        .and_then(|uri| std::str::from_utf8(uri).ok())
        .and_then(|uri| tauri::Url::parse(uri).ok())
        .and_then(|uri| uri.to_file_path().ok())
        .map(|path| path.to_string_lossy().into_owned());
    let mut by_id = HashMap::new();
    let mut by_step = HashMap::new();
    let mut latest = timestamp(&trajectory, 2).unwrap_or(0);
    {
        let mut statement =
            transaction.prepare("SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (idx, metadata) = row?;
            let time = timestamp(&metadata, 8)
                .or_else(|| timestamp(&metadata, 7))
                .or_else(|| timestamp(&metadata, 1));
            if let Some(time) = time {
                latest = latest.max(time);
                by_step.insert(idx, time);
                if let Some(message) = bytes(&metadata, 9).and_then(|usage| bytes(usage, 7)) {
                    by_id.entry(message.to_vec()).or_insert(time);
                }
            }
        }
    }
    let mut generations = Vec::new();
    let mut seen = HashSet::new();
    let mut statement = transaction.prepare("SELECT data FROM gen_metadata ORDER BY idx")?;
    for data in statement.query_map([], |row| row.get::<_, Vec<u8>>(0))? {
        let data = data?;
        let Some(chat) = bytes(&data, 1) else {
            continue;
        };
        let Some(usage) = bytes(chat, 4) else {
            continue;
        };
        let amount = |tag| number(usage, tag).clamp(0, 1_000_000_000);
        let cached = amount(5);
        let output = amount(3);
        let tokens = TokenBreakdown {
            input_tokens: amount(2) + amount(4) + cached,
            cached_input_tokens: cached,
            output_tokens: output,
            reasoning_output_tokens: amount(9).min(output),
        };
        if tokens.total() == 0 {
            continue;
        }
        let message = bytes(usage, 7).filter(|value| !value.is_empty());
        if message.is_some_and(|value| !seen.insert(value.to_vec())) {
            continue;
        }
        let time = message
            .and_then(|key| by_id.get(key).copied())
            .or_else(|| {
                fields(&data)
                    .filter(|(tag, _)| *tag == 2)
                    .find_map(|(_, field)| {
                        let index = match field {
                            Field::Number(index) => index,
                            Field::Bytes(mut packed) => varint(&mut packed)?,
                        };
                        by_step.get(&i64::try_from(index).ok()?).copied()
                    })
            })
            .or_else(|| bytes(chat, 9).and_then(|start| timestamp(start, 4)));
        let model = bytes(chat, 21)
            .or_else(|| bytes(chat, 19))
            .and_then(|value| std::str::from_utf8(value).ok())
            .filter(|value| {
                !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
            })
            .map(str::to_owned);
        generations.push(Generation {
            time,
            model,
            tokens,
        });
    }
    Ok((id, project, latest, generations))
}

pub fn read(home: &Path) -> Option<LocalUsage> {
    let now = Local::now();
    let first = now.date_naive().with_day(1)?;
    let month_start = Local
        .from_local_datetime(&first.and_hms_opt(0, 0, 0)?)
        .earliest()?
        .timestamp();
    let month_end = Local
        .from_local_datetime(
            &first
                .checked_add_months(Months::new(1))?
                .and_hms_opt(0, 0, 0)?,
        )
        .earliest()?
        .timestamp();
    let mut daily = BTreeMap::<String, i64>::new();
    let mut view = LocalSessionView {
        monthly_summary: MonthlyUsageSummary {
            period_start: month_start,
            period_end: month_end,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut sessions_seen = HashSet::new();
    let mut untimed = 0;
    let mut unreadable = 0;
    for directory in [".gemini/antigravity", ".gemini/antigravity-cli"] {
        let root = home.join(directory);
        let Ok(entries) = fs::read_dir(root.join("conversations")) else {
            continue;
        };
        let titles = conversation_titles(&root).unwrap_or_default();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "db") {
                continue;
            }
            let Ok((id, project, latest, generations)) = read_db(&path) else {
                unreadable += 1;
                continue;
            };
            if id.is_empty() || !sessions_seen.insert(id.clone()) {
                continue;
            }
            view.diagnostics.scanned_files += 1;
            let mut total = TokenBreakdown::default();
            let mut monthly = TokenBreakdown::default();
            let mut models = BTreeMap::<String, i64>::new();
            for generation in generations {
                add(&mut total, &generation.tokens);
                if let Some(model) = generation.model {
                    *models.entry(model).or_default() += generation.tokens.total();
                }
                if let Some(time) = generation.time {
                    if (month_start..month_end).contains(&time) {
                        add(&mut monthly, &generation.tokens);
                    }
                    if let Some(date) = Local.timestamp_opt(time, 0).single() {
                        *daily.entry(date.date_naive().to_string()).or_default() +=
                            generation.tokens.total();
                    }
                } else {
                    untimed += 1;
                }
            }
            add(&mut view.monthly_summary.tokens, &monthly);
            let short_id: String = id.chars().take(8).collect();
            let title = titles
                .get(&id)
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| format!("会话 {short_id}"));
            view.sessions.push(SessionSummary {
                session_id: id,
                title,
                project_path: project,
                last_active_at: latest,
                primary_model: models
                    .into_iter()
                    .max_by_key(|(_, tokens)| *tokens)
                    .map(|(model, _)| model),
                unpriced_tokens: total.total(),
                monthly_unpriced_tokens: monthly.total(),
                tokens: total,
                monthly_tokens: monthly,
                equivalent_cost_usd: None,
                monthly_equivalent_cost_usd: None,
                priced_tokens: 0,
                monthly_priced_tokens: 0,
                child_session_count: 0,
            });
        }
    }
    if view.diagnostics.scanned_files == 0 && unreadable == 0 {
        return None;
    }
    view.monthly_summary.unpriced_tokens = view.monthly_summary.tokens.total();
    view.diagnostics.last_imported_at = Some(now.timestamp());
    if unreadable > 0 || untimed > 0 {
        view.diagnostics.last_error = Some(format!(
            "{unreadable} 个会话库暂无法读取，{untimed} 条用量记录缺少时间，仅计入会话总量"
        ));
    }
    view.sessions
        .sort_by_key(|session| std::cmp::Reverse(session.last_active_at));
    let lifetime_tokens = view
        .sessions
        .iter()
        .map(|session| session.tokens.total())
        .sum();
    let usage = AccountUsageView {
        lifetime_tokens: Some(lifetime_tokens),
        peak_daily_tokens: daily.values().copied().max(),
        daily_usage_buckets: daily
            .into_iter()
            .map(|(start_date, tokens)| DailyUsageBucket { start_date, tokens })
            .collect(),
    };
    Some(LocalUsage {
        usage,
        sessions: view,
    })
}
