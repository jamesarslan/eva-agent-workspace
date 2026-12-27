//! `eva doctor --fix` and `--dry-run`: the repairs of `eva-doctor`, run on this data folder.
use std::io;
use std::path::Path;

#[cfg(feature = "full")]
use eva_doctor::settings::ask_eva_d;
use eva_doctor::{repair, DiskFiles, Outcome, RealEnv, Repair, Row, Status, HIDDEN_BROWSER};
use eva_plugins::headless;

use crate::Style;

#[cfg(feature = "full")]
/// This computer, with the data folder and settings reader of the `eva-d` beside this program.
pub(crate) fn host(data_dir: &Path) -> RealEnv {
    RealEnv::new().at(data_dir.to_path_buf()).with_settings_reader(ask_eva_d)
}

#[cfg(not(feature = "full"))]
/// This computer, with the data folder of this Eva install.
pub(crate) fn host(data_dir: &Path) -> RealEnv {
    RealEnv::new().at(data_dir.to_path_buf())
}

/// Refuse to change an `eva.toml` that Eva cannot use. A setting written into an emptied file
/// would make it look complete again, and Eva would forget the settings that still work.
pub(crate) fn refuse_unusable_settings(config_path: &Path) -> Result<(), String> {
    let data_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let row = eva_doctor::checks::check_settings_file(&host(data_dir));
    if row.status != Status::Fail {
        return Ok(());
    }
    Err(format!("{} Nothing was changed. {}", row.detail, row.fix))
}

/// The small browser of the agents on a Mac. This command does not know whether an agent uses one,
/// so a missing one is only a problem when the person asks for this check.
pub(crate) fn small_browser(setup: &headless::Setup, asked: bool) -> Option<Row> {
    let (well, detail, fix) = setup.health()?;
    let status = match well {
        true => Status::Ok,
        false if asked || setup.damaged => Status::Warn,
        false => Status::Skip,
    };
    let fix = if well { fix } else { format!("{fix} Run: eva doctor {} --fix", headless::ROW) };
    Some(Row::new(headless::ROW, headless::TITLE, status, detail, fix))
}

fn get_small_browser(row: &Row, dry_run: bool, get: impl FnOnce() -> Result<Option<Row>, String>) -> Repair {
    let change = "Get Eva's small browser from Google into Eva's data folder.".to_string();
    let result = |outcome, reason: &str| Repair::new(row, outcome, reason);
    if dry_run {
        return Repair { changes: vec![change], ..result(Outcome::Planned, "Nothing was changed. This is what a repair would do.") };
    }
    match get() {
        Ok(after) => Repair { changes: vec![change], after, ..result(Outcome::Repaired, "The check is fine now.") },
        Err(problem) => result(Outcome::Failed, &problem),
    }
}

/// Try the repair of every row that is not OK, in the order of the checks. A download and the end
/// of a running program wait until the person names their check in `asked`. An agent that Eva
/// started never does them.
pub(crate) fn repair_rows(data_dir: &Path, rows: &[Row], asked: &[String], dry_run: bool, by_eva: bool) -> Vec<Repair> {
    let env = host(data_dir);
    let one = |row: &Row| {
        if !dry_run && [HIDDEN_BROWSER, headless::ROW].contains(&row.id.as_str()) {
            if by_eva {
                return Repair::new(row, Outcome::Skipped, format!("Only the person does this, under Settings, Health checks, or in a terminal that Eva did not start: eva doctor {} --fix", row.id));
            }
            if !asked.contains(&row.id) {
                return Repair::new(row, Outcome::Skipped, format!("Eva does this only when you ask for it: eva doctor {} --fix", row.id));
            }
        }
        if row.id != headless::ROW {
            return repair::repair(&env, &DiskFiles, row, dry_run);
        }
        get_small_browser(row, dry_run, || {
            eprintln!("Getting Eva's small browser from Google, {} MB. This can take a few minutes.", headless::setup(data_dir).megabytes);
            headless::install(data_dir, &Default::default()).map_err(|e| e.to_string())?;
            Ok(small_browser(&headless::setup(data_dir), true))
        })
    };
    rows.iter().filter(|row| matches!(row.status, Status::Warn | Status::Fail)).map(one).collect()
}

