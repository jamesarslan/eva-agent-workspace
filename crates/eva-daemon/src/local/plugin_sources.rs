//! Owner-only picker inventory. No executable, arguments, URLs, credentials or paths.
use super::{
    err, owner, EvaConfig, EvaDb, HeaderMap, IntoResponse, Json, LocalState, Query, Response,
    State, StatusCode,
};
use crate::{agent_spaces, market, policy::CapabilityLevel, projects};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub(super) struct Sources {
    agent: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    manage: bool,
}

fn inventory(cfg: &EvaConfig, db: &EvaDb, query: Sources) -> Option<Value> {
    let agent = db.get_dot(&query.agent).ok()??;
    if !agent.enabled {
        return None;
    }
    let cap = CapabilityLevel::from_str_lossy(&agent.capability);
    let mut prefs = agent_spaces::load(db,&agent.id).ok()?;
    if query.manage {
        if let Some(p) = prefs.as_mut() { p.options.tools = None; }
    }
    let policy = agent_spaces::agent_policy(cfg,&agent.id,cap,prefs.as_ref());
    let folder = if query.project_id.is_empty() {
        cfg.agent_workspace_path(&agent.id, &db.data_dir()).ok()?
    } else {
        let project = projects::get_project(db, &query.project_id).ok()??;
        let path = projects::canonicalize_clean(project.folder).ok()?;
        if !path.is_dir() {
            return None;
        }
        projects::check_project_folder(&path, &projects::Home::current(), &db.data_dir()).ok()?;
        path
    };
    let allowed = prefs.as_ref().and_then(|p|p.options.tools.as_ref()).map(|scope|scope.skills.as_slice());
    let skills = market::available_skills(cfg, db, &agent.id, cap, &folder, allowed, prefs.as_ref(), Some(&query.project_id), query.manage).into_iter()
        .map(|s| json!({"name":s.name, "description":s.description.chars().take(180).collect::<String>()}))
        .collect::<Vec<_>>();
    let servers = eva_mcp::CustomMcpStore::new(db.data_dir())
        .list()
        .ok()?
        .into_iter()
        .filter(|s| s.enabled && policy.allows_custom(&s.id))
        .map(|s| json!({"id":s.id,"name":s.name}))
        .collect::<Vec<_>>();
    Some(json!({"skills":skills, "servers":servers}))
}

pub(super) async fn list(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(query): Query<Sources>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    match tokio::task::spawn_blocking(move || inventory(&s.cfg, &s.db?, query)).await {
        Ok(Some(report)) => Json(report).into_response(),
        _ => err(
            StatusCode::CONFLICT,
            "sources_unavailable",
            "Check the selected agent and folder.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_only_names_allowed_servers_without_starting_them() {
        let root = tempfile::tempdir().unwrap();
        let db = EvaDb::open(root.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(
            r#"
          [agents.eva]
          plugins = ["custom:docs","custom:paused"]
          [connectors]
          skills_dirs = []
        "#,
        )
        .unwrap();
        let store = eva_mcp::CustomMcpStore::new(root.path());
        for id in ["docs", "paused", "other"] {
            store
                .add(eva_mcp::CustomMcpServer::new_http(
                    id,
                    "Notes",
                    "https://example.com/tools",
                ))
                .unwrap();
            if id != "paused" {
                store.set_enabled(id, true).unwrap();
            }
        }
        let query = Sources {
            agent: "eva".into(),
            project_id: String::new(),
            manage: false,
        };
        let report = inventory(&cfg, &db, query).unwrap();
        assert_eq!(report["servers"], json!([{"id":"docs","name":"Notes"}]));
        assert!(!report.to_string().contains("example.com"));
    }
}
