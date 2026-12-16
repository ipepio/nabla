use super::LocalUsageRow;
use super::cache;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Local JSONL usage aggregator
// ---------------------------------------------------------------------------

fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some(".trash") {
                continue;
            }
            collect_jsonl_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(path);
        }
    }
}

/// Aggregates local token & USD usage from all JSONL session files under `dirs`.
pub fn aggregate_local_usage(dirs: &[PathBuf], now: u64) -> Vec<LocalUsageRow> {
    let mut files = Vec::new();
    for dir in dirs {
        collect_jsonl_files(dir, &mut files);
    }

    let cutoff_day = now.saturating_sub(86_400);
    let cutoff_week = now.saturating_sub(7 * 86_400);
    let cutoff_month = now.saturating_sub(30 * 86_400);

    let mut by_key: HashMap<(String, String), LocalUsageRow> = HashMap::new();

    cache::visit(files, cutoff_month, |s, ts| {
        if ts < cutoff_month {
            return;
        }
        let row = by_key
            .entry((s.provider.clone(), s.model.clone()))
            .or_insert_with(|| LocalUsageRow {
                provider: s.provider.clone(),
                model: s.model.clone(),
                today_tokens: 0,
                week_tokens: 0,
                month_tokens: 0,
                today_cost: 0.0,
                week_cost: 0.0,
                month_cost: 0.0,
                turns: 0,
            });
        row.turns += 1;
        row.month_tokens = row.month_tokens.saturating_add(s.tokens);
        row.month_cost += s.cost;
        if ts >= cutoff_week {
            row.week_tokens = row.week_tokens.saturating_add(s.tokens);
            row.week_cost += s.cost;
        }
        if ts >= cutoff_day {
            row.today_tokens = row.today_tokens.saturating_add(s.tokens);
            row.today_cost += s.cost;
        }
    });

    let mut rows: Vec<LocalUsageRow> = by_key.into_values().collect();
    rows.sort_by(|a, b| {
        b.week_tokens
            .cmp(&a.week_tokens)
            .then_with(|| b.month_tokens.cmp(&a.month_tokens))
    });
    rows
}
