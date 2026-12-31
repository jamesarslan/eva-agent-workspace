//! `/api/voice`: speech of a page becomes words for its message box. The page records and sends the
//! sound here in small pieces. The sound stays in memory and is dropped as soon as its words are
//! written down. Nothing of it, and no word of it, goes into a file or a log.
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, JsonRejection, QueryRejection};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as At, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Extension, Json, Router};
use eva_voice::both::{Both, Ready};
use eva_voice::engine::{Engine, Stop, Trouble};
use eva_voice::languages;
use eva_voice::tiny::{Packs, Tiny};

struct Installed(PathBuf);

impl Packs for Installed {
    fn open(&self, file: eva_voice::files::File) -> std::io::Result<Box<dyn std::io::Read>> {
        Ok(Box::new(std::fs::File::open(self.0.join(file.name))?))
    }
}

use eva_voice::take::NotTaken;
use eva_voice::whisper::Whisper;
use eva_voice::wire::{self, Code, Languages, Limits, NewTake, Refusal, SetupState, Status, Words};
use serde::Deserialize;

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::local::plugin_desktop::from_elsewhere;
use crate::phone_pair::computer_name;
use crate::terminal_api::verify_ws_origin;
use here::Here;
use machine::Machine;

mod here;
mod machine;
mod own;
mod setup;
mod takes;
#[cfg(test)]
mod tests;

/// What Eva saw of this computer is good for so long.
const FRESH: Duration = Duration::from_secs(10);
/// The same as long as nobody can write speech down. A server may start any moment, and somebody
/// may be waiting for it.
const NOTHING_YET: Duration = Duration::from_secs(2);
/// A page does not wait longer for a look.
const LOOK: Duration = Duration::from_millis(500);
/// An engine that answers within this time keeps up with speech.
const QUICK: Duration = Duration::from_secs(1);

/// Everything about speech that lives as long as Eva. The database handle carries it, like the
/// other things that every route shares.
#[derive(Clone)]
pub(crate) struct Desk {
    machine: Arc<dyn Machine>,
    tiny: Arc<Mutex<Option<Arc<Tiny>>>>,
    /// The last look, and the languages it was for.
    seen: Arc<Mutex<Option<(Instant, Vec<String>, Arc<Here>)>>>,
    /// One look at a time.
    looking: Arc<Mutex<()>>,
    /// Whisper, and the engine for English beside it.
    own: own::Own,
    english: own::Own,
    /// The engine for English did not start here. As long as Eva runs, whisper is offered instead.
    no_english: Arc<AtomicBool>,
    setup: setup::Jobs,
    takes: takes::Takes,
    /// How long the quickest request of the last take took.
    quickest: Arc<Mutex<Option<Duration>>>,
}

impl Default for Desk {
    fn default() -> Self {
        #[cfg(not(test))]
        let machine = machine::ThisComputer;
        #[cfg(test)]
        let machine = machine::Bare;
        Self::with(machine)
    }
}

impl Desk {
    fn with(machine: impl Machine + 'static) -> Self {
        Self {
            machine: Arc::new(machine), tiny: Arc::default(), seen: Arc::default(), looking: Arc::default(), own: Default::default(), english: Default::default(),
            no_english: Arc::default(), setup: Default::default(), takes: Default::default(), quickest: Arc::default(),
        }
    }

