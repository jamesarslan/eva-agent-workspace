//! HTTP routes exposing `eva-templates` under `/api/local/templates*`.
//!
//! All routes are mounted behind the daemon's bearer-auth layer (`require_api_bearer`) and
//! enforce Cloudflare Zero Trust Access when configured. Blocking filesystem, packs, plugin,
//! and factory reads run on Tokio's blocking pool.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use eva_factory::FactoryStore;
use eva_packs::load_registry as load_packs_registry;
use eva_plugins::{HostVault, PluginStore, UnavailableVault};
use eva_templates::{
    evaluate_needs, fill_preview, get_template, list_template_entries, EnvironmentCheck,
    NeedStatus, TemplateAction, TemplateBlank, TemplateError, TemplateKind, TemplateLevel,
    TemplateNeeds, TemplateSource,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{default_data_dir, EvaConfig};
use crate::secrets::SessionSecretVault;

mod personal;

/// Shared state for template gallery routes, with injectable seams for unit tests.
#[derive(Clone)]
pub struct TemplatesState {
    cfg: Arc<EvaConfig>,
    eva_home: Option<PathBuf>,
    cwd: Option<PathBuf>,
    use_system_vault: bool,
    vault: Arc<SessionSecretVault>,
}

impl TemplatesState {
    pub fn new(cfg: Arc<EvaConfig>) -> Self {
        Self {
            cfg,
            eva_home: None,
            cwd: None,
            // Avoid touching the OS keychain during automated tests.
            use_system_vault: !cfg!(test),
            vault: Arc::new(SessionSecretVault::new()),
        }
    }

    #[cfg(test)]
    pub fn with_test_home(cfg: Arc<EvaConfig>, eva_home: PathBuf) -> Self {
        Self {
            cfg,
            eva_home: Some(eva_home),
            cwd: None,
            use_system_vault: false,
            vault: Arc::new(SessionSecretVault::new()),
        }
    }

    #[cfg(test)]
    pub fn with_test_home_and_cwd(cfg: Arc<EvaConfig>, eva_home: PathBuf, cwd: PathBuf) -> Self {
        Self {
            cfg,
            eva_home: Some(eva_home),
            cwd: Some(cwd),
            use_system_vault: false,
            vault: Arc::new(SessionSecretVault::new()),
        }
    }

    fn resolve_eva_home(&self) -> PathBuf {
        self.eva_home.clone().unwrap_or_else(default_data_dir)
    }

    fn resolve_cwd(&self) -> PathBuf {
        self.cwd
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    fn env_check(&self, data_dir: PathBuf) -> DaemonEnvCheck {
        DaemonEnvCheck {
            data_dir,
            cwd: self.resolve_cwd(),
            cfg: Arc::clone(&self.cfg),
            use_system_vault: self.use_system_vault,
        }
    }
}

/// Mount `/api/local/templates*` using the daemon's real data directory.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    db: &crate::db::EvaDb,
) -> Router<S> {
    let mut state = TemplatesState::new(cfg);
    state.eva_home = Some(db.data_dir());
    state.vault = Arc::clone(&db.secrets_vault);
    routes_with_state(state)
}

/// Mount `/api/local/templates*` with explicit [`TemplatesState`].
pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: TemplatesState) -> Router<S> {
    Router::new()
        .route(
            "/api/local/templates",
            get(api_list_templates).post(personal::create),
        )
        .route(
            "/api/local/templates/{id}",
            get(api_get_template)
                .put(personal::edit)
                .delete(personal::delete),
        )
        .route(
            "/api/local/templates/{id}/render",
            post(api_render_template),
        )
        .with_state(state)
}

// ------------------------------------------------------------------------------------------------
// Environment check
// ------------------------------------------------------------------------------------------------

struct DaemonEnvCheck {
    data_dir: PathBuf,
    cwd: PathBuf,
    cfg: Arc<EvaConfig>,
    use_system_vault: bool,
}

fn looks_like_code_folder(dir: &Path) -> bool {
    const MARKERS: &[&str] = &[
        ".git",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "Makefile",
    ];
    MARKERS.iter().any(|marker| dir.join(marker).exists())
}

