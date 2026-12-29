//! A session on this computer that somebody starts, writes to and answers from another place.
use super::{news, no, options, tickets};
use crate::asking_off::{Everything, Scope};
use crate::other_evas::answer::ACTOR;
use crate::other_evas::here::Here;
use crate::projects::{self, Home, Project};
use crate::work_sessions::{
    truncate_title, work_with, CreateWorkSessionRequest, HarnessKind, LiveWorkSession, TrustMode, NATIVE_CHAT_DEFAULT,
};
use eva_machines::other_eva::work::{No, Said, Started};
use eva_sessions::{Env, Found, OsEnv};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The two answers to a step that waits. Everything else is an answer to a question.
const ALLOW: &str = "allow";
const DENY: &str = "deny";
const LATER: &str = "later";

pub(super) struct New {
    pub harness: String,
    pub preset: Option<String>,
    pub model: Option<eva_machines::other_eva::work::models::Choice>,
    pub project: Option<String>,
    pub folder: Option<String>,
    pub prompt: String,
}

enum Place {
    Project(Project),
    Folder(PathBuf),
}

pub(super) async fn start(here: &Here, actor: &str, ticket: &str, new: New) -> Result<Started, No> {
    tickets::once(here, ticket, actor, true, async {
        let prompt = new.prompt.clone();
        let (at, by) = (here.clone(), actor.to_string());
        let request = tokio::task::spawn_blocking(move || prepare(&at, &by, new)).await.map_err(|_| No::Failed)??;
        launch(here, actor, ticket, request, &prompt).await
    })
    .await
}

/// Go on with an earlier session of a program here.
pub(super) async fn go_on(here: &Here, actor: &str, ticket: &str, id: &str, prompt: &str) -> Result<Started, No> {
    let (at, by, wanted) = (here.clone(), actor.to_string(), id.to_string());
    let found = tokio::task::spawn_blocking(move || match at.sessions.get_session(&wanted) {
        Ok(session) => Ok(Earlier::Own(session.id)),
        Err(_) => earlier(&at, &OsEnv, &by, &wanted),
    });
    match found.await.map_err(|_| No::Failed)?? {
        Earlier::Own(id) => {
            let said = say(here, actor, ticket, &id, prompt).await?;
            Ok(Started { session: id, number: said.number })
        }
        Earlier::Other(request) => {
            tickets::once(here, ticket, actor, true, launch(here, actor, ticket, *request, prompt)).await
        }
    }
}

pub(super) async fn say(here: &Here, actor: &str, ticket: &str, id: &str, text: &str) -> Result<Said, No> {
    let done = tickets::once(here, ticket, actor, false, async {
        let session = here.sessions.get_session(id).map_err(no)?;
        // The message would start it again.
        if !session.live && options::hidden(here, Path::new(&session.cwd))? {
            return Err(No::Gone);
        }
        asks_unless_free(here, actor, id);
        let done = Started { session: session.id, number: last_number(here, id)? };
        tickets::made(&here.db, ticket, &done)?;
        // It waits for its turn when the agent is still working.
        let ready = matches!(session.status.as_str(), "idle" | "done")
            || (session.status == "needs_you"
                && session.pending_approvals_count == 0
                && session.pending_questions_count == 0);
        let mode = if ready { "send" } else { "queue" };
        here.sessions.send_input(actor, id, mode, text, Some(ticket)).await.map_err(no)?;
        Ok(done)
    });
    done.await.map(|done| Said { number: done.number })
}

/// A session that another Eva started goes on without questions only as long as the owner's yes
/// comes with each message.
fn asks_unless_free(here: &Here, actor: &str, id: &str) {
    let scope = Scope::Work(id.into());
    let free = here.db.everything(&scope).is_some_and(|kept| kept.actor == ACTOR);
    if free && here.free_for(actor).is_none() && here.db.ask_again(&scope) {
        here.db.append_audit(actor, "asking_on", &format!("work/{id}"));
        here.sessions.asks_again(id);
    }
}

/// Answer a question, or allow or refuse a step. An agent never does the second: its tool refuses.
/// A yes counts only for a step that was shown there as a whole, because nobody can mean the rest.
pub(super) async fn reply(here: &Here, actor: &str, id: &str, request: &str, answer: &str) -> Result<(), No> {
    let live = here.sessions.get_live(id).ok_or(No::Gone)?;
    match waits(&live, request) {
        Some(Waits::Step) if answer == ALLOW && !shown_whole(here, &live, request) => Err(No::NotShown),
        // Later is an answer only to the question about a folder. The session refuses it elsewhere.
        Some(Waits::Step) if matches!(answer, ALLOW | DENY | LATER) => {
            here.sessions.decide_approval(actor, id, request, answer).await.map(drop).map_err(no)
        }
        Some(Waits::Question { secret: false }) => {
            let answer = json!({ "answer": answer });
            here.sessions.answer_question(actor, id, request, &answer).await.map(drop).map_err(no)
        }
        Some(_) => Err(No::Failed),
        None => Err(No::Gone),
    }
}

