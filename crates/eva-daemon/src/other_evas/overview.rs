//! What this Eva has and what it is doing, for `eva overview` and for another Eva that asks.
//! Names and states only: no notes, no keys and no folder paths. The one text of a chat is the title
//! of an agent that Eva did not start, which can be the first thing its person asked for.
use super::{answer, free};
use crate::{agent_spaces, custom_routines, custom_schedule_label, db, model_catalog, AppState, VERSION};
use eva_machines::other_eva::{
    AgentLine, LeftOut, OtherLine, Overview, RoutineLine, RunResult, SessionLine, SessionState, OVERVIEW_FORMAT,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// A project can be named after its folder. Its last part says enough.
pub(super) fn last_part(name: &str) -> String {
    name.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(name).to_string()
}

fn last_used(db: &db::EvaDb) -> Result<BTreeMap<String, String>, String> {
    let c = db.open_conn()?;
    let mut q = c
        .prepare("SELECT dot_id, MAX(created_at) FROM messages WHERE turn_id IS NOT NULL GROUP BY dot_id")
        .map_err(|e| e.to_string())?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

fn agents(st: &AppState) -> Result<Vec<AgentLine>, String> {
    let saved = agent_spaces::overview(&st.db)?;
    let used = last_used(&st.db)?;
    let clean = |text: &str| st.db.secrets_vault.scrub_output(text);
    let in_use = |d: &db::DotProfile| d.enabled && !saved.get(&d.id).is_some_and(|p| p.archived);
    // Keep saved bot shortcuts near the top even on peers without a pin field.
    let mut dots = st.db.list_dots()?;
    dots.sort_by_key(|d| !saved.get(&d.id).is_some_and(|p| p.options.pinned));
    Ok(dots
        .into_iter()
        .filter(in_use)
        .map(|d| {
            let (engine, model) = saved.get(&d.id).map(|p| p.options.model_words()).unwrap_or_default();
            let engine = if engine.is_empty() { st.cfg.chat_engine_for(&d.id).as_str() } else { engine };
            AgentLine {
                name: clean(&d.name),
                engine: model_catalog::engine_label(engine).into(),
                model: clean(&model),
                last_used: used.get(&d.id).cloned(),
                id: d.id,
            }
        })
        .collect())
}

fn routines(st: &AppState) -> Result<Vec<RoutineLine>, String> {
    if !st.cfg.routines.custom_enabled {
        return Ok(Vec::new());
    }
    Ok(custom_routines::list_records(&st.db)?
        .iter()
        .map(|r| {
            let view = custom_routines::build_view(&st.db, r, &custom_routines::SystemLocalClock);
            RoutineLine {
                id: view.id,
                name: st.db.secrets_vault.scrub_output(&view.name),
                schedule: custom_schedule_label(&view.schedule),
                on: view.enabled,
                next_run: view.next_run_at,
                last_result: view.last_run.and_then(|run| {
                    serde_json::from_value::<RunResult>(Value::String(run.outcome)).ok()
                }),
            }
        })
        .collect())
}

/// Who works in a session.
pub(super) fn agent_of(s: &crate::work_sessions::WorkSession) -> String {
    if s.assignment_name.is_empty() { model_catalog::engine_label(&s.harness).to_string() } else { s.assignment_name.clone() }
}

fn sessions(st: &AppState) -> Result<Vec<SessionLine>, String> {
    let Some(manager) = &st.work_sessions else { return Ok(Vec::new()) };
    let all = manager.list_sessions(500).map_err(|_| "Could not read the sessions.".to_string())?;
    Ok(all
        .into_iter()
        .filter(|s| s.live)
        .filter_map(|s| {
            let agent = agent_of(&s);
            Some(SessionLine {
                state: serde_json::from_value::<SessionState>(Value::String(s.status)).ok()?,
                agent: st.db.secrets_vault.scrub_output(&agent),
                project: st.db.secrets_vault.scrub_output(&last_part(&s.project_name)),
                title: st.db.secrets_vault.scrub_output(&s.title),
                id: s.id,
            })
        })
        .collect())
}

/// The same things the Today page lists under "Needs you".
pub(super) fn needs_you(st: &AppState) -> Option<u32> {
    let (approvals, _) = st.db.pending_approval_summary().ok()?;
    needs_you_with_chats(st, approvals, &st.questions.pending_threads())
}

/// A chat list must count the same approvals and questions that gave its rows their state.
pub(super) fn needs_you_with_chats(st: &AppState, approvals: u64, pending: &[Value]) -> Option<u32> {
    let questions: u64 = pending.iter().filter_map(|t| t["count"].as_u64()).sum();
    let work = st
        .work_sessions
        .as_ref()
        .map_or(0, |m| (m.list_needs_you().len() + m.repair_needs().len()) as u64);
    let runs = crate::today::runs_for_owner(st) as u64;
    u32::try_from(approvals + questions + work + runs).ok()
}

/// The programs whose names [`model_catalog::engine_label`] knows and that a person installs.
const PROGRAMS: [&str; 6] = ["omp", "claude", "codex", "freehand", "pi", "agy"];

/// Looks for the files only. Nothing is started.
fn tools() -> Vec<String> {
    let env = crate::route::BinEnv::from_process();
    let installed = PROGRAMS.iter().filter(|name| crate::freehand_chat::resolve_cli_bin(&env, name).is_some());
    installed.map(|name| model_catalog::engine_label(name).to_string()).collect()
}

/// Everything about them comes from somewhere else, also the name of a folder.
fn hidden_keys(db: &db::EvaDb, mut line: OtherLine) -> OtherLine {
    for text in [&mut line.title, &mut line.project].into_iter().chain(&mut line.session) {
        *text = answer::look::hide(db, text);
    }
    line
}

/// `others` are the agents that work here without Eva.
pub(super) fn own(st: &AppState, others: Vec<OtherLine>) -> Result<Overview, String> {
    #[cfg(windows)]
    let local_work = crate::projects_api::windows_pipe::enabled(&st.cfg)
        && st.db.data_dir().join(eva_local::windows_projects::WORK_LOCATOR).is_file();
    #[cfg(not(windows))]
    let local_work = st.local_socket;
    Ok(Overview {
        format: OVERVIEW_FORMAT.into(),
        version: VERSION.into(),
        web_address: st.cfg.server.effective_public_url().map(str::to_string),
        made_at: db::now_iso(),
        agents: agents(st)?,
        routines: routines(st)?,
        sessions: sessions(st)?,
        needs_you: needs_you(st),
        left_out: LeftOut::default(),
        can: answer::can(local_work),
        level: Some(eva_worklevel::current_level(&st.db.data_dir()).as_str().into()),
        free_work: free::here(&st.db).is_some(),
        tools: tools(),
        others: others.into_iter().map(|line| hidden_keys(&st.db, line)).collect(),
    }
    .fit())
}
