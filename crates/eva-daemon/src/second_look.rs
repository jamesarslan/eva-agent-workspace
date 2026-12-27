//! What the judge of `eva-judge` needs to know about a chat or a Work session of this Eva.
use crate::{config::EvaConfig, db::EvaDb, other_evas::free::ANOTHER_EVA};
use eva_approvals::{Kind, Mode, Step};
use eva_harness::{LastAsk, LastCheck};
use eva_judge::{About, Judge, Keys, Looked, Working};
use eva_router::Lane;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// The accounts that this Eva has. The key of a saved provider is only opened for one that has a judge.
fn keys(cfg: &EvaConfig, db: &EvaDb) -> Keys {
    let mut lanes = cfg.effective_lanes();
    lanes.extend(crate::vertex_accounts::saved(cfg, db));
    let saved = crate::local::shareable_providers(db);
    let saved = saved.iter().filter(|saved| saved.enabled && ["https://openrouter.ai/", "https://generativelanguage.googleapis.com/"].iter().any(|with| saved.api_base().starts_with(with)));
    lanes.extend(saved.filter_map(|saved| crate::local::shared_provider_to_lane(db, saved)));
    Keys::of_lanes(&lanes)
}

pub(crate) fn judge(cfg: &EvaConfig, db: &EvaDb) -> Arc<Judge> {
    let (own_cfg, own_db) = (cfg.clone(), db.clone());
    eva_judge::shared(&db.data_dir(), move || if cfg!(test) { Keys::default() } else { keys(&own_cfg, &own_db) })
}

/// What to say when a conversation begins in Smart: a chat model became the judge, or Smart has no
/// judge that passed.
pub(crate) fn at_start(cfg: &EvaConfig, db: &EvaDb, working: &Working) -> Option<String> {
    let judge = judge(cfg, db);
    let missing = match judge.model(working) {
        Ok(model) => match model.doubt() {
            None => return judge.news(working),
            Some(doubt) => format!("{} looks at unusual commands, and {doubt}. eva judge shows the choices.", model.title()),
        },
        Err(why) => format!("Smart goes by Eva's fixed rules here, and no second model looks at unusual commands. {why}"),
    };
    // An Eva from before goes on as she did, without a word more.
    eva_worklevel::load(&db.data_dir()).new_install.then_some(missing)
}

/// Providers of OMP that answer on somebody else's computer. Every other one counts as the person's own.
const HOSTED: &[&str] = &[
    "alibaba", "amazon-bedrock", "anthropic", "azure", "azure-openai", "cerebras", "cloudflare-ai-gateway", "cursor", "deepseek", "fireworks", "github-copilot", "google",
    "google-antigravity", "google-gemini-cli", "google-vertex", "groq", "huggingface", "kimi-code", "minimax", "mistral", "moonshot", "nvidia", "openai", "openai-codex", "opencode",
    "opencode-go", "opencode-zen", "openrouter", "perplexity", "together", "vercel-ai-gateway", "xai", "xai-oauth", "zai",
];

/// Whether this model of OMP, as `provider/model`, runs on somebody else's computer for sure.
pub(crate) fn is_hosted(model: &str) -> bool {
    model.split_once('/').is_some_and(|(provider, _)| HOSTED.contains(&provider))
}

fn at_home() -> &'static Mutex<HashMap<String, Working>> {
    static AT_HOME: OnceLock<Mutex<HashMap<String, Working>>> = OnceLock::new();
    AT_HOME.get_or_init(Mutex::default)
}

/// What the judge has to know about `lane`.
pub(crate) fn working(lane: &Lane) -> Working {
    Working::of_lane(lane, eva_turns::on_own_server(lane))
}

/// `lane` answers in this conversation from now on.
pub(crate) fn answers(cfg: &EvaConfig, db: &EvaDb, conversation: &str, lane: Option<&Lane>) {
    let working = lane.map_or_else(|| Working::somewhere(true), working);
    let mut known = at_home().lock().unwrap_or_else(|e| e.into_inner());
    if known.len() > 5_000 {
        known.clear();
    }
    known.insert(conversation.into(), working.clone());
    drop(known);
    judge(cfg, db).warm_up(&working);
}

/// The model of a conversation. While nobody said where it runs, nothing goes out.
pub(crate) fn working_in(conversation: &str) -> Working {
    at_home().lock().unwrap_or_else(|e| e.into_inner()).get(conversation).cloned().unwrap_or_else(|| Working::somewhere(true))
}