impl EnvironmentCheck for DaemonEnvCheck {
    fn is_pack_ready(&self, pack_id: &str) -> bool {
        load_packs_registry(&self.data_dir)
            .ok()
            .and_then(|reg| reg.packs.get(pack_id).map(|rec| rec.complete))
            .unwrap_or(false)
    }

    fn is_plugin_on(&self, plugin_id: &str) -> bool {
        if self.use_system_vault {
            if let Ok(store) = PluginStore::with_default_catalog(&self.data_dir, HostVault::open(&self.data_dir))
            {
                if let Ok(accounts) = store.list_accounts(None) {
                    return accounts
                        .iter()
                        .any(|acc| acc.service == plugin_id && acc.ready);
                }
            }
        }
        if let Ok(store) = PluginStore::with_default_catalog(&self.data_dir, UnavailableVault) {
            if let Ok(accounts) = store.list_accounts(None) {
                return accounts
                    .iter()
                    .any(|acc| acc.service == plugin_id && acc.ready);
            }
        }
        false
    }

    fn has_code_folder(&self) -> bool {
        looks_like_code_folder(&self.cwd)
    }

    fn factory_names(&self) -> Vec<String> {
        FactoryStore::new(&self.data_dir)
            .list_names()
            .unwrap_or_default()
    }

    fn has_tool_model(&self) -> bool {
        if self.cfg.lanes.iter().any(|lane| lane.enabled) {
            return true;
        }
        self.is_pack_ready("paid-chat")
            || self.is_pack_ready("private-chat")
            || self.is_pack_ready("coding-helper")
    }
}

// ------------------------------------------------------------------------------------------------
// Error & auth helpers
// ------------------------------------------------------------------------------------------------

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into(), "code": code }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

fn wire_source(source: TemplateSource) -> &'static str {
    match source {
        TemplateSource::BuiltIn => "built_in",
        TemplateSource::User | TemplateSource::UserOverridesBuiltIn => "user",
    }
}

fn missing_needs_from(needs_status: &[NeedStatus]) -> Vec<NeedStatus> {
    needs_status.iter().filter(|n| !n.met).cloned().collect()
}

// ------------------------------------------------------------------------------------------------
// Wire types
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ListTemplatesQuery {
    level: Option<String>,
    kind: Option<String>,
    ready: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct TemplateInputItem {
    name: String,
    question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    required: bool,
}

impl From<&TemplateBlank> for TemplateInputItem {
    fn from(blank: &TemplateBlank) -> Self {
        Self {
            name: blank.name.clone(),
            question: blank.question.clone(),
            default: blank.default.clone(),
            required: blank.default.is_none(),
        }
    }
}

#[derive(Debug, Serialize)]
struct TemplateListItem {
    id: String,
    title: String,
    summary: String,
    level: TemplateLevel,
    kind: TemplateKind,
    source: &'static str,
    overrides_built_in: bool,
    needs: TemplateNeeds,
    needs_status: Vec<NeedStatus>,
    ready: bool,
    inputs: Vec<TemplateInputItem>,
}

#[derive(Debug, Serialize)]
struct TemplateDetailResponse {
    id: String,
    revision: String,
    editable: bool,
    title: String,
    summary: String,
    level: TemplateLevel,
    kind: TemplateKind,
    action: TemplateAction,
    source: &'static str,
    overrides_built_in: bool,
    prompt: String,
    body: String,
    inputs: Vec<TemplateInputItem>,
    needs: TemplateNeeds,
    needs_status: Vec<NeedStatus>,
    missing_needs: Vec<NeedStatus>,
    ready: bool,
}

#[derive(Debug, Default, Deserialize)]
struct RenderTemplateRequest {
    #[serde(default)]
    values: BTreeMap<String, String>,
    revision: Option<String>,
}

#[derive(Debug, Serialize)]
struct RenderTemplateResponse {
    id: String,
    title: String,
    kind: TemplateKind,
    level: TemplateLevel,
    rendered: String,
    missing_inputs: Vec<String>,
    needs_status: Vec<NeedStatus>,
    missing_needs: Vec<NeedStatus>,
    ready: bool,
}

fn parse_bool_query(raw: &str, name: &str) -> Result<bool, Response> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            format!("Invalid '{name}' filter '{other}'. Use true or false."),
        )),
    }
}