    /// Eva ends: so does her speech server, and a setup stops where it is.
    pub(crate) fn end(&self) {
        self.setup.cancel();
        self.takes.drop_all();
        self.own.stop();
        self.english.stop();
        *self.tiny.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// A speech server that an Eva before this one could not stop.
pub(crate) fn sweep(data: &Path) {
    own::sweep(data);
}

#[derive(Clone)]
struct Voice {
    // Set on the request clone only. Concurrent recordings can use different engines.
    tiny_only: bool,
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    data: PathBuf,
    desk: Desk,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route(wire::STATUS, get(status).delete(stop_engines))
        .route(wire::LANGUAGES, put(choose_languages))
        .route(wire::SETUP, post(set_up).delete(cancel_setup))
        .route(wire::TAKES, post(begin))
        .route(wire::TAKE, delete(cancel))
        .route(wire::SOUND, post(sound))
        .route(wire::END, post(end))
        .layer(DefaultBodyLimit::max(wire::PIECE))
        .with_state(Voice { tiny_only: false, cfg, data: db.data_dir(), desk: db.voice.clone(), db })
}

const FILE: &str = "voice.json";

impl Voice {
    fn url(&self) -> &str {
        &self.cfg.recordings.speech_url
    }

    /// What the person chose, or nothing.
    fn languages(&self) -> Vec<String> {
        let raw = std::fs::read(self.data.join(FILE)).unwrap_or_default();
        serde_json::from_slice::<Languages>(&raw).unwrap_or_default().languages
    }

    fn save(&self, chosen: &Languages) -> std::io::Result<()> {
        let new = self.data.join(format!("{FILE}.new"));
        std::fs::write(&new, serde_json::to_vec(chosen)?)?;
        std::fs::rename(&new, self.data.join(FILE))
    }

    /// What the person chose, else the languages of the page that asks.
    fn languages_for(&self, page: &Page) -> Vec<String> {
        let chosen = self.languages();
        let codes: Vec<String> = page.languages.split(',').map(str::to_string).collect();
        if chosen.is_empty() { languages::chosen(&codes, wire::MOST_LANGUAGES).unwrap_or_default() } else { chosen }
    }

    fn seen(&self, languages: &[String], fresh: bool) -> Option<Arc<Here>> {
        let seen = self.desk.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = |here: &Here| if here.ready() { FRESH } else { NOTHING_YET };
        seen.as_ref().filter(|(at, of, here)| !fresh || (of == languages && at.elapsed() < limit(here))).map(|(.., here)| here.clone())
    }

    /// Look at the computer, unless somebody did just now. `again` looks in any case.
    fn look_again(&self, languages: &[String], again: bool) -> Arc<Here> {
        let _one = self.desk.looking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(here) = self.seen(languages, true).filter(|_| !again) {
            return here;
        }
        let here = Arc::new(Here::look(&*self.desk.machine, &self.data, self.url(), languages, self.desk.no_english.load(Ordering::SeqCst)));
        *self.desk.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), languages.to_vec(), here.clone()));
        here
    }

    /// The computer as it was a moment ago. A look that takes longer goes on without the page, which
    /// then hears what was known before.
    async fn here(&self, languages: &[String]) -> Option<Arc<Here>> {
        match self.seen(languages, true) {
            Some(here) => Some(here),
            None => self.look_for_a_page(languages, false).await,
        }
    }

    async fn look_for_a_page(&self, languages: &[String], again: bool) -> Option<Arc<Here>> {
        let (me, of) = (self.clone(), languages.to_vec());
        let _ = tokio::time::timeout(LOOK, tokio::task::spawn_blocking(move || me.look_again(&of, again))).await;
        self.seen(languages, false)
    }

    /// The best engine that is here now. A server of Eva's own is started for it.
    fn engine(&self, languages: &[String], stop: &Stop) -> Result<Arc<dyn Engine>, Trouble> {
        let here = if self.tiny_only {
            Arc::new(Here { tiny: true, others: true, ..Here::default() })
        } else {
            self.look_again(languages, true)
        };
        if here.tiny {
            let mut slot = self.desk.tiny.lock().unwrap_or_else(PoisonError::into_inner);
            return Ok(slot.get_or_insert_with(|| Arc::new(Tiny::new(Arc::new(Installed(here::folder(&self.data)))))).clone());
        }
        if here.server {
            return Ok(Arc::new(Whisper::new(self.url())));
        }
        // With several languages somebody has to say which one it is, and whisper's server does.
        if let Some(english) = here.english.as_ref().filter(|_| here.only_english || here.own.is_some()) {
            let whisper = here.own.as_ref().map(|(own, _)| own.clone());
            return Both::warm(self.english(english.clone(), whisper.is_some()), self.whisper(whisper), here.only_english, stop)
                .map(|both| Arc::new(both) as Arc<dyn Engine>);
        }
        let own = here.own.as_ref().map(|(engine, _)| self.desk.own.up(engine, own::record(&self.data, own::WHISPER), stop));
        match (own, &here.cli) {
            (Some(Ok(server)), _) => Ok(Arc::new(server)),
            (Some(Err(Trouble::Stopped)), _) => Err(Trouble::Stopped),
            (_, Some(cli)) => Ok(Arc::new(cli.clone())),
            (Some(Err(trouble)), None) => Err(trouble),
            (None, None) => Err(Trouble::Away),
        }
    }

    fn whisper(&self, of: Option<own::Engine>) -> Ready {
        let (own, note) = (self.desk.own.clone(), own::record(&self.data, own::WHISPER));
        Box::new(move |stop| of.as_ref().map_or(Err(Trouble::Away), |of| own.up(of, note.clone(), stop)))
    }

    /// The engine for English. When it does not start, whisper writes, or the next press offers whisper.
    fn english(&self, of: own::Engine, whisper: bool) -> Ready {
        let (desk, note) = (self.desk.clone(), own::record(&self.data, own::ENGLISH));
        Box::new(move |stop| {
            if whisper {
                return desk.english.up_within(own::SOON, &of, note.clone(), stop);
            }
            desk.english.up(&of, note.clone(), stop).inspect_err(|trouble| {
                if *trouble != Trouble::Stopped {
                    desk.no_english.store(true, Ordering::SeqCst);
                    desk.seen.lock().unwrap_or_else(PoisonError::into_inner).take();
                }
            })
        })
    }

    async fn status(&self, may: bool, languages: &[String]) -> Status {
        let here = self.here(languages).await;
        let others = here.as_ref().is_some_and(|here| here.others);
        let slow = self.desk.quickest.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|took| took >= QUICK);
        let ready = here.as_ref().is_some_and(|here| here.ready());
        let mut setup = here.as_ref().and_then(|here| self.desk.setup.state(&self.data, here, may));
        if let Some(setup) = setup.as_mut().filter(|setup| !ready && setup.state == SetupState::Offer) {
            setup.why = away(self.url());
        }
        Status {
            ready,
            words: if here.is_some_and(|here| here.live()) && !slow { Words::Live } else { Words::End },
            computer: computer_name(),
            languages: self.languages(),
            knows: match ready || setup.is_some() {
                true if others => languages::known(),
                true => vec!["en".into()],
                false => Vec::new(),
            },
            setup,
            limits: Limits::default(),
        }
    }
}

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// The languages of the browser, for a person who chose none.
#[derive(Default, Deserialize)]
struct Page {
    #[serde(default, rename = "for")]
    languages: String,
}

