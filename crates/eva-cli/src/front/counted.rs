//! The tokens and cost/worth of chats in folders, added to the daily counts so `/usage`,
//! `eva usage` and the Usage page leave none out.

use chrono::Days;
#[cfg(feature = "full")]
use eva_turns::gauges::Tokens;
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Stands where Eva writes the name of an agent. No agent can be called this.
#[cfg(feature = "full")]
const FOLDERS: &str = "(folder)";

const LEDGER_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS usage_ledger (
    day TEXT NOT NULL,
    account TEXT NOT NULL,
    model TEXT NOT NULL,
    kind TEXT NOT NULL,
    answers INTEGER NOT NULL DEFAULT 0,
    read_tokens INTEGER NOT NULL DEFAULT 0,
    reused_tokens INTEGER NOT NULL DEFAULT 0,
    written_tokens INTEGER NOT NULL DEFAULT 0,
    dollars REAL,
    unknown_price INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(day,account,model,kind)
) WITHOUT ROWID;";

/// Aggregated usage row for one `(account, model, kind)` over a date range.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct LedgerRow {
    pub(crate) account: String,
    pub(crate) model: String,
    /// `"free"`, `"plan"`, or `"paid"`.
    pub(crate) kind: String,
    pub(crate) answers: u64,
    pub(crate) read: u64,
    pub(crate) reused: u64,
    pub(crate) written: u64,
    /// Dollars paid (`paid`) or public-list worth (`plan`). `None` when price is not known.
    pub(crate) dollars: Option<f64>,
    pub(crate) unknown_price: bool,
}

/// Aggregated usage total for one `(account, kind)` over a date range.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct AccountLedgerTotal {
    pub(crate) account: String,
    pub(crate) kind: String,
    pub(crate) answers: u64,
    pub(crate) read: u64,
    pub(crate) reused: u64,
    pub(crate) written: u64,
    pub(crate) dollars: Option<f64>,
    pub(crate) unknown_price: bool,
}

/// Add what `model` used today to `eva.db` if it already exists. Never creates `eva.db`.
#[cfg(feature = "full")]
pub(crate) fn add(data: &Path, model: &str, used: &Tokens) {
    let _ = write(&data.join("eva.db"), model, used);
}

#[cfg(feature = "full")]
fn write(database: &Path, model: &str, used: &Tokens) -> rusqlite::Result<()> {
    let con = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    con.busy_timeout(Duration::from_millis(100))?;
    // The days of Eva are those of UTC.
    let day = chrono::Utc::now().date_naive().to_string();
    con.execute(
        "INSERT INTO agent_usage(day,agent,skill,replies,measured,incoming,outgoing) VALUES (?1,?2,'',?3,?3,?4,?5)
         ON CONFLICT(day,agent,skill) DO UPDATE SET replies=replies+excluded.replies,
            measured=measured+excluded.measured,incoming=incoming+excluded.incoming,outgoing=outgoing+excluded.outgoing",
        params![day, FOLDERS, used.requests, used.read + used.reused, used.written],
    )?;
    con.execute(
        "INSERT INTO usage_models(day,agent,model,answers) VALUES (?1,?2,?3,1)
         ON CONFLICT(day,agent,model) DO UPDATE SET answers=answers+1",
        params![day, FOLDERS, model],
    )?;
    Ok(())
}

/// Choose the database that holds `usage_ledger`: `eva.db` when it already exists, otherwise a
/// dedicated `usage.db` so standalone mode (`--no-default-features`) keeps daily history without
/// ever creating an uninitialized `eva.db`.
fn ledger_db_path(data: &Path) -> PathBuf {
    let eva_db = data.join("eva.db");
    if eva_db.is_file() { eva_db } else { data.join("usage.db") }
}

/// Record one per-model / per-account / per-kind turn delta (`kind` is `"free"`, `"plan"`, or `"paid"`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_ledger(
    data: &Path,
    account: &str,
    model: &str,
    kind: &str,
    read_tokens: u64,
    reused_tokens: u64,
    written_tokens: u64,
    dollars: Option<f64>,
) {
    if model.is_empty() || (read_tokens == 0 && reused_tokens == 0 && written_tokens == 0 && dollars.is_none()) {
        return;
    }
    let _ = write_ledger(&ledger_db_path(data), account, model, kind, read_tokens, reused_tokens, written_tokens, dollars);
}

