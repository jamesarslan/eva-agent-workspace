//! Read a factory's last saved run records without probing or starting a worker.

use std::{collections::HashSet, io, process::ExitCode};

use chrono::Utc;
use eva_factory::{validate_factory_name, FactoryLevel, FactoryStore, RunStatus, AUTONOMOUS_MARK};
use serde_json::json;

use crate::{emit_error, out_line, print_json};

pub(super) const INCONSISTENT: &str =
    "The saved run records are inconsistent. Check the original worker before retrying.";

// RunLedger::start_run uses UTC milliseconds and a one-based sequence number.
// Validate saved IDs too, especially before putting one in a copyable command.
pub(super) fn valid_id(id: &str) -> bool {
    let Some((millis, sequence)) = id.strip_prefix("run-").and_then(|s| s.split_once('-')) else {
        return false;
    };
    let positive = |s: &str| !s.starts_with(['0', '+']) && s.parse::<i64>().is_ok_and(|n| n > 0);
    (millis == "0" || positive(millis)) && positive(sequence)
}

pub(super) fn inspect(
    store: &FactoryStore,
    name: &str,
    id: Option<&str>,
    json: bool,
) -> io::Result<ExitCode> {
    if validate_factory_name(name).is_err() {
        return emit_error("Use the name of a saved local factory.", json, 2);
    }
    if id.is_some_and(|s| !valid_id(s)) {
        return emit_error("Use a factory run ID like run-1700000000000-1.", json, 2);
    }

    let recipe = match store.load(name) {
        Ok((recipe, _)) if recipe.name == name => recipe,
        _ => return emit_error("Could not read the saved local factory.", json, 1),
    };
    let ledger = match store.load_runs(name) {
        Ok(ledger) if ledger.runs.is_empty() => {
            return emit_error(
                "No saved run records. Check any previous worker before retrying.",
                json,
                1,
            );
        }
        Ok(ledger) => ledger,
        Err(_) => return emit_error("Could not read the saved run records.", json, 1),
    };
    let now = Utc::now();
    let mut ids = HashSet::new();
    let mut rows = Vec::new();
    for run in &ledger.runs {
        let active = run.status == RunStatus::Running;
        if !valid_id(&run.id) || !ids.insert(&run.id) || active != run.finished_at.is_none() {
            return emit_error(INCONSISTENT, json, 1);
        }
        if id.map_or(active, |wanted| wanted == run.id) {
            rows.push(run);
        }
    }
    if id.is_some() && rows.is_empty() {
        return emit_error(
            "No matching run in this factory. Check the factory name and run ID.",
            json,
            1,
        );
    }

    let marker = (recipe.level == FactoryLevel::Autonomous).then_some(AUTONOMOUS_MARK);
    let active = ledger.active_count();
    let today = ledger.runs_today(now);
    let limits = recipe.limits;
    let guidance = "Saved records cannot confirm whether a worker is still running. Check the original worker and its output before retrying.";
    if json {
        // Never serialize the raw ledger. It contains tasks and profile names.
        let records: Vec<_> = rows
            .iter()
            .map(|run| {
                json!({
                    "id": run.id, "status": run.status, "started_at": run.started_at,
                    "finished_at": run.finished_at,
                })
            })
            .collect();
        return print_json(&json!({
            "factory": name, "autonomous_mark": marker, "as_of": now,
            "active_count": active, "runs_at_once": limits.runs_at_once,
            "started_today_utc": today, "runs_per_day": limits.runs_per_day,
            "runs": records, "guidance": guidance,
        }));
    }

    let count =
        |n: usize, max: Option<u32>| max.map_or_else(|| n.to_string(), |m| format!("{n}/{m}"));
    out_line(&format!(
        "Factory {name}{} · {} marked active · {} starts today (UTC)",
        marker.map_or(String::new(), |m| format!(" {m}")),
        count(active, limits.runs_at_once),
        count(today, limits.runs_per_day),
    ))?;
    for run in rows {
        let status = match run.status {
            RunStatus::Running => "marked active",
            RunStatus::Finished => "finished",
            RunStatus::Failed => "failed",
        };
        let end = run
            .finished_at
            .map_or(String::new(), |at| format!(" · ended {at}"));
        out_line(&format!(
            "{} · {status} · started {}{end}",
            run.id, run.started_at
        ))?;
    }
    out_line(guidance)?;
    Ok(ExitCode::SUCCESS)
}
