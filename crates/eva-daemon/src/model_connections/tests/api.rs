//! Exercise the real HTTP routes with the same in-memory provider and vault as the manager tests.
use super::*;

const OWNER: &str = "owner@example.com";
const SECOND: &str = "second@example.com";
const OTHER: &str = "visitor@example.com";

struct Api {
    url: String,
    client: ureq::Agent,
    accounts: Arc<Accounts>,
}

async fn exercise(test: impl FnOnce(Api) + Send + 'static) {
    let scratch = Scratch::new();
    let (mut accounts, fixture) = scratch.accounts(0);
    let cfg = &mut Arc::get_mut(&mut accounts).unwrap().cfg;
    Arc::get_mut(cfg).unwrap().server.cf_access_allowed_emails = vec![OWNER.into(), SECOND.into()];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/api/local/model-connections");
    let app = routes::<()>(accounts.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs(60))
        .build();
    let api = Api {
        url,
        client,
        accounts,
    };
    tokio::task::spawn_blocking(move || test(api))
        .await
        .unwrap();
    server.abort();
    assert_eq!(fixture.calls(), 0);
}

impl Api {
    #[track_caller]
    fn send(
        &self,
        user: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
        status: u16,
    ) -> Value {
        let req = self
            .client
            .request(method, &format!("{}{path}", self.url))
            .set("cf-access-authenticated-user-email", user);
        let result = match body {
            Some(data) => req.send_json(data),
            None => req.call(),
        };
        let res = match result {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("loopback request failed: {e}"),
        };
        assert_eq!(res.status(), status, "{method} {path}");
        assert_eq!(res.header("cache-control"), Some("no-store"));
        let text = res.into_string().unwrap();
        let lower = text.to_ascii_lowercase();
        let hidden = [A, B, MARKER, ENDPOINT, "api_key", "approved"];
        for marker in hidden.into_iter().chain([OWNER, SECOND, OTHER]) {
            assert!(
                !lower.contains(marker),
                "unexpected echo from {method} {path}"
            );
        }
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value.get("request_id").is_some(),
            path == "/authorize" && status == 200
        );
        if status != 200 {
            let code = match status {
                400 => "invalid_connection",
                403 => "forbidden",
                409 => "model_unavailable",
                410 => "authorization_expired",
                422 => "reconnect_required",
                _ => panic!("unhandled status"),
            };
            assert_eq!(value["code"], code);
            assert!(value["error"].is_string());
        }
        value
    }

    // Reject even empty extra fields before consuming a request or changing an account.
    fn exact(&self, method: &str, path: &str, body: Value) -> Value {
        self.send(OTHER, method, path, Some(body.clone()), 403);
        if body != json!({}) {
            self.send(OWNER, method, path, None, 400);
        }
        for field in ["label", "id", "api_key", "code", "request_id", "unknown"] {
            let mut bad = body.clone();
            if bad.as_object_mut().unwrap().remove(field).is_none() {
                bad[field] = json!("");
            }
            self.send(OWNER, method, path, Some(bad), 400);
        }
        for bad in [Value::Null, json!([])] {
            self.send(OWNER, method, path, Some(bad), 400);
        }
        self.send(OWNER, method, path, Some(body), 200)
    }
}

#[tokio::test]
async fn account_routes_keep_names_distinct_and_never_echo_keys() {
    exercise(|api| {
        api.send(OTHER, "GET", "", None, 403);
        let list = || api.send(OWNER, "GET", "", None, 200)["model_connections"].clone();
        assert_eq!(list(), json!([]));
        let add = |label: &str, key: &str| json!({"label":label,"api_key":key});
        api.send(OWNER, "POST", "", Some(add(A, A)), 400);
        let first = api.exact("POST", "", add("Öppet", A));
        let id = first["id"].as_str().unwrap();
        assert!(managed_id(id));
        let second = api.send(OWNER, "POST", "", Some(add("Ärenden", B)), 200);
        let other = second["id"].as_str().unwrap();
        assert_ne!(id, other);
        for duplicate in ["öPPET", " ärenden "] {
            api.send(OWNER, "POST", "", Some(add(duplicate, B)), 400);
        }
        let entries = list();
        let rows = entries.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (account, label) in [(id, "Öppet"), (other, "Ärenden")] {
            let row = rows.iter().find(|r| r["id"] == account).unwrap();
            assert_eq!(row["label"], label);
            assert_eq!(row["model"], MODEL);
            assert_eq!(row["ready"], true);
        }
        let reconnect = format!("/{id}/reconnect");
        let invalid = json!({"api_key":MARKER});
        api.send(OWNER, "POST", &reconnect, Some(invalid), 422);
        assert!(api.accounts.secret(id).unwrap() == A);
        let saved = api.exact("POST", &reconnect, json!({"api_key":B}));
        assert_eq!(saved["id"], id);
        assert!(api.accounts.secret(id).unwrap() == B);
        let check = format!("/{id}/check");
        assert_eq!(api.exact("POST", &check, json!({}))["ok"], true);
        assert_eq!(api.send(OWNER, "POST", &check, None, 200)["ok"], true);
        api.exact("DELETE", &format!("/{id}"), json!({}));
        api.send(OWNER, "POST", &check, None, 409);
        assert_eq!(list()[0]["id"], other);
        api.send(OWNER, "DELETE", &format!("/{other}"), None, 200);
        assert_eq!(list(), json!([]));
    })
    .await;
}