fn shown_whole(here: &Here, live: &LiveWorkSession, request: &str) -> bool {
    news::waiting(here, live).iter().any(|step| step.request == request && !step.cut)
}

enum Waits {
    Step,
    Question { secret: bool },
}

fn waits(live: &LiveWorkSession, request: &str) -> Option<Waits> {
    let (steps, questions, ..) = live.snapshot_details();
    if steps.iter().any(|step| step.request_id == request) {
        return Some(Waits::Step);
    }
    questions.iter().find(|q| q.request_id == request).map(|q| Waits::Question { secret: q.secret })
}

pub(super) fn last_number(here: &Here, id: &str) -> Result<u64, No> {
    let conn = here.db.open_conn().map_err(|_| No::Failed)?;
    let last = conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM work_session_events WHERE session_id=?1", [id], |r| r.get::<_, i64>(0));
    last.map(|last| last.max(0) as u64).map_err(|_| No::Failed)
}

/// Make the session, write down whose it is, and only then send the message.
async fn launch(here: &Here, actor: &str, ticket: &str, request: CreateWorkSessionRequest, prompt: &str) -> Result<Started, No> {
    let session = here.sessions.create_session(actor, request).await.map_err(no)?;
    let done = Started { number: last_number(here, &session.id)?, session: session.id };
    let sent = match tickets::made(&here.db, ticket, &done) {
        Ok(()) => here.sessions.send_input(actor, &done.session, "send", prompt, Some(ticket)).await.map(drop).map_err(no),
        Err(e) => Err(e),
    };
    if sent.is_err() {
        // The ticket is free again, so nothing of the first try may stay.
        let _ = here.sessions.end_session(actor, &done.session).await;
    }
    sent.map(|()| done)
}

fn prepare(here: &Here, actor: &str, new: New) -> Result<CreateWorkSessionRequest, No> {
    let kind = HarnessKind::parse(&new.harness).map_err(|_| No::NoProgram)?;
    if !options::installed(here, kind) {
        return Err(No::NoProgram);
    }
    let place = match (&new.project, &new.folder) {
        (Some(id), None) => Place::Project(shown(projects::get_project(&here.db, id)).ok_or(No::Gone)?),
        (None, Some(folder)) => below_home(here, folder)?,
        _ => return Err(No::NoFolder),
    };
    let mut request = usual(here, actor, kind, &new.prompt);
    let selected = new.model.map(|choice| {
        crate::local::menu::peer::pick(&here.cfg, &here.db, actor, &choice, Some(kind.as_str()))
    }).transpose()?;
    match kind {
        HarnessKind::Eva => native(here, actor, place, new.preset, selected, &mut request)?,
        _ => {
            at(place, &mut request);
            if let Some(pick) = selected {
                // A project may remember Advisor from another program.
                // It cannot be combined with the account just selected.
                if !pick.route.work.model_connection.is_empty() {
                    request.advisor = Some(false);
                }
                let (preset, model) = pick.work_fields();
                request.preset = Some(preset);
                request.agent_model = Some(model).filter(|m| !m.is_empty());
                request.model_connection = Some(pick.route.work.model_connection);
            } else if let Some(preset) = new.preset {
                if kind != HarnessKind::Omp {
                    return Err(No::NoModel);
                }
                (request.preset, request.model_connection) = (Some(preset), Some(String::new()));
            }
        }
    }
    Ok(request)
}

/// "Accept edits", or without questions when the owner allowed that to their other Evas here. Not
/// Smart: its judge goes by the words of the person, and what came from another computer is none for
/// it. What the project remembers for its own sessions stays as it is.
fn usual(here: &Here, actor: &str, kind: HarnessKind, prompt: &str) -> CreateWorkSessionRequest {
    let level = here.sessions.current_work_level();
    // The other programs keep their own questions, and Eva cannot answer those.
    let asks_eva = matches!(kind, HarnessKind::Eva | HarnessKind::Omp | HarnessKind::Acp(_));
    let everything = here.free_for(actor).filter(|_| asks_eva);
    let mode = if asks_eva { TrustMode::Edits } else { TrustMode::ExperiencedEngineer };
    CreateWorkSessionRequest {
        harness: Some(kind.as_str().into()),
        trust_mode: Some(mode.clamped_to(level).as_str().into()),
        title: Some(truncate_title(&here.db.secrets_vault.scrub_output(prompt), 60)),
        session_only: true,
        allow_everything: Everything(everything),
        ..Default::default()
    }
}

