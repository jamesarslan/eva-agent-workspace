//! Review a recurring Chat request without changing an existing agent.
//! A new assistant, its thread and the routine become visible in one commit.
use super::*;
use crate::custom_routines::{self as routines, days, RoutineInput, RoutineSchedule, ScheduleKind, SystemLocalClock};
use serde_json::Value;
pub(crate) mod muse;
mod suggest;
pub(crate) use suggest::suggest;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Request {
    thread_id: String,
    agent_id: String,
    new_name: String,
    role: String,
    style: Option<Style>,
    project: String,
    local_only: bool,
    dream: bool,
    dream_mode: dream::Mode,
    name: String,
    request: String,
    time: String,
    schedule: String,
    on: String,
    model: String,
    free_search: bool,
    confirm: bool,
    was: Option<Value>,
}

const CHANGED: &str = "The schedule or agent changed. Review it again before saving.";
const ACTIVE: &str = "Choose an active agent.";
const DUPLICATE: &str = "This agent already has a routine with that name. Open Routines to edit it.";
const MODEL: &str = "Choose an available Eva Native model for this routine.";

// A shared time is a reason to check, never proof that two tasks are the same.
fn at_time(db: &EvaDb, records: &[routines::CustomRoutineRecord], agent: &str, schedule: &RoutineSchedule) -> Vec<Value> {
    records.iter()
        .filter(|r| r.agent == agent && r.enabled && r.schedule == *schedule)
        .filter(|r| !db.secrets_vault.unsafe_for_memory(&r.name))
        .map(|r| json!({"id":r.id, "name":r.name, "enabled":true, "same_time":true}))
        .collect()
}

fn active(db: &EvaDb, id: &str) -> Result<db::DotProfile, String> {
    db.get_dot(id).map_err(|_| STORE)?.filter(|d| d.enabled).ok_or_else(|| ACTIVE.into())
}

fn already_named(c: &Connection, agent: &str, name: &str) -> Result<bool, String> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM custom_routines WHERE agent=?1 AND name=?2 COLLATE NOCASE)",
        params![agent, name],
        |r| r.get(0),
    )
    .map_err(|_| STORE.into())
}

fn source(db: &EvaDb, chat: &str, thread: &str) -> Result<db::DotProfile, String> {
    let dot = active(db, chat)?;
    if !thread.is_empty() {
        let saved = db
            .get_thread(thread)
            .map_err(|_| STORE)?
            .filter(|t| t.dot_id == chat && t.archived_at.is_none())
            .ok_or("Open an active chat with this agent.")?;
        if let Some(id) = saved.project_id {
            if crate::projects::get_project(db, &id).map_err(|_| STORE)?.is_none_or(|p| p.sandbox_enabled) {
                return Err("Open a chat outside the sandbox to schedule work.".into());
            }
        }
    }
    Ok(dot)
}

// A routine names a lane, but Chat addresses a shared provider by its connection.
fn chat_pin(db: &EvaDb, model: &str) -> Model {
    let Some(raw) = model.strip_prefix("lane:") else { return Model::default() };
    let mut pin = Model { engine: "harness".into(), ..Model::default() };
    let accounts = crate::local::shareable_providers(db);
    let account = |name| accounts.iter().find(|p| p.is_called(name));
    if let Some(p) = account(raw) {
        pin.profile = p.connection_id();
    } else if let Some((id, effort)) = raw.rsplit_once(':') {
        pin.effort = effort.into();
        if let Some(p) = account(id) {
            pin.profile = p.connection_id();
        } else {
            pin.model = format!("lane:{id}");
        }
    } else {
        pin.model = model.into();
    }
    pin
}

fn new_agent(db: &EvaDb, input: &Request) -> Result<Edit, String> {
    let edit = Edit {
        id: String::new(),
        revision: 0,
        name: input.new_name.trim().to_owned(),
        role: "Scheduled assistant".into(),
        instructions: String::new(),
        read_only: true,
        archived: false,
        confirm_full: false,
        memory: None,
        options: Options {
            model: chat_pin(db, &input.model),
            internet: input.free_search,
            disable_learning: true,
            style: Style::Concise,
            tools: Some(NativeScope { skills: vec![], servers: vec![], accounts: vec![] }),
            ..Options::default()
        },
    };
    validate(db, &edit)?;
    let handle = create_id(&edit.name);
    if db.list_dots().map_err(|_| STORE)?.iter().any(|d| d.id == handle || d.name.eq_ignore_ascii_case(&edit.name)) {
        return Err("Choose a different name or select the existing agent.".into());
    }
    Ok(edit)
}

