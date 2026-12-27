//! A ChatGPT plan with Eva's own sign-in (`eva-signin-openai`) as the model of a turn.
//!
//! A sign-in is called `cg_<its ID>` wherever Eva also names those of Codex. A lane names the model
//! after it: `cg_<ID>/<model>`, or `cg_<ID>` for the first model that OpenAI lists.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eva_endpoints::ModelFacts;
use eva_harness::HarnessError;
use eva_model_api::Tokens;
use eva_router::{Lane, LaneKind, LaneLimits};
pub use eva_signin_openai as sign_in;
use eva_signin_openai::{Account, Accounts, PlanModel, Trouble, FOLDER};

use crate::facts::{learn_facts, listed_models};
use crate::lane_model::LaneModelError;

/// What the name of such a sign-in begins with.
const PREFIX: &str = "cg_";
/// How long a list of models counts. A plan can get another one any day.
const FRESH: Duration = Duration::from_secs(60 * 60);
/// OpenAI is not asked again with every message when it gave no list.
const AGAIN: Duration = Duration::from_secs(60);

/// What OpenAI said when it was asked for the models of an account.
type Listed = Result<Vec<PlanModel>, Trouble>;

#[derive(Default)]
struct Open {
    /// One for each folder: it holds what the disk did not take.
    folders: BTreeMap<PathBuf, Arc<Accounts>>,
    /// When a list was asked for, and whether it came.
    lists: BTreeMap<(PathBuf, String), (Instant, Listed)>,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open() -> MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Eva's own ChatGPT sign-ins below this data folder.
pub fn accounts(data_dir: &Path) -> Arc<Accounts> {
    in_folder(&data_dir.join(FOLDER))
}

/// Use these sign-ins for this data folder. Tests bring a made-up provider in this way.
pub fn use_accounts(data_dir: &Path, accounts: Arc<Accounts>) {
    open().get_or_insert_with(Open::default).folders.insert(data_dir.join(FOLDER), accounts);
}

fn in_folder(folder: &Path) -> Arc<Accounts> {
    let mut open = open();
    let folders = &mut open.get_or_insert_with(Open::default).folders;
    Arc::clone(folders.entry(folder.to_path_buf()).or_insert_with(|| Accounts::new(folder, provider())))
}

/// OpenAI. A build for tests can name a made-up provider on this computer, and no other address.
fn provider() -> sign_in::Place {
    #[cfg(debug_assertions)]
    if let Some(place) = std::env::var("EVA_MADE_UP_CHATGPT").ok().and_then(|address| sign_in::Place::made_up(&address)) {
        return place;
    }
    sign_in::Place::openai()
}

/// The name of the sign-in `id` in a lane and in the menus.
pub fn name(id: &str) -> String {
    format!("{PREFIX}{id}")
}

/// The ID behind such a name, when it can be one.
pub fn id(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX).filter(|id| id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The accounts that can answer now.
pub fn ready(data_dir: &Path) -> Vec<Account> {
    let accounts = accounts(data_dir).list().unwrap_or_default();
    accounts.into_iter().filter(|account| account.signed_in && account.uses_plan).collect()
}

/// The lane of `account` with `model`, or with the first one that OpenAI lists.
pub fn lane(data_dir: &Path, account: &Account, model: &str) -> Lane {
    let own = name(&account.id);
    Lane {
        id: if model.is_empty() { own } else { format!("{own}/{model}") },
        label: if model.is_empty() { format!("ChatGPT ({})", account.label) } else { format!("{model} ({})", account.label) },
        enabled: true,
        kind: LaneKind::ChatGpt {
            folder: data_dir.join(FOLDER).to_string_lossy().into_owned(),
            account: account.id.clone(),
            model: model.to_owned(),
        },
        purposes: Vec::new(),
        limits: LaneLimits { timeout_secs: 180, ..Default::default() },
        read_only: false,
    }
}

/// Where the facts about the models of this plan are kept. Another plan can have other ones, and
/// none of them is what the same model is for a key.
pub fn place(account: &str) -> String {
    format!("chatgpt/{account}")
}

/// The names of the models in the last list of this account. This asks nobody.
pub fn listed(account: &str) -> Vec<String> {
    listed_models(&place(account))
}

/// The models of an account, in OpenAI's own order. OpenAI is asked when the last list is an hour
/// old, or when `again` says so.
pub fn models(data_dir: &Path, account: &str, again: bool) -> Result<Vec<PlanModel>, Trouble> {
    models_in(&data_dir.join(FOLDER), account, again)
}

fn models_in(folder: &Path, account: &str, again: bool) -> Result<Vec<PlanModel>, Trouble> {
    let accounts = in_folder(folder);
    let key = (folder.to_path_buf(), account.to_owned());
    if !again {
        if let Some((at, list)) = open().get_or_insert_with(Open::default).lists.get(&key) {
            let known = match list {
                Ok(_) => at.elapsed() < FRESH,
                Err(trouble) => trouble.passes() && at.elapsed() < AGAIN,
            };
            if known {
                return list.clone();
            }
        }
    }
    let list = accounts.models(account);
    if let Ok(models) = &list {
        learn_facts(&place(account), models.iter().map(|model| (model.id.clone(), facts(model))).collect());
    }
    open().get_or_insert_with(Open::default).lists.insert(key, (Instant::now(), list.clone()));
    list
}

/// Forget the list of an account that signed in or out.
pub fn forget(data_dir: &Path, account: &str) {
    open().get_or_insert_with(Open::default).lists.remove(&(data_dir.join(FOLDER), account.to_owned()));
}

fn facts(model: &PlanModel) -> ModelFacts {
    ModelFacts {
        context: model.context,
        tools: Some(true),
        images: model.images,
        efforts: model.efforts.clone(),
        default_effort: model.default_effort.clone(),
        ..Default::default()
    }
}

/// The model that a turn on `lane` asks. OpenAI's pages want the list of the account to decide what
/// can be used, so a name that is not in it is not asked for.
pub(crate) fn model(lane: &Lane) -> Result<String, LaneModelError> {
    let LaneKind::ChatGpt { folder, account, model } = &lane.kind else { return Ok(String::new()) };
    let wanted = model.trim();
    let no = LaneModelError::Account;
    match models_in(Path::new(folder), account, false) {
        Ok(models) if wanted.is_empty() => {
            models.first().map(|model| model.id.clone()).ok_or_else(|| no("OpenAI lists no model for this ChatGPT plan now.".into()))
        }
        Ok(models) if models.iter().any(|model| model.id == wanted) => Ok(wanted.into()),
        Ok(_) => Err(no(format!("This ChatGPT plan has no model \"{wanted}\" now. Choose another one."))),
        // The turn itself says what is wrong, in the same words as every other turn.
        Err(_) if !wanted.is_empty() => Ok(wanted.into()),
        Err(trouble) => Err(no(trouble.to_string())),
    }
}

/// The sign-in behind a lane, as the source of the token for every request.
pub(crate) struct SignIn {
    accounts: Arc<Accounts>,
    account: String,
}

impl SignIn {
    pub(crate) fn of(lane: &Lane) -> Option<Self> {
        let LaneKind::ChatGpt { folder, account, .. } = &lane.kind else { return None };
        Some(Self { accounts: in_folder(Path::new(folder)), account: account.clone() })
    }

    pub(crate) fn address(&self) -> String {
        self.accounts.place().api().to_owned()
    }
}

impl Tokens for SignIn {
    fn token(&self, refused: Option<&str>) -> Result<String, HarnessError> {
        self.accounts.token(&self.account, refused).map_err(|trouble| {
            let message = trouble.to_string();
            if trouble.passes() { HarnessError::ModelTransient { message } } else { HarnessError::ModelAccount(message) }
        })
    }
}
