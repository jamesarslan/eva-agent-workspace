//! Eva's own sign-in to ChatGPT for the page and the terminal: the accounts, signing in and out,
//! and the models of the plan. No answer here holds a token.
//!
//! A remote browser can return its one-time address through the owner's open sign-in.
//! The address is parsed in memory, never requested, saved, logged or echoed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::{ConnectInfo, Query};
use axum::Extension;
use eva_local::LocalError;
use eva_signin_openai::{Trouble, CONTINUE, MANAGE_USAGE, USING_PLAN, WELCOME};
use eva_turns::plan;

use super::*;

/// How long Eva waits for the person.
const LONGEST: Duration = Duration::from_secs(600);

/// The sign-in that waits now. A new one takes the place of an older one.
#[derive(Clone, Default)]
struct Now(Arc<Mutex<Option<Waits>>>);

struct Waits {
    id: String,
    actor: String,
    stop: Arc<AtomicBool>,
    manual: Option<eva_signin_openai::ReturnLink>,
    result: Option<Value>,
}

impl Now {
    fn set(&self, next: Option<Waits>) {
        let before = std::mem::replace(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()), next);
        if let Some(before) = before {
            before.stop.store(true, Ordering::Release);
        }
    }

    fn with<T>(&self, id: &str, actor: &str, read: impl FnOnce(&mut Waits) -> T) -> Option<T> {
        let mut now = self.0.lock().unwrap_or_else(|p| p.into_inner());
        now.as_mut().filter(|w| w.id == id && w.actor == actor).map(read)
    }
}

pub(super) fn routes() -> Router<LocalState> {
    Router::new()
        .route("/api/local/chatgpt", get(accounts))
        .route("/api/local/chatgpt/models", get(models))
        .route("/api/local/chatgpt/sign-in", post(start))
        .route("/api/local/chatgpt/sign-in/{id}", get(look).delete(stop))
        .route("/api/local/chatgpt/sign-out", post(sign_out))
        .layer(axum::extract::DefaultBodyLimit::max(1024))
        .route("/api/local/chatgpt/sign-in/{id}/return", post(complete)
            .layer(axum::extract::DefaultBodyLimit::max(16 * 1024)))
        .layer(Extension(Now::default()))
}

type Outcome = Result<Value, LocalError>;

async fn answer(state: LocalState, headers: HeaderMap, work: impl FnOnce(&EvaDb, &str) -> Outcome + Send + 'static) -> Response {
    let actor = match owner(&state.cfg, &headers) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    // It reads files, waits for locks and uses the network.
    let done = tokio::task::spawn_blocking(move || {
        let db = state.db.clone().ok_or_else(|| LocalError::BadRequest("This Eva has no data folder for a sign-in.".into()))?;
        work(&db, &actor)
    });
    let mut response = match done.await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Eva could not finish this. Try again."),
    };
    response.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    response
}

fn said(trouble: Trouble) -> LocalError {
    LocalError::BadRequest(trouble.to_string())
}

fn own_id(name: &str) -> Result<&str, LocalError> {
    plan::id(name).ok_or_else(|| said(Trouble::UnknownAccount))
}

fn shown(account: &eva_signin_openai::Account) -> Value {
    json!({
        "id": plan::name(&account.id), "label": account.label, "signed_in": account.signed_in, "uses_plan": account.uses_plan,
        "ready": account.signed_in && account.uses_plan,
    })
}

