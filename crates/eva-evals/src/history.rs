//! History view over a folder of saved evaluation reports.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::runner::{format_system_time_utc, EvalReport, WindowSweepReport};

/// One row in a history listing, representing a single saved [`EvalReport`]
/// (or one window slice inside a [`WindowSweepReport`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub file: String,
    pub created_at: String,
    pub model: String,
    pub level: String,
    pub window_tokens: usize,
    pub repeats: usize,
    pub mean_passed: f64,
    pub total: usize,
    pub used_every_step: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_in_per_passed: Option<f64>,
}

/// History entries grouped under a single difficulty level heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryLevelGroup {
    pub level: String,
    pub entries: Vec<HistoryEntry>,
}

/// A file in the folder that could not be parsed as an evaluation report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub file: String,
    pub reason: String,
}

/// Complete history summary for a folder of saved reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryReport {
    pub groups: Vec<HistoryLevelGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedFile>,
}

/// Read every evaluation report in `dir`, grouping by level and sorting oldest first.
///
/// Files that are not valid evaluation reports are recorded in [`HistoryReport::skipped`].
pub fn load_history_from_dir(dir: &Path) -> Result<HistoryReport, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read folder '{}': {e}", dir.display()))?;

    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|e| format!("cannot read entry in '{}': {e}", dir.display()))?;
        let path = entry.path();
        if path.is_file() {
            paths.push(path);
        }
    }
    paths.sort();

    let mut by_level: BTreeMap<String, Vec<HistoryEntry>> = BTreeMap::new();
    let mut skipped: Vec<SkippedFile> = Vec::new();

    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<unknown>")
            .to_string();

        let fallback_timestamp = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map(format_system_time_utc)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        let raw = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => {
                skipped.push(SkippedFile {
                    file: file_name,
                    reason: "not a report".to_string(),
                });
                continue;
            }
        };

        if let Ok(report) = serde_json::from_str::<EvalReport>(&raw) {
            let entry = entry_from_report(&file_name, &fallback_timestamp, &report);
            by_level
                .entry(entry.level.clone())
                .or_default()
                .push(entry);
        } else if let Ok(sweep) = serde_json::from_str::<WindowSweepReport>(&raw) {
            if sweep.windows.is_empty() {
                skipped.push(SkippedFile {
                    file: file_name,
                    reason: "not a report".to_string(),
                });
                continue;
            }
            for win in &sweep.windows {
                let mut entry = entry_from_report(&file_name, &fallback_timestamp, win);
                if win.level.is_none() {
                    entry.level = sweep.level_label().to_string();
                }
                by_level
                    .entry(entry.level.clone())
                    .or_default()
                    .push(entry);
            }
        } else {
            skipped.push(SkippedFile {
                file: file_name,
                reason: "not a report".to_string(),
            });
        }
    }

    let mut level_names: Vec<String> = by_level.keys().cloned().collect();
    level_names.sort_by(|a, b| level_sort_key(a).cmp(&level_sort_key(b)).then_with(|| a.cmp(b)));

    let mut groups = Vec::with_capacity(level_names.len());
    for level in level_names {
        let mut group_entries = by_level.remove(&level).unwrap_or_default();
        group_entries.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.window_tokens.cmp(&b.window_tokens))
        });
        groups.push(HistoryLevelGroup {
            level,
            entries: group_entries,
        });
    }

    Ok(HistoryReport { groups, skipped })
}

fn entry_from_report(file_name: &str, fallback_timestamp: &str, report: &EvalReport) -> HistoryEntry {
    let created_at = report
        .created_at
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_timestamp)
        .to_string();
    let repeats = report.repeats.unwrap_or(1).max(1);
    let mean_passed = report.mean_passed.unwrap_or(report.passed as f64);

    HistoryEntry {
        file: file_name.to_string(),
        created_at,
        model: report.model.clone(),
        level: report.level_label().to_string(),
        window_tokens: report.window_tokens,
        repeats,
        mean_passed,
        total: report.total,
        used_every_step: report.used_every_step,
        steps_per_passed: report.steps_per_passed(),
        tokens_in_per_passed: report.tokens_in_per_passed(),
    }
}

fn level_sort_key(level: &str) -> u8 {
    match level {
        "basic" => 0,
        "hard" => 1,
        "all" => 2,
        _ => 3,
    }
}

/// Format a [`HistoryReport`] in plain words, grouped by level and oldest first.
pub fn format_history_plain(history: &HistoryReport) -> String {
    let mut out = String::new();

    if history.groups.is_empty() {
        let _ = writeln!(out, "No evaluation reports found.");
    } else {
        for (idx, group) in history.groups.iter().enumerate() {
            if idx > 0 {
                let _ = writeln!(out);
            }
            let _ = writeln!(out, "Level: {}", group.level);
            for entry in &group.entries {
                let steps = match entry.steps_per_passed {
                    Some(v) => format!("{v:.2} steps/passed"),
                    None => "n/a steps/passed".to_string(),
                };
                let tokens = match entry.tokens_in_per_passed {
                    Some(v) => format!("{v:.1} tokens in/passed"),
                    None => "n/a tokens in/passed".to_string(),
                };
                let _ = writeln!(
                    out,
                    "  {} | {} | {} | {} tok | x{} | {:.1}/{} passed | {} used every step | {} | {}",
                    entry.created_at,
                    entry.model,
                    entry.level,
                    entry.window_tokens,
                    entry.repeats,
                    entry.mean_passed,
                    entry.total,
                    entry.used_every_step,
                    steps,
                    tokens
                );
            }
        }
    }

    if !history.skipped.is_empty() {
        if !history.groups.is_empty() {
            let _ = writeln!(out);
        }
        for item in &history.skipped {
            let _ = writeln!(out, "Skipped {}: {}", item.file, item.reason);
        }
    }

    out
}

/// Serialize a [`HistoryReport`] as pretty-printed JSON.
pub fn format_history_json(history: &HistoryReport) -> Result<String, String> {
    serde_json::to_string_pretty(history)
        .map_err(|e| format!("failed to format history JSON: {e}"))
}
