//! What a person asks for in a sentence about which model answers: "make Gemini my default", "use the
//! local model when Google does not answer", "never use the local model". It changes the same
//! settings as the Models page.
use super::*;
use crate::model_catalog::{classify_lane, CATEGORY_LOCAL};

/// One change, with the words for the card that asks about it.
#[derive(Debug)]
pub(crate) struct Wish {
    pub(crate) title: String,
    pub(crate) body: String,
    /// What the button on the card says.
    pub(crate) yes: &'static str,
    steps: Vec<Step>,
}

#[derive(Debug)]
enum Step {
    Default { account: String, model: String, effort: String },
    /// Use a model again that was turned off, as the default.
    Back(String),
    Add { account: String, model: String },
    /// Put this one right behind the default. An empty ID is the model that the step before added.
    First(String),
    Next { off: Option<Vec<String>>, on: Option<bool> },
}

struct Now {
    accounts: Vec<Account>,
    next: Value,
    /// The name of the model new chats start with, and its account and ID in the menu.
    first: String,
    chat: (String, String),
    /// The models of the settings file that run on this computer.
    here: Vec<String>,
}

fn read(cfg: &EvaConfig, db: &EvaDb) -> Result<Now, String> {
    let facts = Facts::read(cfg, db, omp_caps(false)).map_err(|e| e.to_string())?;
    let menu = view(cfg, db, &facts, None, None).map_err(|e| e.to_string())?;
    let accounts = facts.accounts();
    let chat = &menu["current"]["chat"];
    let text = |key: &str| chat[key].as_str().unwrap_or_default().to_owned();
    let (account, model) = (text("account"), text("model"));
    let first = find(&accounts, &account, &model).map(|(a, m)| called(&accounts, a, m)).unwrap_or_else(|_| text("label"));
    let here = cfg.file_lanes().iter().filter(|l| classify_lane(l).0 == CATEGORY_LOCAL).map(|l| l.id.clone()).collect();
    Ok(Now { here, next: menu["next"].clone(), first, chat: (account, model), accounts })
}

/// The name of a model as the Models page shows it. Two accounts can offer the same one, so then it
/// says whose it is.
fn called(accounts: &[Account], account: &Account, row: &MenuModel) -> String {
    let name = row.called();
    let same = |a: &Account| a.id != account.id && a.models.iter().any(|m| m.on && named::native(a, m) && m.called() == name);
    if accounts.iter().any(same) { format!("{name} ({})", account.name) } else { name }
}

impl Now {
    fn rows(&self) -> impl Iterator<Item = &Value> {
        self.next["models"].as_array().into_iter().flatten()
    }

    fn name(&self, row: &Value) -> String {
        let text = |key: &str| row[key].as_str().unwrap_or_default();
        find(&self.accounts, text("account"), text("row")).map(|(a, m)| called(&self.accounts, a, m))
            .unwrap_or_else(|_| text("name").to_owned())
    }

    /// The names of the models that take over, in order.
    fn behind(&self) -> Vec<String> {
        if self.next["on"] != true {
            return Vec::new();
        }
        self.rows().filter(|m| m["on"] == true && m["ready"] == true).map(|m| self.name(m)).collect()
    }

    fn off(&self) -> Vec<String> {
        self.rows().filter(|m| m["on"] != true && m["off_in_file"] != true).filter_map(|m| m["id"].as_str().map(str::to_owned)).collect()
    }

    /// The model these words name.
    fn model(&self, words: &str) -> Result<Found, String> {
        let short = named::squeezed(words);
        let here = ["local", "localmodel", "thelocalmodel", "mylocalmodel", "thiscomputer"].contains(&short.as_str());
        let found = if here {
            self.accounts.iter().find(|a| a.id == THIS_COMPUTER)
                .and_then(|a| a.models.iter().find(|m| m.on && !m.id.is_empty()).map(|m| (a.id.clone(), m.id.clone())))
        } else {
            named::best(&self.accounts, words).map(|n| (n.account, n.model))
        };
        if let Some((account, model)) = found {
            let (a, m) = find(&self.accounts, &account, &model).map_err(|e| e.to_string())?;
            let (name, effort) = (called(&self.accounts, a, m), m.effort.clone());
            let row = self.rows().find(|r| r["account"] == account.as_str() && r["row"] == model.as_str()).cloned();
            return Ok(Found { account, model, effort, name, row });
        }
        // A model of the settings file that is turned off is in no menu, only in the order.
        let fits = |row: &&Value| {
            let named = ["label", "model", "name"].iter().any(|key| named::squeezed(row[key].as_str().unwrap_or_default()).contains(&short));
            row["off_in_file"] != true && if here { self.here.iter().any(|id| row["id"] == **id) } else { !short.is_empty() && named }
        };
        if let Some(row) = self.rows().find(fits) {
            return Ok(Found { name: self.name(row), row: Some(row.clone()), ..Default::default() });
        }
        let known: Vec<String> = std::iter::once(self.first.clone()).chain(self.rows().map(|m| self.name(m))).collect();
        Err(format!("No model of Eva Native here fits that name. The ones in use are {}. Others are chosen in [Models](#/models).", known.join(", ")))
    }
}

/// A model by its place in the menu, and its row in the order when it has one.
#[derive(Default)]
struct Found {
    account: String,
    model: String,
    effort: String,
    name: String,
    row: Option<Value>,
}