#[tokio::test]
async fn authorization_routes_bind_each_attempt_to_one_owner_and_one_use() {
    exercise(|api| {
        let begin = || {
            let start = api.exact("POST", "/authorize", json!({"label":"Demo"}));
            let id = start["request_id"].as_str().unwrap();
            let pending = api.accounts.pending.lock().unwrap();
            assert!(!start.to_string().contains(&pending[id].verifier));
            assert_eq!(start["expires_in"], EXPIRES.as_secs());
            id.to_owned()
        };
        let complete = |id: &str| json!({"request_id":id,"code":"approved"});
        let expired = begin();
        {
            let mut attempts = api.accounts.pending.lock().unwrap();
            attempts.get_mut(&expired).unwrap().at = Instant::now() - EXPIRES;
        }
        api.send(OWNER, "POST", "/complete", Some(complete(&expired)), 410);
        let cancelled = begin();
        let cancel = json!({"request_id":cancelled});
        api.send(SECOND, "POST", "/cancel", Some(cancel.clone()), 410);
        api.exact("POST", "/cancel", cancel);
        api.send(OWNER, "POST", "/complete", Some(complete(&cancelled)), 410);
        let active = complete(&begin());
        api.send(SECOND, "POST", "/complete", Some(active.clone()), 410);
        let saved = api.exact("POST", "/complete", active.clone());
        api.send(OWNER, "POST", "/complete", Some(active), 410);
        let id = saved["id"].as_str().unwrap();
        let renew = api.exact("POST", "/authorize", json!({"id":id}));
        let body = complete(renew["request_id"].as_str().unwrap());
        let owner = OWNER.to_ascii_uppercase();
        let updated = api.send(&owner, "POST", "/complete", Some(body), 200);
        assert_eq!(updated["id"], id);
        assert_eq!(api.accounts.generation(id).unwrap(), 2);
    })
    .await;
}

#[test]
fn legacy_sessions_and_profiles_keep_their_agent_default_on_reopen() {
    let scratch = Scratch::new();
    let path = scratch.0.join("eva.db");
    // Reconstruct the prior schema without keeping a second copy of its unrelated columns.
    let conn = EvaDb::open(path.clone()).unwrap().open_conn().unwrap();
    conn.execute_batch(
        "ALTER TABLE work_sessions DROP COLUMN model_connection;
         ALTER TABLE work_session_profiles DROP COLUMN model_connection;
         ALTER TABLE work_session_profiles DROP COLUMN agent_model;
         DROP TABLE model_connections;
         INSERT INTO work_sessions(id,project_id,cwd,harness,created_at,updated_at)
             VALUES ('demo','project','.','omp','1','1');
         INSERT INTO work_session_profiles(project_id,harness,updated_at)
             VALUES ('project','omp','1');",
    )
    .unwrap();
    drop(conn);
    for _ in 0..2 {
        let db = EvaDb::open(path.clone()).unwrap();
        let session = work_sessions::db_get_session(&db, "demo").unwrap().unwrap();
        let profile = work_sessions::db_get_profile(&db, "project")
            .unwrap()
            .unwrap();
        assert_eq!(session.harness, "omp");
        assert_eq!(profile.harness, "omp");
        assert!(session.model_connection.is_empty() && profile.model_connection.is_empty() && profile.agent_model.is_empty());
    }
}

