//! The models chosen for each agent, for a setup file. Nothing else about an agent is read.
use super::{read, routes, Model, Options, STORE};
use crate::db::EvaDb;
use rusqlite::{params, Connection, Transaction};

/// One model as the agent editor stores it.
pub(crate) type ModelChoice = Model;

#[derive(Default, PartialEq, Eq)]
pub(crate) struct ModelChoices {
    pub main: Model,
    pub backups: Vec<Model>,
    pub helper: Model,
}

pub(crate) struct AgentModels {
    pub id: String,
    pub name: String,
    pub choices: ModelChoices,
}

impl Model {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl ModelChoices {
    pub(crate) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    fn put_into(self, options: &mut Options) {
        // An imported model map cannot opt an agent in to automatic handoffs.
        if options.model != self.main || options.worker_model != self.helper {
            options.offer_worker = false;
        }
        options.local_model_only = options.requires_local(&self.main);
        options.model = self.main;
        options.fallbacks = self.backups;
        options.worker_model = self.helper;
    }
}

/// Every agent in use on this computer with its models.
pub(crate) fn model_choices(c: &Connection) -> Result<Vec<AgentModels>, String> {
    let mut stmt = c
        .prepare("SELECT id,name FROM dots ORDER BY name COLLATE NOCASE")
        .map_err(|_| STORE)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|_| STORE)?;
    let mut agents = Vec::new();
    for row in rows {
        let (id, name) = row.map_err(|_| STORE)?;
        let saved = read(c, &id)?;
        if saved.as_ref().is_some_and(|p| p.archived) {
            continue;
        }
        let options = saved.map(|p| p.options).unwrap_or_default();
        agents.push(AgentModels {
            id,
            name,
            choices: ModelChoices {
                main: options.model,
                backups: options.fallbacks,
                helper: options.worker_model,
            },
        });
    }
    Ok(agents)
}

/// The agent editor's own rules for models.
pub(crate) fn check_models(db: &EvaDb, choices: &ModelChoices) -> Result<(), String> {
    let mut options = Options::default();
    ModelChoices {
        main: choices.main.clone(),
        backups: choices.backups.clone(),
        helper: choices.helper.clone(),
    }
    .put_into(&mut options);
    routes::validate(db, &options)
}

/// Save checked models for one agent and leave its other settings as they are.
pub(crate) fn set_models(t: &Transaction<'_>, id: &str, choices: ModelChoices) -> Result<(), String> {
    let mut options = read(t, id)?.map(|p| p.options).unwrap_or_default();
    choices.put_into(&mut options);
    let key = uuid::Uuid::new_v4().simple().to_string();
    t.execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options)
         VALUES(?1,1,?2,0,0,'{}')
         ON CONFLICT(dot_id) DO UPDATE SET revision=revision+1",
        params![id, key],
    )
    .map_err(|_| STORE)?;
    super::saved::write(t, id, &options)
}