fn at(place: Place, request: &mut CreateWorkSessionRequest) {
    match place {
        Place::Project(project) => request.project_id = Some(project.id),
        Place::Folder(folder) => request.cwd = Some(folder.to_string_lossy().into_owned()),
    }
}

/// Eva Native works with files and commands only in a saved project, so the folder becomes one.
fn native(here: &Here, actor: &str, place: Place, preset: Option<String>, selected: Option<crate::local::menu::Pick>, request: &mut CreateWorkSessionRequest) -> Result<(), No> {
    use crate::local::menu::named;
    let (preset, model) = match (selected, preset) {
        (Some(pick), _) => pick.work_fields(),
        (None, None) => (NATIVE_CHAT_DEFAULT.to_string(), String::new()),
        (None, Some(name)) => {
            let row = super::options::model(here, &name).ok_or(No::NoModel)?;
            named::work_choice(&here.cfg, &here.db, actor, (&row.account, &row.model), "").map_err(|_| No::NoModel)?
        }
    };
    // She does not work in the sandbox of the system.
    let around = match &place {
        Place::Project(project) => vec![project.clone()],
        Place::Folder(folder) => projects::projects_around(&here.db, folder).map_err(|_| No::Failed)?,
    };
    if around.iter().any(|project| project.sandbox_enabled) {
        return Err(No::Sandbox);
    }
    let project = match place {
        Place::Project(project) => project,
        Place::Folder(folder) => match projects::add_project(&here.db, &folder, None).map_err(|_| No::Failed)? {
            projects::AddOutcome::Added(project) | projects::AddOutcome::AlreadyAdded(project) => project,
        },
    };
    *request = CreateWorkSessionRequest {
        native_tools: true,
        project_id: Some(project.id),
        preset: Some(preset),
        agent_model: Some(model).filter(|model| !model.is_empty()),
        model_connection: Some(String::new()),
        advisor: Some(false),
        worktree: Some(false),
        ..std::mem::take(request)
    };
    Ok(())
}

/// A project that the owner hides here is not there for anybody else.
fn shown(project: Result<Option<Project>, String>) -> Option<Project> {
    project.ok().flatten().filter(|p| p.shown && p.folder_exists)
}

fn below_home(here: &Here, folder: &str) -> Result<Place, No> {
    let home: &Home = &here.home;
    let folder = projects::resolve_in_home(folder, home).map_err(|_| No::NoFolder)?;
    projects::check_project_folder(&folder, home, &here.db.data_dir()).map_err(|_| No::NoFolder)?;
    // A folder inside a project is as hidden as the project. Its sandbox comes with the session.
    if options::hidden(here, &folder)? {
        return Err(No::NoFolder);
    }
    match projects::project_by_folder(&here.db, &folder.to_string_lossy()).map_err(|_| No::Failed)? {
        // With its own settings, such as the sandbox.
        Some(project) => shown(Ok(Some(project))).map(Place::Project).ok_or(No::NoFolder),
        None => Ok(Place::Folder(folder)),
    }
}

enum Earlier {
    /// Eva has it as a Work session already. Two programs must not write one conversation.
    Own(String),
    Other(Box<CreateWorkSessionRequest>),
}

fn earlier(here: &Here, env: &dyn Env, actor: &str, id: &str) -> Result<Earlier, No> {
    let found = eva_sessions::one(env, id).ok_or(No::Gone)?;
    if let Some(own) = in_work(here, &found.session.session)? {
        return Ok(Earlier::Own(own));
    }
    let before = crate::sessions_api::Before::of(env, &found);
    resumed(here, actor, found).map(|request| Earlier::Other(Box::new(CreateWorkSessionRequest { before, ..request })))
}

fn in_work(here: &Here, conversation: &str) -> Result<Option<String>, No> {
    let conn = here.db.open_conn().map_err(|_| No::Failed)?;
    work_with(&conn, conversation).map_err(|_| No::Failed)
}

fn resumed(here: &Here, actor: &str, found: Found) -> Result<CreateWorkSessionRequest, No> {
    if found.running {
        return Err(No::StillOpen);
    }
    let kind = [HarnessKind::Omp, HarnessKind::Claude, HarnessKind::Codex].into_iter().find(|kind| kind.label() == found.session.harness);
    let kind = kind.filter(|kind| options::installed(here, *kind)).ok_or(No::NoProgram)?;
    let known = shown(projects::project_by_folder(&here.db, &found.folder));
    let place = known.map_or_else(|| below_home(here, &found.folder), |project| Ok(Place::Project(project)))?;
    let mut request = usual(here, actor, kind, &found.session.title);
    at(place, &mut request);
    Ok(CreateWorkSessionRequest {
        resume_session_id: Some(found.session.session),
        preset: Some(String::new()),
        model_connection: Some(String::new()),
        advisor: Some(false),
        worktree: Some(false),
        ..request
    })
}
