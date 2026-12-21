//! Explicit Gemini targets use the same OS sign-in as file-configured Vertex
//! lanes. Keep them out of automatic fallback, jobs and the global model order.
//! Only provider metadata lives here. gcloud remains the credential owner.
use crate::{
    agent_spaces::same_desktop,
    config::{EvaConfig, LaneConfig},
    db::EvaDb,
    AppState,
};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use eva_router::{Lane, LaneKind};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::SocketAddr;

const STORE: &str = "Could not read the saved Google models. Refresh Connections and try again.";
const MAX: usize = 24;

pub(crate) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vertex_targets (
        id TEXT PRIMARY KEY, project TEXT NOT NULL, location TEXT NOT NULL,
        model TEXT NOT NULL, effort TEXT NOT NULL,
        UNIQUE (project,location,model,effort)
    );",
    )
    .map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    project: String,
    location: String,
    model: String,
    effort: String,
}

fn project_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    ((6..=30).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && !value.ends_with('-')
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-'))
        || ((6..=20).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_digit))
}
fn location_id(value: &str) -> bool {
    value == "global"
        || ((2..=48).contains(&value.len())
            && value.as_bytes()[0].is_ascii_lowercase()
            && !value.ends_with('-')
            && !value.contains("--")
            && value
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
}
impl Target {
    fn validate(&self) -> Result<(), &'static str> {
        if !project_id(&self.project) {
            return Err(
                "Use a Google Cloud project ID or project number. Leave out spaces and URLs.",
            );
        }
        if !location_id(&self.location) {
            return Err("Use global or a region name such as us-central1.");
        }
        if !self.model.starts_with("gemini-")
            || !(8..=100).contains(&self.model.len())
            || !self.model.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.' | b'_')
            })
            || self.model.contains("..")
            || !self
                .model
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            return Err("Enter the full Gemini model ID without a provider prefix or URL.");
        }
        if !matches!(
            self.effort.as_str(),
            "" | "low" | "medium" | "high" | "xhigh" | "max"
        ) {
            return Err("Choose a supported reasoning level.");
        }
        Ok(())
    }
    fn lane(&self, id: &str) -> Option<Lane> {
        self.validate().ok()?;
        let short = id.strip_prefix("adc_")?.get(..5)?;
        let label = format!("Google Vertex · {} · {short}", self.location);
        let config: LaneConfig = serde_json::from_value(json!({
            "kind":"vertex","id":id,"label":label,"project_id":self.project,
            // High-reasoning responses can take over a minute before
            // the first SSE event. Stop remains independently cancellable.
            "location":self.location,"model":self.model,"thinking_level":self.effort,
            "timeout_secs":240
        }))
        .ok()?;
        config.to_lane()
    }
}
fn valid_id(id: &str) -> bool {
    id.strip_prefix("adc_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn read(conn: &Connection) -> Result<Vec<(String, Target)>, &'static str> {
    let mut stmt = conn
        .prepare(
            "SELECT id,project,location,model,effort FROM vertex_targets ORDER BY rowid LIMIT ?1",
        )
        .map_err(|_| STORE)?;
    let rows = stmt
        .query_map([MAX], |r| {
            Ok((
                r.get(0)?,
                Target {
                    project: r.get(1)?,
                    location: r.get(2)?,
                    model: r.get(3)?,
                    effort: r.get(4)?,
                },
            ))
        })
        .map_err(|_| STORE)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|_| STORE)
}
pub(crate) fn choices(cfg: &EvaConfig, db: &EvaDb) -> Vec<Lane> {
    let Some(rows) = db.open_conn().ok().and_then(|c| read(&c).ok()) else {
        return Vec::new();
    };
    if rows.is_empty() {
        return Vec::new();
    }
    let configured = cfg.file_lanes();
    rows.into_iter()
        .filter(|(id, _)| valid_id(id) && !configured.iter().any(|l| &l.id == id))
        .filter_map(|(id, t)| t.lane(&id))
        .collect()
}