// ------------------------------------------------------------------------------------------------
// Handlers
// ------------------------------------------------------------------------------------------------

async fn api_list_templates(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    Query(q): Query<ListTemplatesQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }

    let level = match q.level.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match TemplateLevel::from_str(raw) {
            Ok(v) => Some(v),
            Err(msg) => return err(StatusCode::BAD_REQUEST, "invalid_request", msg),
        },
        None => None,
    };
    let kind = match q.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match TemplateKind::from_str(raw) {
            Ok(v) => Some(v),
            Err(msg) => return err(StatusCode::BAD_REQUEST, "invalid_request", msg),
        },
        None => None,
    };
    let ready_filter = match q.ready.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match parse_bool_query(raw, "ready") {
            Ok(v) => Some(v),
            Err(r) => return r,
        },
        None => None,
    };

    let res = tokio::task::spawn_blocking(move || {
        let data_dir = st.resolve_eva_home();
        let env = st.env_check(data_dir.clone());
        let (entries, _warnings) = list_template_entries(Some(&data_dir), &env, kind, level);
        entries
            .into_iter()
            .filter(|entry| ready_filter.map(|want| entry.ready == want).unwrap_or(true))
            .map(|entry| TemplateListItem {
                id: entry.template.id,
                title: entry.template.title,
                summary: entry.template.description,
                level: entry.template.level,
                kind: entry.template.kind,
                source: wire_source(entry.source),
                overrides_built_in: entry.overrides_built_in,
                needs: entry.template.needs,
                needs_status: entry.needs_status,
                ready: entry.ready,
                inputs: entry
                    .template
                    .blanks
                    .iter()
                    .map(TemplateInputItem::from)
                    .collect(),
            })
            .collect::<Vec<_>>()
    })
    .await;

    match res {
        Ok(templates) => Json(json!({ "templates": templates })).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Template listing worker failed: {e}"),
        ),
    }
}

async fn api_get_template(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }

    let res = tokio::task::spawn_blocking(move || {
        let data_dir = st.resolve_eva_home();
        let Some(loaded) = get_template(Some(&data_dir), &id) else {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No template with id '{id}'."),
            ));
        };
        let editable = personal::editable(&data_dir, &loaded);
        let env = st.env_check(data_dir);
        let needs_status = evaluate_needs(&loaded.template.needs, &env);
        let missing_needs = missing_needs_from(&needs_status);
        let ready = missing_needs.is_empty();
        let action = loaded.template.effective_action();
        let inputs = loaded
            .template
            .blanks
            .iter()
            .map(TemplateInputItem::from)
            .collect();
        let prompt = loaded.template.words.clone();
        Ok(TemplateDetailResponse {
            editable,
            revision: personal::revision(&loaded.template),
            id: loaded.template.id,
            title: loaded.template.title,
            summary: loaded.template.description,
            level: loaded.template.level,
            kind: loaded.template.kind,
            action,
            source: wire_source(loaded.source),
            overrides_built_in: loaded.source.overrides_built_in(),
            prompt,
            body: loaded.template.words,
            inputs,
            needs: loaded.template.needs,
            needs_status,
            missing_needs,
            ready,
        })
    })
    .await;

    match res {
        Ok(Ok(detail)) => Json(detail).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Template lookup worker failed: {e}"),
        ),
    }
}

