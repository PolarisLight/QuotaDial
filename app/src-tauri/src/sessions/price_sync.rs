use super::{pricing::PublishedPrice, service::SessionService};
use crate::storage::repository::AccountRepository;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

const SOURCE: &str = "https://developers.openai.com/api/docs/pricing.md";
const DAY: i64 = 86_400;

fn parse_standard(markdown: &str) -> Result<Vec<PublishedPrice>, &'static str> {
    let (_, section) = markdown
        .split_once("### Standard pricing data")
        .ok_or("missing standard pricing table")?;
    let mut columns = None;
    let mut prices = Vec::new();
    for line in section.lines() {
        if line.starts_with('#') {
            break;
        }
        let Some(row) = line.trim().strip_prefix('|') else {
            continue;
        };
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        if cells.first() == Some(&"Model") {
            let position = |short, default| {
                cells
                    .iter()
                    .position(|&cell| cell == short)
                    .or_else(|| cells.iter().position(|&cell| cell == default))
            };
            columns = position("Short context input", "Input")
                .zip(position("Short context cached input", "Cached input"))
                .zip(position("Short context output", "Output"));
            continue;
        }
        let Some(((input, cached), output)) = columns else {
            continue;
        };
        let model = cells[0].trim_end_matches(" (<272K context length)");
        if !model.starts_with("gpt-")
            || !model
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            continue;
        }
        let dollars = |index: usize| {
            cells
                .get(index)?
                .strip_prefix('$')?
                .replace(',', "")
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && (0.0..=10_000.0).contains(value))
        };
        let (Some(input), Some(cached), Some(output)) =
            (dollars(input), dollars(cached), dollars(output))
        else {
            continue;
        };
        if cached > input {
            continue;
        }
        if prices
            .iter()
            .any(|price: &PublishedPrice| price.model == model)
        {
            return Err("ambiguous standard price");
        }
        prices.push(PublishedPrice {
            model: model.into(),
            effective_from: 0,
            input,
            cached,
            output,
        });
    }
    if prices.is_empty() {
        return Err("no usable standard prices");
    }
    Ok(prices)
}

async fn fetch() -> Result<Vec<PublishedPrice>, String> {
    #[cfg(windows)]
    let executable =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?)
            .join("System32")
            .join("curl.exe");
    #[cfg(not(windows))]
    let executable = std::path::PathBuf::from("/usr/bin/curl");
    let mut command = tokio::process::Command::new(executable);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = command
        .kill_on_drop(true)
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--max-time",
            "20",
            "--max-filesize",
            "2097152",
            SOURCE,
        ])
        .output()
        .await
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!("pricing download failed: {}", output.status));
    }
    let markdown = std::str::from_utf8(&output.stdout).map_err(|err| err.to_string())?;
    parse_standard(markdown).map_err(str::to_owned)
}

pub async fn run(
    repository: Arc<AccountRepository>,
    sessions: Arc<SessionService>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        if *shutdown.borrow() {
            break;
        }
        let now = chrono::Utc::now().timestamp();
        let delay = match repository.last_price_check() {
            Ok(Some(last)) if last <= now && now - last < DAY => last + DAY - now,
            _ => {
                let result = fetch().await.and_then(|prices| {
                    repository
                        .save_published_prices(chrono::Utc::now().timestamp(), &prices)
                        .map_err(|err| err.to_string())
                });
                match result {
                    Ok(changed) => {
                        if changed {
                            if let Err(error) = sessions.rescan().await {
                                log::warn!("Unable to recalculate session costs: {error}");
                            }
                        }
                        DAY
                    }
                    Err(error) => {
                        log::warn!("OpenAI pricing refresh failed: {error}");
                        3600
                    }
                }
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(delay as u64)) => {},
            _ = shutdown.changed() => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_standard_short_context_and_never_batch() {
        let markdown = "### Standard pricing data\n| Model | Short context input | Short context output | Short context cached input | Long context input |\n| gpt-6.2-sol | $2 | $10 | $0.10 | $4 |\n| Model | Input | Output | Cached input |\n| gpt-5.2 | $1.75 | $14 | $0.175 |\n### Batch pricing data\n| gpt-6.2-sol | $1 | $5 | $0.05 |";
        let prices = parse_standard(markdown).unwrap();
        assert_eq!(prices.len(), 2);
        assert_eq!(
            (prices[0].input, prices[0].cached, prices[0].output),
            (2.0, 0.1, 10.0)
        );
        assert!(parse_standard("<html>error</html>").is_err());
    }
}