#[tokio::test]
async fn pending_model_sign_in_keeps_a_new_preferred_profile() {
    exercise(|api| {
        let start = api.exact("POST", "/authorize", json!({
            "label":"Studio","model":"demo/coder","reasoning_effort":"auto","set_default":true
        }));
        let db = &api.accounts.db;
        // A separate owner picked a CLI profile while the browser was open.
        let conn = db.open_conn().unwrap();
        conn.execute_batch(
            "INSERT INTO agent_profiles(id,label,agent) VALUES('sample','Design','omp');
             INSERT INTO agent_choices(id,preferred) VALUES('sample',1);"
        ).unwrap();
        let complete = json!({"code":"approved","request_id":start["request_id"]});
        let result = api.exact("POST", "/complete", complete.clone());
        api.send(OWNER, "POST", "/complete", Some(complete), 410);
        assert_eq!(crate::agent_profiles::preferred_for(db, "omp").unwrap().as_deref(), Some("sample"));
        assert!(crate::local::read_default_provider_id(db).is_none());
        assert_eq!(result["defaults_changed"], true);
        let (key, saved) = api.accounts.current(result["id"].as_str().unwrap()).unwrap();
        assert!(key == A);
        assert_eq!(saved.model(), "demo/coder");
    }).await;
}

#[tokio::test]
async fn model_sign_in_binds_reviewed_effort_and_defaults_without_exposing_credentials() {
    exercise(|api| {
        let start = json!({"label":"Studio", "model":"demo/coder", "reasoning_effort":"max", "set_default":true});
        let mut bad = start.clone();
        bad["base_url"] = json!("https://example.com");
        api.send(OWNER, "POST", "/authorize", Some(bad), 400);
        for (k,v) in [("model","unsuitable?key"),("reasoning_effort","unbounded"),("label"," ")] {
            let mut bad = start.clone();
            bad[k] = json!(v);
            api.send(OWNER, "POST", "/authorize", Some(bad), 400);
        }
        let begin = |body: Value| {
            let response = api.exact("POST", "/authorize", body);
            assert!(!response["url"].as_str().unwrap().contains("Studio"));
            json!({"code":"approved","request_id":response["request_id"]})
        };
        let approved = begin(start.clone());
        let cancel = begin(start.clone());
        api.exact("POST","/cancel",json!({"request_id":cancel["request_id"]}));
        api.send(OWNER,"POST","/complete",Some(cancel),410);
        api.send(SECOND,"POST","/complete",Some(approved.clone()),410);
        let mut altered = approved.clone();
        altered["model"] = "demo/other".into();
        api.send(OWNER,"POST","/complete",Some(altered),400);
        assert!(crate::local::list_shared_providers(&api.accounts.db).is_empty());
        let saved = api.exact("POST","/complete",approved.clone());
        api.send(OWNER,"POST","/complete",Some(approved),410);
        let id=saved["id"].as_str().unwrap();
        assert!(id.starts_with("shared:"));
        let (key, rev) = api.accounts.current(id).unwrap();
        assert!(key==A);
        assert_eq!(rev.model(), "demo/coder");
        assert_eq!(rev.shared.unwrap().reasoning_effort, "max");
        let list = api.send(OWNER, "GET", "", None, 200);
        for agent in ["eva","omp","pi","freehand"] {
            assert_eq!(list["default_harnesses"][agent]["connection_id"],id);
        }
        api.send(OWNER,"POST","/authorize",Some(start.clone()),400);
        api.send(OWNER,"POST","",Some(json!({"label":"studio","api_key":B})),400);
        let other = begin(json!({"label":"Other","set_default":false,"model":"demo/other","reasoning_effort":"medium"}));
        let next=api.exact("POST","/complete",other);
        assert_ne!(saved["id"], next["id"]);
        let next_list = api.send(OWNER,"GET","",None,200);
        assert_eq!(next_list["model_connections"].as_array().unwrap().len(),2);
        assert_eq!(next_list["default_harnesses"]["omp"]["connection_id"],id);
        let conn=api.accounts.db.open_conn().unwrap();
        let data:String=conn.query_row("SELECT group_concat(value) FROM settings", [],|r|r.get(0)).unwrap();
        assert!(!data.contains(A) && !data.contains("approved"));
    }).await;
}