async fn api_render_template(
    State(st): State<TemplatesState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RenderTemplateRequest>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }

    let res = tokio::task::spawn_blocking(move || {
        let data_dir = st.resolve_eva_home();
        let Some(loaded) = get_template(Some(&data_dir), &id) else {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("No template with id '{id}'."),
            ));
        };
        if req
            .revision
            .is_some_and(|r| r != personal::revision(&loaded.template))
        {
            return Err(personal::conflict());
        }
        if req.values.values().any(|v| st.vault.unsafe_for_memory(v)) {
            return Err(personal::private_text());
        }
        let env = st.env_check(data_dir);
        let needs_status = evaluate_needs(&loaded.template.needs, &env);
        let missing_needs = missing_needs_from(&needs_status);
        let ready = missing_needs.is_empty();

        match fill_preview(&loaded.template, &req.values) {
            Ok(filled) if st.vault.unsafe_for_memory(&filled.words) => {
                Err(personal::private_text())
            }
            Ok(filled) => Ok(RenderTemplateResponse {
                id: filled.id,
                title: filled.title,
                kind: filled.kind,
                level: filled.level,
                rendered: filled.words,
                missing_inputs: Vec::new(),
                needs_status,
                missing_needs,
                ready,
            }),
            Err(TemplateError::MissingBlanks(missing)) => Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": format!("Missing required input(s): {}", missing.join(", ")),
                    "code": "missing_inputs",
                    "id": loaded.template.id,
                    "missing_inputs": missing,
                })),
            )
                .into_response()),
            Err(e) => Err(err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                e.to_string(),
            )),
        }
    })
    .await;

    match res {
        Ok(Ok(rendered)) => Json(rendered).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("Template render worker failed: {e}"),
        ),
    }
}