/// A program is installed from this computer itself.
fn is_here(peer: Peer, headers: &HeaderMap) -> bool {
    !from_elsewhere(peer.map(|Extension(ConnectInfo(at))| at), headers)
}

/// Only a person who may use this Eva. A change comes from a page of this Eva or from a program,
/// never from a page of another address.
fn may(st: &Voice, headers: &HeaderMap, change: bool) -> Result<(), Response> {
    crate::check_cf_access(&st.cfg, headers).map_err(IntoResponse::into_response)?;
    if change && verify_ws_origin(headers).is_err() {
        let error = "The address of this page is not the one that reaches Eva. A proxy between them has to pass the Host header on.";
        return Err((StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": error, "code": "invalid_origin" }))).into_response());
    }
    Ok(())
}

/// What a person hears about the speech server that they named themselves and that is gone.
fn away(url: &str) -> String {
    let host = url.split("://").last().and_then(|rest| rest.split('/').next()).and_then(|host| host.rsplit('@').next()).unwrap_or_default();
    if host.is_empty() || url == crate::speech::SpeechConfig::default().speech_url {
        return String::new();
    }
    format!("The speech server at {host} does not answer.")
}

fn refuse(code: Code) -> Response {
    refuse_with(code, sentence(code), None)
}

fn refuse_with(code: Code, error: &str, next: Option<u64>) -> Response {
    let status = StatusCode::from_u16(code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(Refusal { error: error.into(), code, next })).into_response()
}

fn sentence(code: Code) -> &'static str {
    match code {
        Code::BadSound => "This is not sound that Eva can read.",
        Code::BadLanguages => "Choose one to five languages.",
        Code::NotHere => "Open Eva on the computer itself to set this up.",
        Code::NoTake => "This recording has ended.",
        Code::Gap => "A part of the sound is missing.",
        Code::NotReady => "Nothing here can write speech down now.",
        Code::SetupRunning => "The setup is still running.",
        Code::TooLong => "Ten minutes is the most in one go.",
        Code::Busy => "Eva is writing down other speech. Try again in a moment.",
        Code::Away => "The speech engine does not answer.",
        Code::Slow => "The speech engine took too long.",
    }
}

async fn status(State(st): State<Voice>, peer: Peer, page: Query<Page>, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, false) {
        return no;
    }
    let languages = st.languages_for(&page);
    let mut status = serde_json::json!(st.status(is_here(peer, &headers), &languages).await);
    status["tiny_default"] = serde_json::json!(st.seen(&languages, true).is_some_and(|here| here.tiny));
    status["tiny_installed"] = serde_json::json!(Here::tiny_installed(&st.data));
    Json(status).into_response()
}

async fn choose_languages(State(st): State<Voice>, headers: HeaderMap, body: Result<Json<Languages>, JsonRejection>) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    let chosen = body.ok().and_then(|Json(list)| languages::chosen(&list.languages, wire::MOST_LANGUAGES));
    let Some(languages) = chosen else { return refuse(Code::BadLanguages) };
    let chosen = Languages { languages };
    if st.save(&chosen).is_err() {
        let error = "Eva could not save your languages. Check the data folder.";
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": error }))).into_response();
    }
    // Other languages can need another model.
    st.look_for_a_page(&chosen.languages, true).await;
    Json(chosen).into_response()
}