/// A one-off assistant gets its own empty chat. No scheduled work, account
/// access, worker, tool grants or conversation history follows it.
fn assistant(cfg: &EvaConfig, db: &EvaDb, chat: &str, input: Request) -> Result<Value, String> {
    if !input.agent_id.is_empty() || input.request.trim().is_empty()
        || !input.time.is_empty() || !input.on.is_empty() || !input.name.is_empty()
    {
        return Err("Name a new assistant and describe its job without a schedule.".into());
    }
    let mut edit = new_agent(db, &input)?;
    edit.role = if input.role.trim().is_empty() {
        "Chat assistant".into()
    } else {
        input.role.trim().to_owned()
    };
    edit.instructions = input.request.trim().to_owned();
    edit.options.style = input.style.unwrap_or(Style::Concise);
    if input.local_only {
        if input.free_search {
            return Err("Turn off web access to keep this assistant local.".into());
        }
        let local = local_task::new_agent(cfg, db, json!({
            "name":edit.name, "instructions":edit.instructions, "local_task_model":edit.options.model
        }))?;
        edit.options = Options { style: edit.options.style, ..local.options };
    }
    edit.options.disable_learning = !input.dream;
    edit.options.hosted_dream = input.dream;
    edit.options.dream_mode = if input.dream { input.dream_mode } else { dream::Mode::Review };
    dream::check(cfg, db, &edit.options)?;
    let project = if input.project.is_empty() {
        None
    } else {
        let p = crate::projects::get_project(db, &input.project).map_err(|_| STORE)?
            .filter(|p| p.shown && p.folder_exists && !p.sandbox_enabled)
            .ok_or("Choose an available project outside the sandbox.")?;
        edit.options.project = p.id.clone();
        Some(p)
    };
    validate(db, &edit)?;
    let source = active(db, chat)?;
    let (lanes, purpose, _, _) = routes::routine_routes(cfg, db, &source, None, &input.model, false, false)
        .map_err(|_| MODEL)?;
    let model = lanes.iter().find(|l| l.enabled && l.matches_purpose(purpose)
        && !matches!(l.kind, eva_router::LaneKind::Cli { .. })).ok_or(MODEL)?;
    let preview = json!({
        "chat":chat, "thread_id":input.thread_id, "schedule":"manual",
        "agent":edit.name, "role":edit.role, "new_agent":true, "request":edit.instructions,
        "model":input.model,"model_label":if input.model.is_empty() { "Automatic".to_string() }
            else { db.secrets_vault.scrub_output(model.display_label(&model.id)) },
        "dream":input.dream, "dream_mode":edit.options.dream_mode, "style":edit.options.style, "local_only":edit.options.local_model_only,
        "project":project.as_ref().map(|p| json!({"id":p.id,"name":p.name,"folder":p.folder})),
        "web_available":edit.options.internet
    });
    if !input.confirm {
        return Ok(json!({"preview":preview}));
    }
    if input.was.as_ref() != Some(&preview) {
        return Err(CHANGED.into());
    }
    let mut c = db.open_conn().map_err(|_| STORE)?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
    // A rename, folder change or sandbox switch invalidates the review even
    // if it happens between resolving the project and opening this transaction.
    if let Some(p) = &project {
        let same: bool = t.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND name=?2 AND folder=?3 AND shown=1 AND sandbox_enabled=0)",
            params![p.id, p.name, p.folder], |row| row.get(0),
        ).map_err(|_| STORE)?;
        if !same {
            return Err(CHANGED.into());
        }
    }
    let id = write_agent(&t, edit, eva_worklevel::current_level(&db.data_dir()))?;
    let thread = uuid::Uuid::new_v4().to_string();
    t.execute(
        "INSERT INTO threads (id,dot_id,title,created_at,updated_at,project_id) VALUES (?1,?2,?3,?4,?4,?5)",
        params![thread, id, preview["agent"].as_str().unwrap_or_default(), db::now_iso(), project.map(|p| p.id)],
    ).map_err(|_| STORE)?;
    t.commit().map_err(|_| STORE)?;
    Ok(json!({"done":{"agent":{"id":id,"name":preview["agent"]},"thread_id":thread}}))
}