fn save(db: &EvaDb, t: &Target) -> Result<String, &'static str> {
    t.validate()?;
    let mut conn = db.open_conn().map_err(|_| STORE)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let values = params![t.project, t.location, t.model, t.effort];
    if let Some(id)=tx.query_row("SELECT id FROM vertex_targets WHERE project=?1 AND location=?2 AND model=?3 AND effort=?4",
        values,|r|r.get::<_,String>(0)).optional().map_err(|_|STORE)?{
        return if valid_id(&id){Ok(id)}else{Err(STORE)};
    }
    if tx
        .query_row("SELECT COUNT(*) FROM vertex_targets", [], |r| {
            r.get::<_, usize>(0)
        })
        .map_err(|_| STORE)?
        >= MAX
    {
        return Err("Remove a saved Vertex model before adding another one.");
    }
    let id = format!("adc_{}", uuid::Uuid::new_v4().simple());
    tx.execute(
        "INSERT INTO vertex_targets(id,project,location,model,effort) VALUES (?1,?2,?3,?4,?5)",
        params![id, t.project, t.location, t.model, t.effort],
    )
    .map_err(|_| STORE)?;
    tx.commit().map_err(|_| STORE)?;
    Ok(id)
}

fn remove(db: &EvaDb, id: &str) -> Result<(), &'static str> {
    if !valid_id(id) {
        return Err("Choose a saved Google model. File settings are managed in eva.toml.");
    }
    let mut conn = db.open_conn().map_err(|_| STORE)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE)?;
    let defaults = crate::local::default_harnesses(db);
    if defaults["eva"]["preset"]
        .as_str()
        .and_then(|v| v.strip_prefix("lane:"))
        == Some(id)
    {
        return Err("Choose another Eva Native default in Models before removing this model.");
    }
    if tx
        .execute("DELETE FROM vertex_targets WHERE id=?1", [id])
        .map_err(|_| STORE)?
        != 1
    {
        return Err("This model was already removed. Refresh Connections.");
    }
    tx.commit().map_err(|_| STORE)
}