async fn set_up(State(st): State<Voice>, peer: Peer, page: Query<Page>, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    if !is_here(peer, &headers) {
        return refuse_with(Code::NotHere, &format!("Open Eva on {} to set this up.", computer_name()), None);
    }
    let languages = st.languages_for(&page);
    if let Some(here) = st.here(&languages).await {
        st.desk.setup.start(&st, &here, &languages);
    }
    Json(st.status(true, &languages).await).into_response()
}

async fn cancel_setup(State(st): State<Voice>, peer: Peer, page: Query<Page>, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    st.desk.setup.cancel();
    Json(st.status(is_here(peer, &headers), &st.languages_for(&page)).await).into_response()
}

/// Stop Eva's own speech servers (`whisper-server` and `eva-ears`) and any running setup, so the
/// files in `<EVA_HOME>/speech` can be taken away cleanly.
async fn stop_engines(State(st): State<Voice>, peer: Peer, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    if !is_here(peer, &headers) {
        return refuse_with(Code::NotHere, &format!("Open Eva on {} to change speech.", computer_name()), None);
    }
    let desk = st.desk.clone();
    let _ = tokio::task::spawn_blocking(move || {
        desk.end();
        desk.seen.lock().unwrap_or_else(PoisonError::into_inner).take();
    })
    .await;
    eva_local::default_cache().invalidate_doctor();
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct EngineChoice {
    engine: Option<String>,
}

async fn begin(State(mut st): State<Voice>, Query(choice): Query<EngineChoice>, headers: HeaderMap, body: Result<Json<NewTake>, JsonRejection>) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    let Ok(Json(asked)) = body else { return refuse(Code::BadLanguages) };
    let Some(languages) = languages::chosen(&asked.languages, wire::MOST_LANGUAGES) else { return refuse(Code::BadLanguages) };
    let mut here = if let Some(engine) = choice.engine {
        if engine != "tiny" || !eva_voice::tiny::supports(&languages) {
            return refuse(Code::BadLanguages);
        }
        if !Here::tiny_installed(&st.data) {
            return refuse(Code::NotReady);
        }
        st.tiny_only = true;
        Some(Arc::new(Here { tiny: true, others: true, ..Here::default() }))
    } else {
        st.here(&languages).await
    };
    if !here.as_ref().is_some_and(|here| here.ready()) {
        here = st.look_for_a_page(&languages, true).await;
    }
    let Some(here) = here.filter(|here| here.ready()) else {
        return refuse(if st.desk.setup.running() { Code::SetupRunning } else { Code::NotReady });
    };
    let short = |hint: String| hint.chars().take(wire::HINT_LETTERS).collect();
    let about = NewTake { languages, hints: asked.hints.into_iter().take(wire::MOST_HINTS).map(short).collect() };
    match st.desk.takes.start(&st, &here, about) {
        Some(id) => Json(wire::Take { id }).into_response(),
        None => refuse(Code::Busy),
    }
}

async fn cancel(State(st): State<Voice>, At(id): At<String>, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    st.desk.takes.drop(&id);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct Piece {
    from: u64,
}

async fn sound(
    State(st): State<Voice>, At(id): At<String>, headers: HeaderMap, piece: Result<Query<Piece>, QueryRejection>, body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    let Some(running) = st.desk.takes.get(&id) else { return refuse(Code::NoTake) };
    let (Ok(Query(Piece { from })), Ok(sound)) = (piece, body) else { return refuse(Code::BadSound) };
    let mut take = running.take();
    let taken = take.sound(from, &sound);
    let progress = take.progress();
    drop(take);
    running.wake();
    match taken {
        Ok(()) => Json(progress).into_response(),
        Err(NotTaken::BadSound) => refuse(Code::BadSound),
        Err(NotTaken::Ended) => refuse(Code::NoTake),
        Err(NotTaken::TooLong) => refuse(Code::TooLong),
        Err(NotTaken::Gap(next)) => refuse_with(Code::Gap, sentence(Code::Gap), Some(next)),
    }
}

async fn end(State(st): State<Voice>, At(id): At<String>, headers: HeaderMap) -> Response {
    if let Err(no) = may(&st, &headers, true) {
        return no;
    }
    let Some(running) = st.desk.takes.get(&id) else { return refuse(Code::NoTake) };
    match running.end().await {
        // It stays for a moment, so that a page which lost the answer can ask again.
        Ok(said) => Json(said).into_response(),
        Err(Trouble::Slow) => {
            st.desk.takes.drop(&id);
            refuse(Code::Slow)
        }
        Err(Trouble::Stopped) => refuse(Code::NoTake),
        Err(Trouble::Away) => refuse(Code::Away),
        Err(Trouble::Unclear) => refuse_with(Code::Away, &Trouble::Unclear.to_string(), None),
    }
}