async fn accounts(State(state): State<LocalState>, headers: HeaderMap) -> Response {
    answer(state, headers, |db, _| {
        let accounts = plan::accounts(&db.data_dir()).list().map_err(said)?;
        Ok(json!({
            "accounts": accounts.iter().map(shown).collect::<Vec<_>>(),
            "button": CONTINUE, "using": USING_PLAN, "manage": MANAGE_USAGE,
        }))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Which {
    account: String,
    #[serde(default)]
    again: bool,
}

/// The models of one account, each with the way it takes and what a chat needs to use it.
async fn models(State(state): State<LocalState>, headers: HeaderMap, Query(which): Query<Which>) -> Response {
    answer(state, headers, move |db, _| {
        let models = plan::models(&db.data_dir(), own_id(&which.account)?, which.again).map_err(said)?;
        let rows = models.iter().map(|model| json!({
            "id": model.id, "label": model.label, "efforts": model.efforts, "default_effort": model.default_effort,
            "context": model.context, "images": model.images,
            "lane": format!("lane:{}/{}", which.account, model.id),
        }));
        Ok(json!({"account": which.account, "using": USING_PLAN, "manage": MANAGE_USAGE, "models": rows.collect::<Vec<_>>()}))
    }).await
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
    /// A saved account that signs in again. Without it this is a new one.
    #[serde(default)]
    account: Option<String>,
    /// Ask once more for the use of the plan, when the person said no before.
    #[serde(default)]
    turn_on: bool,
}

async fn start(
    State(state): State<LocalState>, peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>, headers: HeaderMap,
    Extension(now): Extension<Now>, Json(what): Json<Begin>,
) -> Response {
    let here = plugin_desktop::same_computer(peer.map(|Extension(ConnectInfo(addr))| addr), &headers);
    answer(state, headers, move |db, actor| {
        let dir = db.data_dir();
        let account = what.account.as_deref().map(own_id).transpose()?;
        let mut waiting = plan::accounts(&dir).begin(account, what.turn_on).map_err(said)?;
        let (open, port) = (waiting.address().to_string(), waiting.port());
        let (id, end) = (uuid::Uuid::new_v4().simple().to_string(), Arc::new(AtomicBool::new(false)));
        let manual = Some(waiting.return_link());
        now.set(Some(Waits { id: id.clone(), actor: actor.into(), stop: Arc::clone(&end), manual, result: None }));
        let (db, actor, mine) = (db.clone(), actor.to_string(), id.clone());
        std::thread::spawn(move || {
            let result = match waiting.finish(LONGEST, &end) {
                Ok(signed) => {
                    plan::forget(&dir, &signed.account.id);
                    db.append_audit(&actor, "chatgpt_sign_in", &format!("account={}", plan::name(&signed.account.id)));
                    // The lists of models show them from now on.
                    let models = signed.account.uses_plan.then(|| plan::models(&dir, &signed.account.id, true));
                    let problem = models.and_then(Result::err).map(|trouble| trouble.to_string());
                    json!({"ok": true, "account": shown(&signed.account), "welcome": signed.first.then_some(WELCOME), "manage": MANAGE_USAGE, "models_problem": problem})
                }
                Err(trouble) => json!({"ok": false, "problem": trouble.to_string()}),
            };
            now.with(&mine, &actor, |waits| {
                waits.manual = None;
                waits.result = Some(result);
            });
        });
        Ok(json!({"id": id, "open": open, "port": port, "minutes": LONGEST.as_secs() / 60, "paste_return": true, "elsewhere": (!here).then(|| elsewhere(port))}))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserReturn {
    link: String,
}

async fn complete(
    State(state): State<LocalState>, headers: HeaderMap, Extension(now): Extension<Now>, AxumPath(id): AxumPath<String>,
    data: Result<Json<BrowserReturn>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // Never return a decoder error containing a pasted value.
    answer(state, headers, move |_, actor| {
        let invalid = || LocalError::BadRequest("That address does not match this sign-in. Copy the full return address from the latest tab.".into());
        let Json(input) = data.map_err(|_| invalid())?;
        let accepted = now.with(&id, actor, |w| {
            if w.manual.as_mut().is_some_and(|link| link.submit(&input.link)) {
                w.manual = None;
                true
            } else {
                false
            }
        });
        if accepted != Some(true) {
            return Err(invalid());
        }
        Ok(json!({"waiting": true}))
    }).await
}

/// What a person does whose browser runs on another computer than Eva.
fn elsewhere(port: u16) -> String {
    format!(
        "Open this page in a browser on the computer where Eva runs. From another computer, first run there: \
         ssh -L {port}:127.0.0.1:{port} and the name of Eva's computer. Then open the page there while that connection is open."
    )
}

async fn look(State(state): State<LocalState>, headers: HeaderMap, Extension(now): Extension<Now>, AxumPath(id): AxumPath<String>) -> Response {
    answer(state, headers, move |_, actor| {
        let gone = || LocalError::BadRequest("Eva no longer waits for this sign-in. Start again.".into());
        let result = now.with(&id, actor, |w| w.result.clone()).ok_or_else(gone)?;
        Ok(json!({"waiting": result.is_none(), "result": result}))
    }).await
}

async fn stop(State(state): State<LocalState>, headers: HeaderMap, Extension(now): Extension<Now>, AxumPath(id): AxumPath<String>) -> Response {
    answer(state, headers, move |_, actor| {
        let mut active = now.0.lock().unwrap_or_else(|e| e.into_inner());
        if active.as_ref().is_some_and(|w| w.id == id && w.actor == actor) {
            if let Some(old) = active.take() {
                old.stop.store(true, Ordering::Release);
            }
        }
        Ok(json!({"ok": true}))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Out {
    account: String,
    /// Forget the account too, and not only its token.
    #[serde(default)]
    remove: bool,
}

async fn sign_out(State(state): State<LocalState>, headers: HeaderMap, Json(out): Json<Out>) -> Response {
    answer(state, headers, move |db, actor| {
        let (dir, id) = (db.data_dir(), own_id(&out.account)?);
        let accounts = plan::accounts(&dir);
        let done = if out.remove { accounts.remove(id) } else { accounts.sign_out(id) }.map_err(said)?;
        plan::forget(&dir, id);
        db.append_audit(actor, "chatgpt_sign_out", &format!("account={}", out.account));
        Ok(json!({"ok": true, "says": done.sentence()}))
    }).await
}

#[cfg(test)]
mod tests;
