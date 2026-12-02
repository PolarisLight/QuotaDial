use serde_json::{json, Value};
use std::collections::BTreeMap;

pub fn parse_desktop_rows(rows: &[&str], observed_at: i64) -> Option<Value> {
    let mut groups: Vec<(&str, Vec<Value>)> = Vec::new();
    for row in rows.iter().map(|row| row.trim()) {
        if matches!(row, "Gemini Models" | "Claude and GPT models") {
            if groups.last().map_or(true, |(name, _)| *name != row) {
                groups.push((row, Vec::new()));
            }
            continue;
        }
        let Some((_, quotas)) = groups.last_mut() else {
            continue;
        };
        let (id, reading) = if let Some(value) = row.strip_prefix("Weekly Limit Remaining") {
            ("seven_day", value)
        } else if let Some(value) = row.strip_prefix("Five Hour Limit Remaining") {
            ("five_hour", value)
        } else {
            continue;
        };
        let Some(remaining) = reading
            .split_whitespace()
            .last()
            .and_then(|part| part.strip_suffix('%'))
            .and_then(|part| part.parse::<f64>().ok())
            .filter(|part| (0.0..=100.0).contains(part))
        else {
            continue;
        };
        if quotas.iter().any(|quota| quota["id"] == id) {
            continue;
        }
        let remaining_seconds = reading
            .split_once("fully refresh in ")
            .map_or(0, |(_, tail)| {
                tail.split_once('.')
                    .map_or(tail, |(span, _)| span)
                    .split(',')
                    .filter_map(|part| {
                        let (count, unit) = part.trim().split_once(' ')?;
                        let count = count
                            .parse::<i64>()
                            .ok()
                            .filter(|value| (1..=60).contains(value))?;
                        let multiplier = match unit.trim_end_matches('s') {
                            "day" => 86400,
                            "hour" => 3600,
                            "minute" => 60,
                            _ => return None,
                        };
                        Some(count * multiplier)
                    })
                    .sum::<i64>()
            });
        let resets_at = if remaining_seconds > 0 {
            observed_at / 1000 + remaining_seconds
        } else {
            0
        };
        quotas.push(json!({"id":id,"remaining":remaining,"resetsAt":resets_at,"resetApproximate":resets_at > 0}));
    }
    groups.retain(|(_, quotas)| !quotas.is_empty());
    (!groups.is_empty()).then(|| json!({
        "observedAt": observed_at, "source":"desktop",
        "groups": groups.into_iter().map(|(name, quotas)| json!({"name":name,"quotas":quotas})).collect::<Vec<_>>()
    }))
}

pub fn parse_usage(output: &str, observed_at: i64) -> Option<Value> {
    let mut groups = BTreeMap::<String, Vec<Value>>::new();
    for line in output.lines() {
        let fields: Vec<_> = line.split('\t').map(str::trim).collect();
        let [group, window, percent, reset] = fields.as_slice() else {
            continue;
        };
        let id = match *window {
            "Weekly Limit Remaining" => "seven_day",
            "Five Hour Limit Remaining" => "five_hour",
            _ => continue,
        };
        if group.is_empty() || group.len() > 120 {
            continue;
        }
        let Some(remaining) = percent
            .strip_suffix('%')
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| (0.0..=100.0).contains(value))
        else {
            continue;
        };
        let Ok(reset) = chrono::DateTime::parse_from_rfc3339(reset) else {
            continue;
        };
        groups.entry((*group).into()).or_default().push(
            json!({ "id": id, "remaining": remaining, "resetsAt": reset.timestamp().max(0) }),
        );
    }
    if groups.is_empty() {
        return None;
    }
    Some(json!({
        "observedAt": observed_at, "source": "cli",
        "groups": groups.into_iter().map(|(name, quotas)| json!({"name":name,"quotas":quotas})).collect::<Vec<_>>()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_rows_keep_model_families_and_only_real_measurements() {
        let snapshot = parse_desktop_rows(&[
            "Gemini Models",
            "Weekly Limit Remaining You have used some of your weekly limit, it will fully refresh in 6 days, 11 hours. 89%",
            "Five Hour Limit Remaining 100%",
            "Claude and GPT models",
            "Weekly Limit Remaining You have used some of your weekly limit, it will fully refresh in 2 days, 17 hours. 13%",
            "Five Hour Limit Remaining N/A",
        ], 1_800_000_000_000).unwrap();
        assert_eq!(snapshot["source"], "desktop");
        assert_eq!(snapshot["groups"][0]["quotas"][0]["remaining"], 89.0);
        assert_eq!(
            snapshot["groups"][0]["quotas"][0]["resetsAt"],
            1_800_558_000
        );
        assert_eq!(snapshot["groups"][0]["quotas"][1]["resetsAt"], 0);
        assert_eq!(snapshot["groups"][1]["quotas"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["groups"][1]["quotas"][0]["remaining"], 13.0);
        assert!(parse_desktop_rows(&["Model Quota", "Weekly Limit Remaining 90%"], 0).is_none());
    }

    #[test]
    fn parses_tsv_and_does_not_invent_percentages() {
        let value = parse_usage("Gemini Models\tWeekly Limit Remaining\t89%\t2026-12-08T08:05:53Z\nGemini Models\tFive Hour Limit Remaining\tN/A\t1970-01-01T00:00:00Z", 123).unwrap();
        assert_eq!(value["groups"][0]["quotas"].as_array().unwrap().len(), 1);
        assert_eq!(value["groups"][0]["quotas"][0]["remaining"], 89.0);
    }
}
