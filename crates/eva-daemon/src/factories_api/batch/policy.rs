//! A reviewed list cannot adopt new permissions, checks, a different target or another run's slot.
use super::*;
use eva_factory::{clean_canonical_path, FolderSyncStatus, RunLedger, RunStatus};

pub(super) const CHANGED: &str =
    "The factory, permissions or check evidence changed. Review the factory again.";
const TRUST: &str = "Check and trust the exact folder commands again before running a list.";
const HISTORY: &str =
    "Run records changed or could not be verified. Check the last run before continuing.";
const DAILY: &str = "There are too few runs left today for this list. Review the daily limit.";

pub(super) struct Snapshot {
    pub recipe_revision: String,
    pub work_level: WorkLevel,
    pub target: Option<PathBuf>,
    pub binding: String,
    pub review: Result<Review, &'static str>,
}

pub(super) struct Review {
    pub recipe: FactoryRecipe,
    pub folder: PathBuf,
    pub evidence: String,
    pub ledger: RunLedger,
}

impl Snapshot {
    pub fn load(st: &FactoriesState, name: &str) -> Self {
        let home = st.resolve_eva_home();
        let store = FactoryStore::new(&home);
        let work = eva_worklevel::load(&home);
        let work_level = work.level;
        let mut recipe_revision = String::new();
        let mut target = None;
        let review = (|| {
            let (recipe, state) = store.load(name).map_err(|_| CHANGED)?;
            if recipe.name != name {
                return Err(CHANGED);
            }
            recipe_revision = super::recipe_revision(&recipe, work.level).map_err(|_| CHANGED)?;
            let folder = clean_canonical_path(Path::new(&recipe.folder));
            target = Some(folder.clone());
            if recipe.level != FactoryLevel::Autonomous {
                return Err(
                    "Only Autonomous factories can run a list. Review one task at a time here.",
                );
            }
            if recipe.level.capped(work.level) != FactoryLevel::Autonomous {
                return Err("This computer needs Turbo to run an Autonomous list. Review one task at a time here.");
            }
            if crate::agent_profiles::chat_only_or_missing(st.db.as_ref(), &recipe.worker) {
                return Err("Choose an available worker that can run outside Chat.");
            }
            if recipe.checks.iter().all(|check| status_only(check)) {
                return Err("Add a test, lint or build check that can fail when something breaks.");
            }
            if !Path::new(&recipe.folder).is_absolute() || !state.checks_proven {
                return Err(TRUST);
            }
            let entry = store
                .trusted_baseline(&recipe)
                .map_err(|_| TRUST)?
                .ok_or(TRUST)?;
            if !matches!(
                store.check_folder_sync(&recipe, &state),
                Ok(FolderSyncStatus::NotLinked | FolderSyncStatus::Unchanged)
            ) {
                return Err("The linked folder recipe changed or disappeared. Review it before running a list.");
            }
            // Level timestamps have second precision. The append-only change log also detects
            // a quick drop to Safe and return to Turbo between dispatches.
            let level_history = eva_worklevel::history(&home, usize::MAX).len();
            let evidence = digest(&(
                &recipe_revision,
                folder.to_string_lossy(),
                &state,
                entry,
                work,
                level_history,
            ));
            let ledger = store.load_runs(name).map_err(|_| HISTORY)?;
            Ok(Review {
                recipe,
                folder,
                evidence,
                ledger,
            })
        })();
        Self {
            recipe_revision,
            work_level,
            target,
            binding: review
                .as_ref()
                .map(|r| digest(&(&r.evidence, &r.ledger)))
                .unwrap_or_default(),
            review,
        }
    }
}

impl Review {
    pub fn remaining(&self) -> usize {
        (self.recipe.limits.runs_per_day.unwrap_or_default() as usize)
            .saturating_sub(self.ledger.runs_today(Utc::now()))
    }

    pub fn ready(&self, count: usize) -> Result<(), &'static str> {
        if self.ledger.active_count() != 0 {
            return Err("Check the active factory run before starting a list.");
        }
        if self.remaining() < count {
            return Err(DAILY);
        }
        if self
            .ledger
            .check_limits(&self.recipe.name, &self.recipe.limits, Utc::now())
            .is_err()
        {
            return Err("This factory has reached a run limit.");
        }
        Ok(())
    }

    /// Require the same policy before launch and with the reserved slot. A change during
    /// verified work blocks the next launch without mislabeling the task which just passed.
    pub fn fresh(
        &self,
        st: &FactoriesState,
        row: Option<(&str, RunStatus)>,
    ) -> Result<RunLedger, &'static str> {
        let ledger = if matches!(row, Some((_, RunStatus::Finished))) {
            FactoryStore::new(&st.resolve_eva_home())
                .load_runs(&self.recipe.name)
                .map_err(|_| HISTORY)?
        } else {
            let current = Snapshot::load(st, &self.recipe.name).review?;
            if self.evidence != current.evidence {
                return Err(CHANGED);
            }
            current.ledger
        };
        let additional = ledger
            .runs
            .strip_prefix(self.ledger.runs.as_slice())
            .ok_or(HISTORY)?;
        match (additional, row) {
            ([], None) => {}
            ([last], Some((task, status)))
                if last.task == task
                    && last.status == status
                    && last.worker.as_deref() == Some(self.recipe.worker.as_str())
                    && (status == RunStatus::Running) == last.finished_at.is_none()
                    && last.finished_at.is_none_or(|end| end >= last.started_at) => {}
            _ => return Err(HISTORY),
        }
        Ok(ledger)
    }

    pub fn command(&self, st: &FactoriesState, task: &str) -> Result<Vec<String>, &'static str> {
        let wb = st.wb_bin();
        let help = st
            .host
            .probe_wb_run_help(&wb)
            .map_err(|_| "Workbench could not be checked.")?;
        let caps = parse_wb_capabilities(&help);
        let branch = self
            .recipe
            .deliver
            .merge_target()
            .and_then(|_| st.host.detect_main_branch(&self.folder));
        let mut plan = build_wb_run_plan(
            &wb,
            &self.recipe,
            task,
            &caps,
            branch.as_deref(),
            WorkLevel::Turbo,
        )
        .map_err(|_| {
            "Workbench could not safely plan this task. Review the factory and delivery settings."
        })?;
        if !plan.notices.is_empty() || !help.split_whitespace().any(|flag| flag == "--json") {
            return Err(
                "Workbench must support every selected stage, safety settings and JSON results.",
            );
        }
        plan.args.push("--json".into());
        Ok(plan.args)
    }
}