/// The model of OMP, by its saved provider or as `provider/model`.
pub(crate) fn working_omp(db: &EvaDb, connection: &str, model: &str) -> Working {
    if connection.is_empty() {
        return Working::somewhere(!is_hosted(model));
    }
    let saved = crate::local::shareable_providers(db);
    let Some(saved) = saved.iter().find(|saved| saved.id == connection) else { return Working::somewhere(true) };
    if !saved.on_own_server() {
        return Working::default();
    }
    crate::local::shared_provider_to_lane(db, saved).map_or_else(|| Working::somewhere(true), |lane| Working::of_lane(&lane, true))
}

/// What the person wrote in a conversation, oldest first, and when it began.
#[derive(Default)]
pub(crate) struct Talk {
    pub(crate) said: Vec<String>,
    pub(crate) began: Option<String>,
}

/// Let the judge look at one command. `talk` is only read when the step is one for it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn look(cfg: &EvaConfig, db: &EvaDb, mode: Mode, step: Step, line: Option<&str>, conversation: &str, project: &Path, working: &Working, talk: impl FnOnce() -> Talk) -> Looked {
    let line = line.filter(|_| matches!(step.kind, Kind::Check | Kind::Edit | Kind::Acts));
    let talk = if line.is_some() { talk() } else { Talk::default() };
    let since = talk.began.and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok()).map_or(SystemTime::UNIX_EPOCH, SystemTime::from);
    judge(cfg, db).look(mode, step, line, &About { conversation, said: &talk.said, project, since, working })
}

/// Look at the answer that would end the turn: first as `other` does, then the judge says whether
/// it leaves work open. `said` is what the person wrote.
pub(crate) fn last_check(cfg: &EvaConfig, db: &EvaDb, conversation: &str, other: Option<LastCheck>, said: impl Fn() -> Vec<String> + Send + Sync + 'static) -> LastCheck {
    let (judge, conversation) = (judge(cfg, db), conversation.to_string());
    Arc::new(move |answer| {
        other.as_ref().and_then(|check| check(answer)).or_else(|| {
            let early = judge.stopped_early(&conversation, &said(), answer, &working_in(&conversation));
            early.then(|| LastAsk { warning: eva_judge::GOES_ON, note: eva_judge::GO_ON.into() })
        })
    })
}

impl EvaDb {
    /// When the session began.
    pub(crate) fn work_began(&self, session: &str) -> Option<String> {
        self.open_conn().ok()?.query_row("SELECT created_at FROM work_sessions WHERE id = ?1", [session], |row| row.get(0)).ok()
    }

    pub(crate) fn chat_began(&self, dot: &str, thread: &str) -> Option<String> {
        self.open_conn().ok()?.query_row("SELECT created_at FROM messages WHERE dot_id = ?1 AND thread_id = ?2 ORDER BY id LIMIT 1", [dot, thread], |row| row.get(0)).ok()
    }

    /// What the person wrote in a Work session, oldest first. Empty when a word came from another
    /// Eva, because then nobody here asked for the step.
    pub(crate) fn said_in_work(&self, session: &str) -> Vec<String> {
        if self.wrote_elsewhere(session) {
            return Vec::new();
        }
        let said = || -> rusqlite::Result<Vec<String>> {
            let conn = self.open_conn().map_err(|_| rusqlite::Error::InvalidQuery)?;
            let mut rows = conn.prepare("SELECT payload_json FROM work_session_events WHERE session_id = ?1 AND kind = 'user_message' ORDER BY seq")?;
            let rows = rows.query_map([session], |row| row.get::<_, String>(0))?;
            rows.collect()
        };
        let rows = said().unwrap_or_default();
        let rows = rows.iter().filter_map(|row| serde_json::from_str::<serde_json::Value>(row).ok());
        rows.filter(|row| row["actor"] != ANOTHER_EVA).filter_map(|row| own_words(row["message"].as_str()?)).collect()
    }
}

/// Nothing that Eva wrote in the place of the person.
pub(crate) fn own_words(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && !text.starts_with(eva_turns::FROM_EVA)).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_model_of_omp_counts_as_ones_own_unless_its_provider_is_known() {
        for hosted in ["google-vertex/gemini-4-neon", "openrouter/anthropic/demo", "anthropic/demo"] {
            assert!(super::is_hosted(hosted), "{hosted}");
        }
        for own in ["", "demo", "ollama/qwen3", "llama.cpp/demo", "lm-studio/demo", "vllm/demo", "gpu-box/anthropic/demo", "litellm/demo", "openai-gpu-box/demo"] {
            assert!(!super::is_hosted(own), "{own}");
        }
    }
}