#[allow(clippy::too_many_arguments)]
fn write_ledger(
    database: &Path,
    account: &str,
    model: &str,
    kind: &str,
    read_tokens: u64,
    reused_tokens: u64,
    written_tokens: u64,
    dollars: Option<f64>,
) -> rusqlite::Result<()> {
    if let Some(parent) = database.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let con = Connection::open(database)?;
    con.busy_timeout(Duration::from_millis(100))?;
    con.execute_batch(LEDGER_SCHEMA)?;
    let today = chrono::Utc::now().date_naive();
    let _ = con.execute("DELETE FROM usage_ledger WHERE day<?1", [(today - Days::new(89)).to_string()]);
    let unknown = i64::from(kind != "free" && dollars.is_none());
    let amt = dollars.filter(|v| v.is_finite());
    con.execute(
        "INSERT INTO usage_ledger(day,account,model,kind,answers,read_tokens,reused_tokens,written_tokens,dollars,unknown_price)
         VALUES (?1,?2,?3,?4,1,?5,?6,?7,?8,?9)
         ON CONFLICT(day,account,model,kind) DO UPDATE SET
            answers = answers + 1,
            read_tokens = read_tokens + excluded.read_tokens,
            reused_tokens = reused_tokens + excluded.reused_tokens,
            written_tokens = written_tokens + excluded.written_tokens,
            unknown_price = CASE WHEN usage_ledger.unknown_price != 0 OR excluded.unknown_price != 0 THEN 1 ELSE 0 END,
            dollars = CASE
                WHEN usage_ledger.unknown_price != 0 OR excluded.unknown_price != 0 THEN NULL
                ELSE COALESCE(usage_ledger.dollars, 0.0) + COALESCE(excluded.dollars, 0.0)
            END",
        params![today.to_string(), account, model, kind, read_tokens, reused_tokens, written_tokens, amt, unknown],
    )?;
    Ok(())
}