fn review(cfg: &EvaConfig, db: &EvaDb, chat: &str, input: Request) -> Result<Value, String> {
    let source = source(db, chat, &input.thread_id)?;
    let origin = routine_profile(db, chat, &[])?;
    let new = input.agent_id.is_empty();
    if new == input.new_name.trim().is_empty() {
        return Err("Choose an existing agent or name a new one.".into());
    }
    if [&input.name, &input.request, &input.model, &input.on].iter().any(|s| db.secrets_vault.unsafe_for_memory(s)) {
        return Err("Remove private keys and passwords from the request.".into());
    }
    if !input.model.is_empty()
        && (!input.model.starts_with("lane:") || crate::validate_chat_model(&input.model).as_ref() != Some(&input.model))
    {
        return Err(MODEL.into());
    }
    if input.schedule == "manual" {
        if input.free_search && !may_use_internet(origin.as_ref()) {
            return Err("Open a chat with web access first.".into());
        }
        return assistant(cfg, db, chat, input);
    }
    if !input.role.is_empty() || input.style.is_some() || !input.project.is_empty() || input.local_only || input.dream || input.dream_mode != dream::Mode::Review {
        return Err("Roles can only be set for new chat assistants.".into());
    }
    let edit = new.then(|| new_agent(db, &input)).transpose()?;
    let (dot, prefs) = match &edit {
        Some(e) => {
            (db::DotProfile { id: String::new(), name: e.name.clone(), capability: "read_only".into(), ..source.clone() }, None)
        }
        None => (active(db, &input.agent_id)?, routine_profile(db, &input.agent_id, &[])?),
    };
    if input.name.chars().any(char::is_control) || input.request.contains('\0') {
        return Err("Check the routine name and request.".into());
    }
    let kind = ScheduleKind::parse(&input.schedule)
        .filter(|k| matches!(k, ScheduleKind::Daily | ScheduleKind::Weekdays | ScheduleKind::Weekly))
        .ok_or("Choose daily, weekdays or weekly.")?;
    let (_, _, time) = routines::parse_hhmm(&input.time).ok_or("Choose a time in hours and minutes.")?;
    let schedule =
        RoutineSchedule { kind, time: Some(time), on: (!input.on.is_empty()).then_some(input.on), hours: None, when: None };
    // A new agent doesn't exist yet. Check the request against the active source
    // without any apps or browser access, then assign its new owner inside the transaction.
    let mut body = RoutineInput::of(&input.name, &input.request, if new { chat } else { &dot.id }, &schedule);
    body.model = Some(input.model.clone());
    body.free_search = Some(input.free_search);
    let clock = SystemLocalClock;
    let mut checked = routines::validate_input(db, &body, None).map_err(|e| e.message)?;
    routines::can_start(db, None, &mut checked.schedule, &clock)?;

    let mut blockers = Vec::new();
    if !cfg.routines.custom_enabled {
        blockers.push("Turn on routines on this computer.");
    }
    if routines::count_records(db).map_err(|_| STORE)? >= cfg.routines.max_custom {
        blockers.push("The routine limit has been reached. Remove an unused routine first.");
    }
    if !new && already_named(&db.open_conn().map_err(|_| STORE)?, &dot.id, &checked.name)? {
        blockers.push(DUPLICATE);
    }
    let internet = edit.as_ref().map_or_else(|| may_use_internet(prefs.as_ref()), |e| e.options.internet);
    let web = internet
        && if input.free_search {
            crate::web_search::free_search_available(cfg, db)
        } else {
            crate::web_search::tools(cfg, db).iter().any(|t| t.name() == "search_web")
        };
    if internet && !may_use_internet(origin.as_ref()) {
        blockers.push("Open a chat with web access before scheduling work for this agent.");
    } else if input.free_search && !web {
        blockers.push(if internet {
            "Allow free public sources in web search settings."
        } else {
            "Choose an agent with web access."
        });
    }

    let selected = routes::routine_routes(
        cfg,
        db,
        &dot,
        prefs.as_ref(),
        &input.model,
        !new && !input.free_search && may_ask_others(prefs.as_ref()),
        eva_helpers::Directives::parse(&checked.prompt).workers,
    );
    let mut models = Vec::new();
    let mut worker = None;
    let label = |l: &eva_router::Lane| db.secrets_vault.scrub_output(l.display_label(&l.id));
    if let Ok((lanes, purpose, team, helper)) = selected {
        let available = lanes
            .iter()
            .filter(|l| l.enabled && l.matches_purpose(purpose) && !matches!(l.kind, eva_router::LaneKind::Cli { .. }));
        for lane in available {
            if team && models.is_empty() {
                worker = helper.for_lane(Some(lane)).as_ref().map(label);
                if let Some(summary) = &mut worker {
                    for (key, selected) in &helper.routes {
                        summary.push_str(&format!(" · {key} → {}", label(selected)));
                    }
                }
            }
            let (category, _, _, _, model) = crate::model_catalog::classify_lane(lane);
            models.push(json!({
                "id":db.secrets_vault.scrub_output(&lane.id), "label":label(lane),
                "model":db.secrets_vault.scrub_output(&model), "category":category
            }));
        }
    }
    if models.is_empty()
        || input.model.is_empty() && prefs.as_ref().is_some_and(|p| p.has_own_model() && p.options.model.engine != "harness")
    {
        blockers.push(MODEL);
    }
    let concurrent = if new {
        Vec::new()
    } else {
        at_time(db, &routines::list_records(db).map_err(|_| STORE)?, &dot.id, &checked.schedule)
    };
    let preview = json!({
        "same_time":concurrent,
        "chat":chat, "thread_id":input.thread_id,
        "agent_id":dot.id, "agent":dot.name, "new_agent":new, "revision":prefs.as_ref().map(|p| p.revision),
        "name":checked.name, "request":checked.prompt, "time":checked.schedule.time,
        "schedule":checked.schedule.kind, "on":checked.schedule.on.as_deref().unwrap_or_default(),
        "next":days::upcoming(&checked.schedule, None, &clock),
        "model":input.model,"model_label":models.first().map(|m| &m["label"]), "models": models,
        "worker":worker, "free_search":input.free_search, "web_available":web, "blockers":blockers
    });
    if !input.confirm {
        return Ok(json!({"preview":preview}));
    }
    if input.was.as_ref() != Some(&preview) {
        return Err(CHANGED.into());
    }
    if let Some(why) = blockers.first() {
        return Err((*why).into());
    }

    let mut c = db.open_conn().map_err(|_| STORE)?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
    // Avoid holding the write lock while checking model availability. Recheck
    // the owner and capacity once concurrent saves can no longer get ahead.
    let still_current = |d: &db::DotProfile, p: Option<&Preferences>| -> Result<bool, String> {
        Ok(read(&t, &d.id)?.map(|p| p.revision) == p.map(|p| p.revision) && active(db, &d.id)?.updated_at == d.updated_at)
    };
    if !still_current(&source, origin.as_ref())?
        || !new && !still_current(&dot, prefs.as_ref())?
        || routines::count_records(db).map_err(|_| STORE)? >= cfg.routines.max_custom
    {
        return Err(CHANGED.into());
    }
    if let Some(edit) = edit {
        checked.agent = write_agent(&t, edit, eva_worklevel::current_level(&db.data_dir()))?;
    }
    if already_named(&t, &checked.agent, &checked.name)? {
        return Err(DUPLICATE.into());
    }
    let thread = uuid::Uuid::new_v4().to_string();
    let now = db::now_iso();
    t.execute(
        "INSERT INTO threads (id,dot_id,title,created_at,updated_at) VALUES (?1,?2,?3,?4,?4)",
        params![thread, checked.agent, checked.name, now],
    )
    .map_err(|_| STORE)?;
    let saved = routines::insert_routine(&t, thread, checked, &clock).map_err(|_| STORE)?;
    t.commit().map_err(|_| STORE)?;
    Ok(json!({"done":{
        "agent":{"id":saved.agent,"name":dot.name},
        "routine":{"id":saved.id,"name":saved.name,"thread_id":saved.thread_id}
    }}))
}

