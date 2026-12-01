use serde_json::{json, Value};
use std::collections::BTreeMap;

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
    fn parses_tsv_and_does_not_invent_percentages() {
        let value = parse_usage("Gemini Models\tWeekly Limit Remaining\t89%\t2026-12-08T08:05:53Z\nGemini Models\tFive Hour Limit Remaining\tN/A\t1970-01-01T00:00:00Z", 123).unwrap();
        assert_eq!(value["groups"][0]["quotas"].as_array().unwrap().len(), 1);
        assert_eq!(value["groups"][0]["quotas"][0]["remaining"], 89.0);
    }
}