fn overview(cfg: &EvaConfig, db: &EvaDb) -> Result<Value, &'static str> {
    let conn = db.open_conn().map_err(|_| STORE)?;
    let saved = read(&conn)?
        .into_iter()
        .filter(|(id, t)| valid_id(id) && t.validate().is_ok())
        .map(|(id, t)| json!({"id":id,"target":t}))
        .collect::<Vec<_>>();
    let configured = cfg
        .ready_lanes()
        .into_iter()
        .filter_map(|lane| {
            let LaneKind::Vertex {
                project_id: project,
                location,
                model,
                ..
            } = lane.kind
            else {
                return None;
            };
            let t = Target {
                project,
                location,
                model,
                effort: lane.limits.thinking_level,
            };
            Some(json!({"id":lane.id,"label":lane.label,"target":t,"enabled":lane.enabled}))
        })
        .collect::<Vec<_>>();
    let env = |name| {
        std::env::var(name)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let project = env("GOOGLE_CLOUD_PROJECT");
    let location = env("GOOGLE_CLOUD_LOCATION");
    Ok(json!({
        "stored":eva_local::presets::cached_google_credentials(),
        "project":if project_id(&project){project.as_str()}else{""},
        "location":if location_id(&location){location.as_str()}else{"global"},
        "saved":saved,"configured":configured
    }))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Status,
    Check,
    Save { target: Target },
    Remove { id: String },
}
fn check() -> Result<(), &'static str> {
    // Deliberately use the real Native token source. Never serialize process
    // output, return credentials to the browser or persist a second copy.
    match eva_turns::LaneModelOptions::default().token_source.access_token(){
        Ok(token) if !token.is_empty()=>Ok(()),
        Err(e) if e.is_reauth_required()=>Err("Google needs a new sign-in. Follow the gcloud steps below, then check again."),
        _=>Err("Could not verify the sign-in. Check that gcloud is installed, connected and on Eva’s PATH.")
    }
}
pub(super) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Request>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let fail = |code, text| (code, Json(json!({"error":text}))).into_response();
    if !same_desktop(peer, &headers) {
        return fail(
            StatusCode::FORBIDDEN,
            "Open Eva on the computer running it to manage Google sign-in.",
        );
    }
    let Ok(Json(req)) = body else {
        return fail(StatusCode::BAD_REQUEST, "Check the Vertex model settings.");
    };
    let answer = tokio::task::spawn_blocking(move || -> Result<Value, &'static str> {
        match req {
            Request::Status => overview(&st.cfg, &st.db),
            Request::Check => {
                check()?;
                Ok(json!({"ok":true}))
            }
            Request::Save { target } => {
                target.validate()?;
                check()?;
                let id = save(&st.db, &target)?;
                st.db
                    .append_audit(&actor, "save_vertex_model", &format!("model={id}"));
                Ok(json!({"id":id,"ok":true}))
            }
            Request::Remove { id } => {
                remove(&st.db, &id)?;
                st.db
                    .append_audit(&actor, "remove_vertex_model", &format!("model={id}"));
                Ok(json!({"ok":true}))
            }
        }
    })
    .await;
    match answer {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(text)) => fail(StatusCode::BAD_REQUEST, text),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, STORE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn demo() -> Target {
        Target {
            project: "demo-project".into(),
            location: "global".into(),
            model: "gemini-demo".into(),
            effort: "medium".into(),
        }
    }
    #[test]
    fn only_a_named_vertex_selection_uses_the_saved_project() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg = EvaConfig::default();
        let initial = cfg.ready_lanes().len();
        let t = demo();
        let id = save(&db, &t).unwrap();
        assert_eq!(id, save(&db, &t).unwrap());
        let other = save(
            &db,
            &Target {
                project: "demo-two".into(),
                ..demo()
            },
        )
        .unwrap();
        assert_ne!(id, other);
        assert_eq!(choices(&cfg, &db).len(), 2);
        assert_eq!(initial, cfg.ready_lanes().len());
        assert!(!crate::local::native_lanes(&cfg, &db)
            .iter()
            .any(|l| l.id == id || l.id == other));
        let which = format!("lane:{other}:high");
        let routes = crate::local::native_lanes_for_chat(&cfg, &db, Some(&which)).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].limits.thinking_level, "high");
        assert_eq!(routes[0].limits.timeout_secs, 240);
        assert!(
            matches!(&routes[0].kind,LaneKind::Vertex{project_id,model,..} if project_id=="demo-two"&&model=="gemini-demo")
        );
        assert!(!routes[0].label.contains("demo-two"));
        remove(&db, &other).unwrap();
        assert!(crate::local::native_lanes_for_chat(&cfg, &db, Some(&which)).is_err());
        assert!(remove(&db, "vertex").is_err());
        assert_eq!(choices(&cfg, &db).len(), 1);
        assert_ne!(
            other,
            save(
                &db,
                &Target {
                    project: "demo-two".into(),
                    ..demo()
                }
            )
            .unwrap()
        );
    }
    #[test]
    fn vertex_form_rejects_addresses_credentials_and_ambiguous_names() {
        assert!(demo().validate().is_ok());
        for v in [
            "",
            "a",
            "foo..bar",
            "other/region",
            "test\\foo",
            "a:123456",
            "demo-project-",
            "project %3F",
            "demo#project",
        ] {
            assert!(!project_id(v));
        }
        for v in ["", "-us", "not.here", "us/", "us?test", "us#", "us-a:80"] {
            assert!(!location_id(v))
        }
        for v in [
            "gemini-",
            "gemini-a/",
            "vertex/gemini-demo",
            "gemini-..extra",
            "gemini-a?arg",
            "gemini-a#doc",
            "gemini-abc xyz",
            "gemini-demo:high",
        ] {
            assert!(Target {
                model: v.into(),
                ..demo()
            }
            .validate()
            .is_err());
        }
        assert!(serde_json::from_value::<Request>(
            json!({"action":"save","target":demo(),"token":"placeholder"})
        )
        .is_err());
    }
}