// ------------------------------------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "eva-templates-api-{label}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn spawn_test_server(state: TemplatesState) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = routes_with_state(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    fn get_json(url: &str) -> (u16, Value) {
        match ureq::get(url).call() {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("GET {url} failed: {e}"),
        }
    }

    fn post_json(url: &str, body: Value) -> (u16, Value) {
        write_json("POST", url, body)
    }

    fn write_json(method: &str, url: &str, body: Value) -> (u16, Value) {
        match ureq::request(method, url).send_json(body) {
            Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
            Err(e) => panic!("{method} {url} failed: {e}"),
        }
    }

    #[tokio::test]
    async fn personal_templates_use_cli_files_and_reject_stale_writes() {
        let tmp = TempDir::new("personal");
        let home = tmp.path().to_path_buf();
        let base = spawn_test_server(TemplatesState::with_test_home(
            Arc::new(EvaConfig::default()),
            home.clone(),
        ))
        .await;
        tokio::task::spawn_blocking(move || {
            let url = format!("{base}/api/local/templates");
            let draft = json!({"kind":"chat","title":"Draft handoff","prompt":"Record {notes}"});
            let (code, saved) = post_json(&url, draft.clone());
            assert_eq!(code, 200, "{saved}");
            let id = saved["id"].as_str().unwrap();
            let file = home.join("templates").join(format!("{id}.toml"));
            let user = get_template(Some(&home), id).unwrap();
            assert_eq!(user.template.words, "Record {notes}");
            assert_eq!(user.path.as_ref(), Some(&file));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
            }
            let item = format!("{url}/{id}");
            let detail = get_json(&item).1;
            assert_eq!(detail["editable"], true);
            assert_eq!(detail["revision"], saved["revision"]);
            let mut edit = draft;
            edit["revision"] = saved["revision"].clone();
            edit["prompt"] = json!("Check {notes} for {audience}.");
            let (a, b) = std::thread::scope(|s| {
                let first = s.spawn(|| write_json("PUT", &item, edit.clone()));
                let second = write_json("PUT", &item, edit.clone());
                (first.join().unwrap(), second)
            });
            assert!(matches!((a.0,b.0), (200,409) | (409,200)));
            let stale = json!({"revision":saved["revision"]});
            assert_eq!(post_json(&format!("{item}/render"), stale.clone()).0, 409);
            assert_eq!(write_json("DELETE", &item, stale).0, 409);
            let next = get_json(&item).1;
            assert_eq!(next["inputs"].as_array().unwrap().len(), 2);
            let answers = json!({"values":{"notes":"progress","audience":"review"},"revision":next["revision"]});
            let preview = post_json(&format!("{item}/render"), answers).1;
            assert_eq!(preview["rendered"], "Check progress for review.");
            assert!(!std::fs::read_to_string(&file).unwrap().contains("progress"));
            let deletion = json!({"revision":next["revision"]});
            assert_eq!(write_json("DELETE", &item, deletion).0, 200);
            assert!(!file.exists());
            assert_eq!(get_json(&item).0, 404);
        }).await.unwrap();
    }

    #[tokio::test]
    async fn personal_template_copy_protects_files_setup_secrets_and_owner_boundary() {
        let tmp = TempDir::new("copy");
        let home = tmp.path().to_path_buf();
        let mut locked = EvaConfig::default();
        locked.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let guarded = spawn_test_server(TemplatesState::with_test_home(
            Arc::new(locked),
            home.clone(),
        ))
        .await;
        let base = spawn_test_server(TemplatesState::with_test_home(
            Arc::new(EvaConfig::default()),
            home.clone(),
        ))
        .await;
        tokio::task::spawn_blocking(move || {
            let url = format!("{base}/api/local/templates");
            let src = format!("{url}/fix-failing-test");
            let source = get_json(&src).1;
            assert_eq!(source["editable"], false);
            let mut draft = json!({"kind":source["kind"],"prompt":source["prompt"],
                "title":"My test check","revision":source["revision"]});
            assert_eq!(
                post_json(&format!("{guarded}/api/local/templates"), draft.clone()).0,
                403
            );
            assert_eq!(write_json("PUT", &src, draft.clone()).0, 409);
            let delete = json!({"revision":source["revision"]});
            assert_eq!(write_json("DELETE", &src, delete).0, 409);
            let bad = format!("{}={}", "password", "example-for-test");
            for value in [bad, "protected:L$$".into()] {
                let body = json!({"kind":"chat","title":"Demo","prompt":value});
                let (code, error) = post_json(&url, body);
                assert_eq!(code, 400);
                assert!(!error.to_string().contains(&value));
            }
            let path_input =
                json!({"kind":"chat","title":"Demo","prompt":"Hello","path":"other.toml"});
            assert_eq!(post_json(&url, path_input).0, 400);
            assert!(!home.join("templates").exists());
            draft["copy_from"] = source["id"].clone();
            let copy = post_json(&url, draft).1;
            let id = copy["id"].as_str().unwrap();
            let copy_url = format!("{url}/{id}");
            let current = get_json(&copy_url).1;
            assert_eq!(current["needs"], source["needs"]);
            assert_eq!(current["inputs"], source["inputs"]);
            assert_eq!(current["editable"], true);
            let file = home.join("templates").join(format!("{id}.toml"));
            let manual = format!(
                "{}\n# A manual edit\n",
                std::fs::read_to_string(&file).unwrap()
            );
            std::fs::write(&file, &manual).unwrap();
            assert_eq!(get_json(&copy_url).1["editable"], false);
            let remove = json!({"revision":copy["revision"]});
            assert_eq!(write_json("DELETE", &copy_url, remove).0, 409);
            assert_eq!(std::fs::read_to_string(file).unwrap(), manual);
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn personal_template_writes_refuse_linked_directories() {
        let tmp = TempDir::new("links");
        let elsewhere = TempDir::new("elsewhere");
        std::os::unix::fs::symlink(elsewhere.path(), tmp.path().join("templates")).unwrap();
        let base = spawn_test_server(TemplatesState::with_test_home(
            Arc::new(EvaConfig::default()),
            tmp.path().to_path_buf(),
        ))
        .await;
        let (code, _) = tokio::task::spawn_blocking(move || {
            post_json(
                &format!("{base}/api/local/templates"),
                json!({"kind":"work","title":"Task","prompt":"Draft {task}."}),
            )
        })
        .await
        .unwrap();
        assert_eq!(code, 409);
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn list_filters_and_invalid_query_values() {
        let tmp = TempDir::new("list");
        let cfg = Arc::new(EvaConfig::default());
        let base = spawn_test_server(TemplatesState::with_test_home_and_cwd(
            cfg,
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        ))
        .await;

        let (all, chat_lvl, factory_kind, ready_true, ready_false, bad_lvl, bad_kind, bad_ready) =
            tokio::task::spawn_blocking(move || {
                (
                    get_json(&format!("{base}/api/local/templates")),
                    get_json(&format!("{base}/api/local/templates?level=chat")),
                    get_json(&format!("{base}/api/local/templates?kind=factory")),
                    get_json(&format!("{base}/api/local/templates?ready=true")),
                    get_json(&format!("{base}/api/local/templates?ready=false")),
                    get_json(&format!("{base}/api/local/templates?level=bogus")),
                    get_json(&format!("{base}/api/local/templates?kind=bogus")),
                    get_json(&format!("{base}/api/local/templates?ready=maybe")),
                )
            })
            .await
            .unwrap();

        assert_eq!(all.0, 200);
        let all_items = all.1["templates"].as_array().unwrap();
        let expected_builtin = eva_templates::bundled_templates().len();
        assert!(
            expected_builtin >= 19,
            "expected at least 19 built-in templates"
        );
        assert_eq!(
            all_items.len(),
            expected_builtin,
            "expected all built-in templates"
        );
        for item in all_items {
            assert_eq!(item["source"], "built_in");
            assert_eq!(item["overrides_built_in"], false);
            assert!(item["id"].is_string());
            assert!(item["title"].is_string());
            assert!(item["summary"].is_string());
            assert!(item["needs_status"].is_array());
            assert!(item["inputs"].is_array());
        }

        assert_eq!(chat_lvl.0, 200);
        let chat_items = chat_lvl.1["templates"].as_array().unwrap();
        assert!(!chat_items.is_empty());
        assert!(chat_items.iter().all(|t| t["level"] == "chat"));

        assert_eq!(factory_kind.0, 200);
        let factory_items = factory_kind.1["templates"].as_array().unwrap();
        assert!(!factory_items.is_empty());
        assert!(factory_items.iter().all(|t| t["kind"] == "factory"));

        assert_eq!(ready_true.0, 200);
        assert_eq!(ready_false.0, 200);
        let rt = ready_true.1["templates"].as_array().unwrap();
        let rf = ready_false.1["templates"].as_array().unwrap();
        assert!(rt.iter().all(|t| t["ready"] == true));
        assert!(rf.iter().all(|t| t["ready"] == false));
        assert_eq!(rt.len() + rf.len(), expected_builtin);
        assert_eq!(bad_lvl.0, 400);
        assert_eq!(bad_kind.0, 400);
        assert_eq!(bad_ready.0, 400);
    }

    #[tokio::test]
    async fn detail_and_render_endpoints_handle_valid_missing_and_not_found() {
        let tmp = TempDir::new("detail-render");
        let cfg = Arc::new(EvaConfig::default());
        let base = spawn_test_server(TemplatesState::with_test_home(
            cfg,
            tmp.path().to_path_buf(),
        ))
        .await;

        let (list_res, not_found_get, not_found_render) = tokio::task::spawn_blocking({
            let base = base.clone();
            move || {
                (
                    get_json(&format!("{base}/api/local/templates")),
                    get_json(&format!("{base}/api/local/templates/no-such-template")),
                    post_json(
                        &format!("{base}/api/local/templates/no-such-template/render"),
                        json!({ "values": {} }),
                    ),
                )
            }
        })
        .await
        .unwrap();

        assert_eq!(not_found_get.0, 404);
        assert_eq!(not_found_get.1["code"], "not_found");
        assert_eq!(not_found_render.0, 404);
        assert_eq!(not_found_render.1["code"], "not_found");

        // Pick a built-in template that has at least one required input.
        let with_req = list_res.1["templates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| {
                t["inputs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["required"] == true)
            })
            .expect("expected at least one built-in template with a required input");
        let tid = with_req["id"].as_str().unwrap().to_string();
        let req_inputs: Vec<String> = with_req["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["required"] == true)
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect();

        let mut values = serde_json::Map::new();
        for name in &req_inputs {
            values.insert(name.clone(), json!(format!("sample-{name}")));
        }

        let (detail, missing_render, ok_render) = tokio::task::spawn_blocking(move || {
            let d = get_json(&format!("{base}/api/local/templates/{tid}"));
            let m = post_json(
                &format!("{base}/api/local/templates/{tid}/render"),
                json!({ "values": {} }),
            );
            let ok = post_json(
                &format!("{base}/api/local/templates/{tid}/render"),
                json!({ "values": values }),
            );
            (d, m, ok)
        })
        .await
        .unwrap();

        assert_eq!(detail.0, 200);
        assert!(detail.1["prompt"].as_str().is_some());
        assert_eq!(detail.1["prompt"], detail.1["body"]);
        assert!(detail.1["inputs"].is_array());
        assert!(detail.1["needs_status"].is_array());
        assert!(detail.1["missing_needs"].is_array());
        assert!(detail.1["ready"].is_boolean());

        assert_eq!(missing_render.0, 400);
        assert_eq!(missing_render.1["code"], "missing_inputs");
        let missing_list: Vec<&str> = missing_render.1["missing_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for name in &req_inputs {
            assert!(
                missing_list.contains(&name.as_str()),
                "expected missing input {name}, got {missing_list:?}"
            );
        }

        assert_eq!(ok_render.0, 200);
        assert_eq!(ok_render.1["missing_inputs"], json!([]));
        let rendered = ok_render.1["rendered"].as_str().unwrap();
        for name in &req_inputs {
            assert!(
                rendered.contains(&format!("sample-{name}")),
                "expected rendered output to include sample-{name}; got: {rendered}"
            );
        }
    }

    #[tokio::test]
    async fn user_override_toml_marks_source_user_and_overrides_built_in() {
        let tmp = TempDir::new("override");
        let templates_dir = tmp.path().join("templates");
        std::fs::create_dir_all(&templates_dir).unwrap();

        // Discover the first built-in template id so the test is not fragile to id renames.
        let first_builtin_id = eva_templates::bundled_templates()
            .into_iter()
            .next()
            .expect("bundled templates exist")
            .id;

        let override_toml = format!(
            r#"id = "{first_builtin_id}"
title = "Custom Override Title"
description = "User override of built-in template"
kind = "chat"
level = "chat"
words = "Hello {{topic}}"

[[blanks]]
name = "topic"
question = "What topic?"
"#
        );
        std::fs::write(templates_dir.join("override.toml"), override_toml).unwrap();

        let custom_toml = r#"id = "custom-demo-note"
title = "Custom Demo Note"
description = "Brand new user template"
kind = "work"
level = "work"
words = "Write a note for {project}"

[[blanks]]
name = "project"
question = "Which project?"
default = "demo-repo"
"#;
        std::fs::write(templates_dir.join("custom.toml"), custom_toml).unwrap();

        let cfg = Arc::new(EvaConfig::default());
        let base = spawn_test_server(TemplatesState::with_test_home(
            cfg,
            tmp.path().to_path_buf(),
        ))
        .await;

        let id_clone = first_builtin_id.clone();
        let (list_res, detail_res, render_res) = tokio::task::spawn_blocking(move || {
            (
                get_json(&format!("{base}/api/local/templates")),
                get_json(&format!("{base}/api/local/templates/{id_clone}")),
                post_json(
                    &format!("{base}/api/local/templates/custom-demo-note/render"),
                    json!({ "values": {} }),
                ),
            )
        })
        .await
        .unwrap();

        assert_eq!(list_res.0, 200);
        let items = list_res.1["templates"].as_array().unwrap();
        let expected_builtin = eva_templates::bundled_templates().len();
        assert_eq!(
            items.len(),
            expected_builtin + 1,
            "all built-ins (1 overridden) + 1 new user template"
        );

        let overridden = items
            .iter()
            .find(|t| t["id"] == first_builtin_id)
            .expect("overridden template present");
        assert_eq!(overridden["title"], "Custom Override Title");
        assert_eq!(overridden["source"], "user");
        assert_eq!(overridden["overrides_built_in"], true);

        let custom = items
            .iter()
            .find(|t| t["id"] == "custom-demo-note")
            .expect("custom user template present");
        assert_eq!(custom["source"], "user");
        assert_eq!(custom["overrides_built_in"], false);

        assert_eq!(detail_res.0, 200);
        assert_eq!(detail_res.1["source"], "user");
        assert_eq!(detail_res.1["overrides_built_in"], true);
        assert_eq!(detail_res.1["prompt"], "Hello {topic}");

        // Default value fills automatically when values map is empty.
        assert_eq!(render_res.0, 200);
        assert_eq!(render_res.1["rendered"], "Write a note for demo-repo");
    }
}