pub(crate) fn print_repairs(repairs: &[Repair], dry_run: bool, style: &Style) -> io::Result<()> {
    if repairs.is_empty() {
        return crate::out_line("There is nothing to repair.\n");
    }
    crate::out_line(if dry_run { "What a repair would do. Nothing was changed." } else { "Repairs" })?;
    for result in repairs {
        let mark = format!("[{}]", result.outcome);
        let mark = match result.outcome {
            Outcome::Repaired | Outcome::Planned => style.green(&mark),
            Outcome::Skipped => style.dim(&mark),
            Outcome::Failed => style.red(&mark),
        };
        let reason = if result.outcome == Outcome::Planned { "" } else { result.reason.as_str() };
        crate::out_line(format!("{mark} {}: {reason}", result.title).trim_end_matches([' ', ':']))?;
        for change in &result.changes {
            crate::out_line(&format!("       {change}"))?;
        }
        for kept in &result.kept {
            crate::out_line(&format!("       Kept: {kept}"))?;
        }
    }
    #[cfg(feature = "full")]
    let settings_changed = repairs.iter().any(|r| {
        r.id == "settings-file"
            && r.outcome == Outcome::Repaired
            && r.after.as_ref().is_some_and(|row| row.status != Status::Fail)
    });
    #[cfg(feature = "full")]
    if settings_changed {
        crate::out_line("If Eva is running with other settings, restart her: eva service restart")?;
    }
    crate::out_line("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_and_the_end_of_a_program_wait_until_their_check_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let setup = |installed, damaged| headless::Setup { supported: true, installed, damaged, version: "1", megabytes: 101 };
        // Somebody whose agents open no pages reads one quiet line.
        assert_eq!(small_browser(&setup(false, false), false).unwrap().status, Status::Skip);
        assert_eq!(small_browser(&setup(true, false), true).unwrap().status, Status::Ok);
        assert_eq!(small_browser(&setup(false, true), false).unwrap().status, Status::Warn);
        assert!(small_browser(&headless::Setup { supported: false, ..setup(false, false) }, true).is_none());
        let missing = small_browser(&setup(false, false), true).unwrap();
        assert_eq!(missing.status, Status::Warn);
        assert!(missing.fix.contains("101 MB") && missing.fix.ends_with("eva doctor small-browser --fix"), "{missing:?}");

        let hidden = Row::new(HIDDEN_BROWSER, "Your own browser", Status::Warn, "A copy runs.", "End it.");
        let rows = [missing.clone(), hidden];
        for result in repair_rows(dir.path(), &rows, &[], false, false) {
            assert_eq!(result.outcome, Outcome::Skipped);
            assert!(result.reason.contains(&format!("eva doctor {} --fix", result.id)), "{result:?}");
        }
        // An agent can run this command too, and naming the check does not make it the person.
        let named = rows.clone().map(|row| row.id);
        for result in repair_rows(dir.path(), &rows, &named, false, true) {
            assert_eq!(result.outcome, Outcome::Skipped);
            assert!(result.reason.starts_with("Only the person does this"), "{result:?}");
        }
        let planned = get_small_browser(&missing, true, || unreachable!("a dry run gets nothing"));
        assert_eq!((planned.outcome, planned.changes.len()), (Outcome::Planned, 1));
        assert_eq!(get_small_browser(&missing, false, || Ok(None)).outcome, Outcome::Repaired);
        let failed = get_small_browser(&missing, false, || Err("No connection.".into()));
        assert_eq!((failed.outcome, failed.reason.as_str()), (Outcome::Failed, "No connection."));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