/// What answers new chats now and what takes over.
pub(crate) struct Standing {
    pub(crate) starts: String,
    pub(crate) chat: (String, String),
    more: String,
    /// The person was never asked whether another provider may answer. The page asks, as long as that holds.
    pub(crate) asks: bool,
}

impl std::fmt::Display for Standing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.starts, self.more)
    }
}

pub(crate) fn standing(cfg: &EvaConfig, db: &EvaDb) -> Result<Standing, String> {
    let now = read(cfg, db)?;
    let asks = now.next["can"] == true && now.next["undecided"] == true;
    let more = match now.behind() {
        _ if now.next["can"] != true => "It answers by itself, so no other model can take over.".into(),
        _ if asks => "If it does not answer, no other model takes over yet.".into(),
        names if names.is_empty() => "No other model takes over.".into(),
        names => format!("If it does not answer, these take over in this order: {}.", names.join(", ")),
    };
    Ok(Standing { starts: format!("New chats start with {}.", now.first), chat: now.chat, more, asks })
}

/// Work out one change. Nothing is saved yet.
pub(crate) fn plan(cfg: &EvaConfig, db: &EvaDb, change: &str, words: &str) -> Result<Wish, String> {
    let now = read(cfg, db)?;
    if change == "only_default" {
        if now.next["can"] != true || now.next["on"] != true {
            return Err(format!("Only {} answers new chats already.", now.first));
        }
        return Ok(Wish {
            title: format!("Let only {} answer new chats?", now.first),
            body: "No other model takes over when it does not answer.".into(),
            yes: "Turn takeover off",
            steps: vec![Step::Next { off: None, on: Some(false) }],
        });
    }
    let Found { account, model, effort, name, row } = now.model(words)?;
    let is_first = !model.is_empty() && (&account, &model) == (&now.chat.0, &now.chat.1);
    let id = row.as_ref().and_then(|m| m["id"].as_str()).unwrap_or_default().to_owned();
    let others_off = || now.off().into_iter().filter(|other| *other != id).collect::<Vec<_>>();
    match change {
        "default" if is_first => Err(format!("New chats start with {name} already.")),
        "default" => Ok(Wish {
            title: format!("Start new chats with {name}?"),
            body: format!("Until now they start with {}. An open chat uses the model that its message box shows.", now.first),
            yes: "Make it the default",
            steps: vec![if model.is_empty() { Step::Back(id) } else { Step::Default { account, model, effort } }],
        }),
        _ if is_first => Err(format!("New chats start with {name}. Make another model the default first.")),
        "take_over" if now.next["can"] != true => {
            Err(format!("{} answers by itself, so no other model can take over. Make a model of Eva Native the default first.", now.first))
        }
        "take_over" => {
            let steps = if row.is_none() {
                vec![Step::Add { account, model }, Step::First(String::new())]
            } else {
                vec![Step::First(id.clone()), Step::Next { off: Some(others_off()), on: Some(true) }]
            };
            Ok(Wish {
                title: format!("Let {name} take over?"),
                body: format!("When {} does not answer, Eva sends the chat to {name}.", now.first),
                yes: "Let it take over",
                steps,
            })
        }
        "leave_out" => {
            let Some(listed) = row.as_ref().filter(|m| m["on"] == true) else {
                return Err(format!("{name} does not take over now, so there is nothing to change."));
            };
            // A model of the settings file answers routines and notes too. An added one only takes over in chats.
            let (title, body, yes) = if listed["added"] == true {
                (format!("Let {name} no longer take over?"), format!("When {} does not answer, Eva does not ask {name}.", now.first), "Do not let it take over")
            } else {
                (format!("Stop using {name}?"), "Eva does not use it anywhere until you switch it on again in Models.".into(), "Stop using it")
            };
            Ok(Wish {
                title,
                body,
                yes,
                steps: vec![Step::Next { off: Some(others_off().into_iter().chain([id.clone()]).collect()), on: None }],
            })
        }
        _ => Err("change is one of show, default, take_over, leave_out and only_default.".into()),
    }
}

/// Save what the person agreed to.
pub(crate) fn carry_out(cfg: &EvaConfig, db: &EvaDb, actor: &str, wish: Wish) -> Result<Standing, String> {
    let mut added = String::new();
    for step in wish.steps {
        let action = match step {
            Step::Default { account, model, effort } => Action::Default { place: Place::Chat, account, model, effort },
            Step::Back(id) => {
                let change = Change { first: Some(id), ..Default::default() };
                crate::model_order::change(cfg, db, &change, BY_APP, actor).map_err(|e| e.message())?;
                continue;
            }
            Step::Add { account, model } => Action::AddNext { account, model },
            Step::First(id) => {
                let id = if id.is_empty() { std::mem::take(&mut added) } else { id };
                let now = read(cfg, db)?;
                let others = now.rows().filter_map(|m| m["id"].as_str()).filter(|other| *other != id).map(str::to_owned);
                Action::Next { order: Some(std::iter::once(id.clone()).chain(others).collect()), off: None, on: None }
            }
            Step::Next { off, on } => Action::Next { order: None, off, on },
        };
        let done = act(cfg, db, actor, action).map_err(|e| e.to_string())?;
        added = done["id"].as_str().unwrap_or_default().to_owned();
    }
    standing(cfg, db)
}