// Only a standalone read-only assistant may change its writing style here.
// Access, model, tools and workspace always come from the saved revision.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Personality {
    revision: i64,
    role: String,
    instructions: String,
    style: Style,
    dream: bool,
    #[serde(default)]
    dream_mode: dream::Mode,
}

fn revise(cfg: &EvaConfig, db: &EvaDb, id: &str, body: Personality) -> Result<String, String> {
    let dot = active(db, id)?;
    let prefs = load(db, id)?.ok_or(STALE)?;
    let mut options = prefs.options;
    if prefs.revision != body.revision || !prefs.custom || prefs.archived
        || dot.capability != "read_only" || options.full || !options.full_projects.is_empty()
        || options.screen != Screen::Off || options.tools.as_ref().is_none_or(|t|
            !t.skills.is_empty() || !t.servers.is_empty() || !t.accounts.is_empty())
    {
        return Err("Refresh Agents or use the full editor on the host computer.".into());
    }
    options.style = body.style;
    let changed = options.hosted_dream != body.dream || options.dream_mode != body.dream_mode;
    if changed { options.disable_learning = !body.dream; }
    options.hosted_dream = body.dream;
    options.dream_mode = if body.dream { body.dream_mode } else { dream::Mode::Review };
    if changed { dream::check(cfg, db, &options)?; }
    apply(db, Edit {
        id:id.into(), revision:body.revision, name:dot.name, role:body.role,
        instructions:body.instructions, read_only:true, archived:false, confirm_full:false,
        memory:None, options,
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum ProfileAction {
    Edit(Personality),
    Dream(dream::Change),
    Review(Review),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    review: bool,
    dismiss: Option<String>,
    undo: Option<i64>,
}

pub(crate) async fn personality(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(chat): axum::extract::Path<String>,
    Json(body): Json<ProfileAction>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !crate::asking_off::owner_here(&st.cfg, peer.clone(), &headers, &actor)
        && !crate::work_access::chat_owner(&st, peer, &headers, true).await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let result = match body {
        ProfileAction::Edit(body) => revise(&st.cfg, &st.db, &chat, body),
        ProfileAction::Dream(change) => dream::configure(&st.cfg, &st.db, &chat, change),
        ProfileAction::Review(review) => {
            if !review.review || (review.undo.is_some() && review.dismiss.is_some()) {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let result = suggestions::dreams(&st.db, &chat, review.dismiss).and_then(|mut data| {
                data["changes"] = json!(dream::history(&st.db, &chat, review.undo)?);
                Ok(data)
            });
            return match result {
                Ok(data) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(data)).into_response(),
                Err(message) => (StatusCode::CONFLICT, Json(json!({"error":message}))).into_response(),
            };
        }
    };
    match result {
        Ok(id) => {
            st.db.append_audit(&actor, "assistant_personality", &format!("agent={id}"));
            Json(json!({"ok":true})).into_response()
        }
        Err(message) => (StatusCode::CONFLICT, Json(json!({"error":message}))).into_response(),
    }
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(chat): axum::extract::Path<String>,
    body: Result<Json<Request>, JsonRejection>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !crate::asking_off::owner_here(&st.cfg, peer.clone(), &headers, &actor)
        && !crate::work_access::chat_owner(&st, peer, &headers, true).await
    {
        return (StatusCode::FORBIDDEN, Json(json!({"error":"Sign in as the hub owner or open Eva on the host computer."}))).into_response();
    }
    let Ok(Json(body)) = body else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"Check the routine details."}))).into_response();
    };
    let status = if body.confirm { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
    match tokio::task::spawn_blocking(move || {
        let value = review(&st.cfg, &st.db, &chat, body)?;
        if let Some(done) = value.get("done") {
            if let Some(routine) = done.get("routine") {
                st.db.append_audit(&actor, "schedule_from_chat",
                    &format!("agent={} routine={}", done["agent"]["id"], routine["id"]));
            } else {
                st.db.append_audit(&actor, "assistant_from_chat", &format!("agent={}", done["agent"]["id"]));
            }
        }
        Ok::<_, String>(value)
    })
    .await
    {
        Ok(Ok(value)) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Ok(Err(message)) => (status, Json(json!({"error":message}))).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":STORE}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn fixture() -> (tempfile::TempDir, EvaDb, EvaConfig) {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let cfg = toml::from_str(
            r#"
[web]
enabled = true
[[lanes]]
id = "brief"
label = "Local model"
kind = "openai"
base_url = "http://127.0.0.1:9/v1"
model = "demo"
"#,
        )
        .unwrap();
        (home, db, cfg)
    }

    pub(super) fn request() -> Request {
        Request {
            new_name: "News reader".into(),
            name: "Morning brief".into(),
            request: "Find the top three public headlines and cite the sources.".into(),
            model: "lane:brief".into(),
            free_search: true,
            time: "08:00".into(),
            schedule: "daily".into(),
            ..Request::default()
        }
    }

    #[test]
    fn work_assistant_opens_in_the_reviewed_project_with_its_own_style() {
        let (_home, db, cfg) = fixture();
        let folder = tempfile::tempdir().unwrap();
        let crate::projects::AddOutcome::Added(p) =
            crate::projects::add_project(&db, folder.path(), Some("Demo")).unwrap() else { panic!() };
        let draft = || Request {
            project: p.id.clone(), style: Some(Style::Teacher), local_only: true,
            schedule: "manual".into(), name: String::new(), time: String::new(),
            free_search: false, ..request()
        };
        let run = |input| review(&cfg, &db, "eva", input);
        let preview = run(draft()).unwrap()["preview"].clone();
        assert_eq!(preview["project"]["name"], "Demo");
        let save = || Request { was: Some(preview.clone()), confirm: true, ..draft() };
        assert!(run(Request { style: None, ..save() }).is_err());
        assert!(run(Request { project: String::new(), ..save() }).is_err());
        assert!(run(Request { model: String::new(), ..save() }).is_err());
        let done = run(save()).unwrap()["done"].clone();
        let thread = db.get_thread(done["thread_id"].as_str().unwrap()).unwrap().unwrap();
        let profile = routine_profile(&db, &thread.dot_id, &[]).unwrap().unwrap();
        assert_eq!(thread.project_id.as_ref(), Some(&p.id));
        assert_eq!(profile.options.project, p.id);
        assert_eq!(profile.options.style, Style::Teacher);
        assert!(profile.options.local_model_only);
        let change = || Personality {
            revision: profile.revision, role:"Coach".into(), instructions:"Use examples.".into(),
            style:Style::Friendly, dream:true, dream_mode:dream::Mode::Review,
        };
        assert!(revise(&cfg, &db, "eva", change()).is_err());
        revise(&cfg, &db, &thread.dot_id, change()).unwrap();
        assert!(revise(&cfg, &db, &thread.dot_id, change()).is_err());
        let profile = load(&db, &thread.dot_id).unwrap().unwrap();
        assert!(profile.options.local_model_only && profile.options.hosted_dream && !profile.options.disable_learning);
        assert_eq!(profile.options.project, p.id);
        assert_eq!(profile.options.style, Style::Friendly);
        let id = &thread.dot_id;
        let msg = db.append_message_in_thread(id, &thread.id, "assistant", "", "Updated").unwrap();
        let draft = suggestions::learned(&db, "fact", "Review".into(), "Review a short example.".into(), None).unwrap();
        assert_eq!(suggestions::publish_learned(&db, id, &p.id, msg.id, &[draft]).unwrap(), 1);
        let waiting = suggestions::dreams(&db, id, None).unwrap();
        let key = waiting["items"][0]["id"].as_str().unwrap();
        assert!(suggestions::dreams(&db, "eva", Some(key.into())).is_err());
        assert_eq!(suggestions::dreams(&db, id, Some(key.into())).unwrap()["items"], json!([]));
        assert!(!profile.options.internet);
    }

    #[test]
    fn assistant_needs_exact_review_and_creates_no_job() {
        let (_home, db, mut cfg) = fixture();
        cfg.routines.custom_enabled = false;
        let draft = || Request {
            name: String::new(), time: String::new(), schedule: "manual".into(), role: "Headline summaries".into(),
            free_search: false, ..request()
        };
        let run = |input| review(&cfg, &db, "eva", input);
        let preview = run(draft()).unwrap()["preview"].clone();
        let confirm = || Request { was: Some(preview.clone()), confirm:true, ..draft() };
        assert!(run(Request { request: "Something else".into(), ..confirm() }).is_err());
        assert!(run(Request { agent_id: "eva".into(), ..confirm() }).is_err());
        let done = run(confirm()).unwrap()["done"].clone();
        let id = done["agent"]["id"].as_str().unwrap();
        let dot = source(&db, id, done["thread_id"].as_str().unwrap()).unwrap();
        assert_eq!(dot.capability, "read_only");
        assert_eq!(dot.instructions, draft().request);
        assert_eq!(dot.role, draft().role);
        let profile = routine_profile(&db, id, &[]).unwrap().unwrap();
        assert!(!profile.options.internet && profile.options.disable_learning);
        assert_eq!(profile.options.model.model, "lane:brief");
        assert!(routines::list_records(&db).unwrap().is_empty());
        assert!(run(confirm()).is_err());
    }

    #[test]
    fn chat_suggests_one_suitable_owner_without_creating_or_scheduling_anything() {
        let (_home, db, cfg) = fixture();
        let text = "Summarize public headlines every morning";
        let schedule = routines::parse_draft(text, &SystemLocalClock).routine.schedule;
        let pick = |text| suggest(&db, text, &schedule, true);
        let mut offline = new_agent(&db, &request()).unwrap();
        offline.name = "Offline news".into();
        offline.options.internet = false;
        apply(&db, offline).unwrap();
        assert_eq!(pick(text), None);
        let mut edit = new_agent(&db, &request()).unwrap();
        edit.name = "Desk".into();
        edit.role = "News editor".into();
        let id = apply(&db, edit).unwrap();
        assert_eq!(pick(text).unwrap()["id"], id);
        assert!(pick("Check the daily report").is_none());
        let mut archive = new_agent(&db, &request()).unwrap();
        archive.id = apply(&db, new_agent(&db, &request()).unwrap()).unwrap();
        assert!(pick(text).is_none(), "equally good matches need a choice");
        assert_eq!(pick("Ask Desk to check news every day").unwrap()["id"], id);
        archive.revision = 1;
        archive.archived = true;
        apply(&db, archive).unwrap();
        assert_eq!(pick(text).unwrap()["id"], id);
        assert_eq!(routines::count_records(&db).unwrap(), 0);
        let existing = || Request {
            agent_id: id.clone(), new_name: String::new(), name: "Morning news".into(), ..request()
        };
        let preview = review(&cfg, &db, "eva", existing()).unwrap()["preview"].clone();
        let saved = review(&cfg, &db, "eva", Request { confirm: true, was: Some(preview), ..existing() }).unwrap();
        let result = pick(text).unwrap();
        assert_eq!(result["routine"], json!({
            "id":saved["done"]["routine"]["id"], "name":"Morning news","enabled":true,"same_time":true
        }));
        assert_eq!(routines::count_records(&db).unwrap(), 1);
    }

    #[test]
    fn chat_schedules_only_the_reviewed_request_and_a_read_only_assistant() {
        let (_home, db, cfg) = fixture();
        let preview = review(&cfg, &db, "eva", request()).unwrap()["preview"].clone();
        assert_eq!(preview["blockers"], json!([]));
        assert_eq!(preview["model_label"], "Local model");
        assert_eq!(preview["web_available"], true);
        assert!(preview["worker"].is_null() && preview["next"].as_array().unwrap().len() == 3);
        assert!(db.get_dot("agent-news-reader").unwrap().is_none());
        let approved = || Request { confirm: true, was: Some(preview.clone()), ..request() };
        let changed = Request { time: "09:00".into(), ..approved() };
        assert_eq!(review(&cfg, &db, "eva", changed).unwrap_err(), CHANGED);
        assert_eq!(routines::count_records(&db).unwrap(), 0);

        let done = review(&cfg, &db, "eva", approved()).unwrap();
        let id = done["done"]["agent"]["id"].as_str().unwrap();
        let saved = routines::list_records(&db).unwrap().pop().unwrap();
        assert_eq!(saved.agent, id);
        assert!(saved.free_search && saved.enabled && saved.plugins.is_empty() && saved.sites.is_empty());
        assert_eq!(saved.schedule.time.as_deref(), Some("08:00"));
        assert_eq!(saved.prompt, request().request);
        assert_eq!(saved.model, request().model);
        assert_eq!(db.get_thread(&saved.thread_id).unwrap().unwrap().dot_id, id);
        assert_eq!(active(&db, id).unwrap().capability, "read_only");
        let o = load(&db, id).unwrap().unwrap().options;
        assert!(o.internet && o.tools.is_some() && !o.shared_memory && !o.recall && !o.full);
        assert_eq!(o.model.model, "lane:brief");
        assert!(review(&cfg, &db, "eva", approved()).is_err());
        assert_eq!(routines::count_records(&db).unwrap(), 1);
    }

    #[test]
    fn scheduled_chat_preserves_the_selected_agents_settings_and_rejects_replays() {
        let (_home, db, cfg) = fixture();
        let id = apply(&db, new_agent(&db, &request()).unwrap()).unwrap();
        let existing = || Request {
            agent_id: id.clone(),
            new_name: String::new(),
            model: String::new(),
            schedule: "weekly".into(),
            on: "mon".into(),
            ..request()
        };
        let preview = review(&cfg, &db, "eva", existing()).unwrap()["preview"].clone();
        assert_eq!(preview["model_label"], "Local model");
        let approved = || Request { confirm: true, was: Some(preview.clone()), ..existing() };
        review(&cfg, &db, "eva", approved()).unwrap();
        assert!(review(&cfg, &db, "eva", approved()).is_err());
        assert_eq!(db.list_threads(&id, 10).unwrap().len(), 1);
        assert_eq!(load(&db, &id).unwrap().unwrap().revision, 1);
        let routine = routines::list_records(&db).unwrap().pop().unwrap();
        assert_eq!(routine.agent, id);
        assert_eq!(routine.schedule.on.as_deref(), Some("mon"));
        assert_eq!(routine.model, "");
        assert_eq!(routine.schedule.kind, ScheduleKind::Weekly);
    }

    #[test]
    fn scheduled_chat_refuses_unavailable_web_models_and_mismatched_threads() {
        let (_home, db, cfg) = fixture();
        let id = apply(&db, new_agent(&db, &Request { free_search: false, ..request() }).unwrap()).unwrap();
        let existing = || Request { agent_id: id.clone(), new_name: String::new(), schedule: "weekdays".into(), ..request() };
        let other = db.create_thread(&id, "Other").unwrap();
        assert!(review(&cfg, &db, "eva", Request { thread_id: other.id, ..existing() }).is_err());
        assert!(review(&cfg, &db, "eva", Request { agent_id: "missing".into(), ..existing() }).is_err());
        for body in [existing(), Request { model: "lane:missing".into(), free_search: false, ..existing() }] {
            let preview = review(&cfg, &db, "eva", body).unwrap()["preview"].clone();
            assert!(!preview["blockers"].as_array().unwrap().is_empty());
            assert_eq!(preview["web_available"], false);
        }
        let preview = review(&cfg, &db, "eva", existing()).unwrap()["preview"].clone();
        assert!(review(&cfg, &db, "eva", Request { confirm: true, was: Some(preview), ..existing() }).is_err());
        assert!(!load(&db, &id).unwrap().unwrap().options.internet);
        assert_eq!(routines::count_records(&db).unwrap(), 0);
    }

    #[test]
    fn preview_shows_a_preset_worker_only_when_the_routine_can_delegate() {
        use eva_helpers::presets::{update, Change, Preset};
        let (_home, db, mut cfg) = fixture();
        let mut second = cfg.lanes[0].clone();
        second.id = "helper".into();
        second.label = "Research worker".into();
        cfg.lanes.push(second);
        let preset = Preset { name: "daily".into(), primary: "brief".into(), worker: Some("helper".into()), routes: Default::default() };
        update(&db.data_dir(), Change::Add { preset }, |_| Ok(())).unwrap();
        update(&db.data_dir(), Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
        let preview = |free_search| {
            let item =
                Request { agent_id: "eva".into(), new_name: String::new(), model: String::new(), free_search, ..request() };
            review(&cfg, &db, "eva", item).unwrap()["preview"].clone()
        };
        assert_eq!(preview(false)["worker"], "Research worker");
        assert!(preview(true)["worker"].is_null());
    }

    #[test]
    fn failed_schedule_does_not_leave_an_agent_or_thread() {
        let (_home, db, cfg) = fixture();
        let preview = review(&cfg, &db, "eva", request()).unwrap()["preview"].clone();
        db.open_conn()
            .unwrap()
            .execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON custom_routines BEGIN SELECT RAISE(ABORT, 'fixture'); END;")
            .unwrap();
        let result = review(&cfg, &db, "eva", Request { confirm: true, was: Some(preview), ..request() });
        assert_eq!(result.unwrap_err(), STORE);
        assert!(db.get_dot("agent-news-reader").unwrap().is_none());
        assert!(db.list_threads("agent-news-reader", 10).unwrap().is_empty());
    }
}