/// Read `usage_ledger` rows for the last `days` UTC days (merging `eva.db` and `usage.db` if both exist).
pub(crate) fn query_ledger(data: &Path, days: u64) -> (Vec<LedgerRow>, Vec<AccountLedgerTotal>) {
    let today = chrono::Utc::now().date_naive();
    let first = today - Days::new(days.saturating_sub(1));
    let (start, end) = (first.to_string(), (today + Days::new(1)).to_string());
    let mut by_model = std::collections::BTreeMap::<(String, String, String), LedgerRow>::new();
    for path in [data.join("eva.db"), data.join("usage.db")] {
        if !path.is_file() {
            continue;
        }
        let Ok(con) = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX) else {
            continue;
        };
        let _ = con.busy_timeout(Duration::from_millis(100));
        let Ok(mut stmt) = con.prepare(
            "SELECT account, model, kind, SUM(answers), SUM(read_tokens), SUM(reused_tokens), SUM(written_tokens),
                    SUM(COALESCE(dollars, 0.0)), MAX(unknown_price)
             FROM usage_ledger WHERE day>=?1 AND day<?2
             GROUP BY account, model, kind",
        ) else {
            continue;
        };
        let Ok(rows) = stmt.query_map(params![start, end], |r| {
            let unknown: i64 = r.get(8)?;
            let kind: String = r.get(2)?;
            let dollars = if unknown != 0 && kind != "free" { None } else { Some(r.get(7)?) };
            Ok(LedgerRow {
                account: r.get(0)?,
                model: r.get(1)?,
                kind,
                answers: r.get(3)?,
                read: r.get(4)?,
                reused: r.get(5)?,
                written: r.get(6)?,
                dollars,
                unknown_price: unknown != 0,
            })
        }) else {
            continue;
        };
        for row in rows.flatten() {
            let key = (row.account.clone(), row.model.clone(), row.kind.clone());
            by_model
                .entry(key)
                .and_modify(|acc| {
                    acc.answers += row.answers;
                    acc.read += row.read;
                    acc.reused += row.reused;
                    acc.written += row.written;
                    if acc.unknown_price || row.unknown_price {
                        acc.unknown_price = true;
                        acc.dollars = None;
                    } else if let (Some(a), Some(b)) = (acc.dollars, row.dollars) {
                        acc.dollars = Some(a + b);
                    }
                })
                .or_insert(row);
        }
    }
    let mut model_rows: Vec<LedgerRow> = by_model.into_values().collect();
    model_rows.sort_by(|a, b| {
        let ta = a.read + a.reused + a.written;
        let tb = b.read + b.reused + b.written;
        tb.cmp(&ta).then_with(|| a.model.cmp(&b.model))
    });
    let mut by_account = std::collections::BTreeMap::<(String, String), AccountLedgerTotal>::new();
    for row in &model_rows {
        let key = (row.account.clone(), row.kind.clone());
        by_account
            .entry(key)
            .and_modify(|acc| {
                acc.answers += row.answers;
                acc.read += row.read;
                acc.reused += row.reused;
                acc.written += row.written;
                if acc.unknown_price || row.unknown_price {
                    acc.unknown_price = true;
                    acc.dollars = None;
                } else if let (Some(a), Some(b)) = (acc.dollars, row.dollars) {
                    acc.dollars = Some(a + b);
                }
            })
            .or_insert_with(|| AccountLedgerTotal {
                account: row.account.clone(),
                kind: row.kind.clone(),
                answers: row.answers,
                read: row.read,
                reused: row.reused,
                written: row.written,
                dollars: row.dollars,
                unknown_price: row.unknown_price,
            });
    }
    (model_rows, by_account.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "full")]
    #[test]
    fn a_chat_in_a_folder_counts_for_the_day_and_makes_no_database() {
        let data = tempfile::tempdir().unwrap();
        let used = Tokens { read: 900, reused: 100, written: 40, requests: 2 };
        add(data.path(), "demo-model", &used);
        assert!(!data.path().join("eva.db").exists());
        let con = Connection::open(data.path().join("eva.db")).unwrap();
        // As `crates/eva-daemon/src/agent_usage.rs` makes them.
        con.execute_batch(
            "CREATE TABLE agent_usage (day TEXT NOT NULL, agent TEXT NOT NULL, skill TEXT NOT NULL,
                replies INTEGER NOT NULL, measured INTEGER NOT NULL, incoming INTEGER NOT NULL, outgoing INTEGER NOT NULL,
                PRIMARY KEY(day,agent,skill)) WITHOUT ROWID;
             CREATE TABLE usage_models (day TEXT NOT NULL, agent TEXT NOT NULL, model TEXT NOT NULL, answers INTEGER NOT NULL,
                PRIMARY KEY(day,agent,model)) WITHOUT ROWID;",
        )
        .unwrap();
        add(data.path(), "demo-model", &used);
        add(data.path(), "demo-model", &used);
        let row = |sql: &str| con.query_row(sql, [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?, row.get::<_, u64>(2)?))).unwrap();
        assert_eq!(row("SELECT agent, incoming, outgoing FROM agent_usage"), ("(folder)".into(), 2_000, 80));
        assert_eq!(row("SELECT model, answers, 0 FROM usage_models"), ("demo-model".into(), 2, 0));
    }

    #[test]
    fn ledger_keeps_free_plan_and_paid_apart_and_marks_unknown_price() {
        let data = tempfile::tempdir().unwrap();
        record_ledger(data.path(), "Codex", "gpt-5.4", "plan", 10_000, 40_000, 2_000, Some(0.065));
        record_ledger(data.path(), "OpenRouter", "claude-sonnet-4-6", "paid", 5_000, 0, 1_000, Some(0.030));
        record_ledger(data.path(), "This computer", "demo-32b", "free", 8_000, 0, 500, Some(0.0));
        record_ledger(data.path(), "Custom", "mystery-model", "paid", 2_000, 0, 300, None);
        let (models, accounts) = query_ledger(data.path(), 7);
        assert_eq!(models.len(), 4);
        assert_eq!(accounts.len(), 4);
        let codex = accounts.iter().find(|a| a.account == "Codex").unwrap();
        assert_eq!(codex.kind, "plan");
        assert!((codex.dollars.unwrap() - 0.065).abs() < 1e-9);
        let mystery = accounts.iter().find(|a| a.account == "Custom").unwrap();
        assert!(mystery.unknown_price);
        assert_eq!(mystery.dollars, None);
    }
}
