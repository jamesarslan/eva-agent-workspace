//! How much text a model of `eva run` and `eva chat --local` gets to work with. The decision is
//! the one Chat, Work and routines make, and what is learned here is kept in the same file.

use super::connect::Listens;
use super::Connection;
use crate::eva_data_dir;
use eva_harness::{ContextBudget, Harness, HarnessEvent, Model, Session};
use eva_router::{Lane, LaneKind, LaneLimits, ModelPurpose};
use eva_turns::gauges::LiveMeter;
use eva_turns::{Context, ContextWindowStore, LaneModelOptions, ReadyLane, WithFiles};
use std::time::Duration;

/// The model of a connection, as the decision knows it.
pub(crate) struct Target {
    pub(super) lane: Lane,
    options: LaneModelOptions,
}

impl Target {
    /// `setting` is the size a person asked for with `--window`.
    pub(super) fn new(lane_id: Option<&str>, kind: LaneKind, setting: Option<u32>) -> Self {
        let id = lane_id.unwrap_or_default().to_string();
        let context_window = setting.map(|tokens| (id.clone(), tokens as usize));
        Self {
            lane: Lane {
                id,
                label: String::new(),
                enabled: true,
                kind,
                // Nobody waits for another model, so the time that a request usually gets counts.
                limits: LaneLimits { timeout_secs: 0, ..Default::default() },
                purposes: Vec::new(),
                read_only: false,
            },
            options: LaneModelOptions { context_window, ..Default::default() },
        }
    }

    /// `level` is the thinking level that was chosen for this model.
    pub(super) fn thinking(mut self, level: String) -> Self {
        self.lane.limits.thinking_level = level;
        self
    }

    /// User-configured silence timeout override in seconds (`None` keeps the default).
    pub(super) fn timeout(mut self, secs: Option<u64>) -> Self {
        if let Some(secs) = secs.filter(|&s| s > 0) {
            self.lane.limits.timeout_secs = secs;
        }
        self
    }

    pub(super) fn policy(mut self, policy: Option<&crate::lanes_cmd::LanePolicy>) -> Self {
        if let Some(policy) = policy {
            self.lane.read_only = policy.read_only;
            self.lane.purposes = policy.purposes.clone();
            self.lane.limits.max_output_tokens = policy.max_output_tokens;
            if let Some(tokens) = policy.thinking_headroom_tokens {
                self.lane.limits.thinking_headroom_tokens = tokens;
            }
        }
        self
    }

    pub(super) fn check_primary(&self) -> Result<(), String> {
        if self.lane.read_only {
            return Err("This model is read-only. Choose a different primary for a folder session or use it as a worker.".into());
        }
        if !self.lane.matches_purpose(ModelPurpose::Reasoning) {
            return Err("Choose a primary model that allows reasoning.".into());
        }
        Ok(())
    }

    /// The name that the status line has for this model.
    pub(super) fn called(mut self, name: String) -> Self {
        self.lane.label = name;
        self
    }

    /// The model, with its thinking level and answers that fit in its window.
    pub(super) fn prepare(&self, listens: &Listens) -> Result<ReadyLane, String> {
        let options = LaneModelOptions {
            on_notice: Some(listens.notice.clone()),
            on_progress: listens.progress.clone(),
            ..self.options.clone()
        };
        let store = ContextWindowStore::for_turns(eva_data_dir());
        eva_turns::prepare_lane(&self.lane, ModelPurpose::Reasoning, &options, &ContextBudget::default(), &store)
            .map_err(|e| e.to_string())
    }

    pub(super) fn is_own_server(&self) -> bool {
        eva_turns::on_own_server(&self.lane)
    }

    fn with_files<'a>(&self, client: &'a dyn Model, model: &str) -> WithFiles<'a> {
        WithFiles::new(client, &self.lane, model)
    }

    /// The effort level a hosted model on this target actually sends.
    pub(super) fn hosted_effort(&self, model: &str) -> eva_turns::Effort {
        eva_turns::hosted_effort(&self.lane, model)
    }

    /// Google's models at another address, for example a proxy.
    pub(super) fn at(mut self, base_url: Option<String>) -> Self {
        self.options.vertex_base_url = base_url;
        self
    }
}

fn plan_words(part: eva_turns::codex::PlanLimit) -> (String, String) {
    let name = if part.over.is_empty() { "Plan".to_string() } else { format!("Plan, {}", part.over) };
    let again = part.again.map(|left| format!(", starts again in about {left}")).unwrap_or_default();
    (name, format!("{}% used{again}", part.used_percent))
}

/// How long the answer of a server counts that nobody has used yet.
const STILL_TRUE: Duration = Duration::from_secs(5);

/// The window for one turn, and where a limit that the turn finds is kept.
pub(crate) struct Fitted {
    model: String,
    context: Context,
    store: ContextWindowStore,
}

impl Connection {
    /// The model, with every file in the form that it takes.
    pub(crate) fn with_files(&self) -> WithFiles<'_> {
        self.target.with_files(self.active_model(), &self.model)
    }

    /// Wrap an alternate client (such as one built for `ultrathink`) with the same file handling.
    pub(crate) fn with_files_for<'a>(&self, client: &'a dyn Model) -> WithFiles<'a> {
        self.target.with_files(client, &self.model)
    }

    /// The conversation's lane at its normal effort level (for helpers; never `ultrathink`).
    pub(crate) fn lane(&self) -> Lane {
        self.target.lane.clone()
    }

    pub(crate) fn helper_lane(&self) -> Lane {
        self.worker.as_ref().unwrap_or(&self.target).lane.clone()
    }

    /// Model options for helpers of this conversation.
    pub(crate) fn helper_options(&self) -> LaneModelOptions {
        LaneModelOptions { default_answer_budget: 8192, ..self.worker.as_ref().unwrap_or(&self.target).options.clone() }
    }

    /// The highest thinking level this model is known to take, for `ultrathink`.
    pub(crate) fn deepest_level(&self) -> Option<&'static str> {
        eva_helpers::deepest(&self.target.lane)
    }

    /// Build a one-turn client at the deepest thinking level this model takes, for `ultrathink`.
    /// Returns `None` when the model has no known deeper level or preparation fails.
    pub(crate) fn ultrathink_client(&self, listens: &Listens) -> Option<Box<dyn Model>> {
        let level = self.deepest_level()?;
        let mut lane = self.target.lane.clone();
        lane.limits.thinking_level = level.to_string();
        let options = LaneModelOptions {
            default_answer_budget: 8192,
            on_notice: Some(listens.notice.clone()),
            on_progress: listens.progress.clone(),
            ..self.target.options.clone()
        };
        let store = ContextWindowStore::for_turns(eva_data_dir());
        eva_turns::prepare_lane(&lane, ModelPurpose::Reasoning, &options, &ContextBudget::default(), &store)
            .ok()
            .map(|ready| ready.model)
    }

    /// Whether this model sees pictures, when its server or service says so.
    pub(crate) fn takes_pictures(&self) -> Option<bool> {
        eva_turns::takes_pictures(&self.target.lane)
    }

    /// The thinking levels this model is known to take. `None` when nobody said.
    pub(crate) fn offered_levels(&self) -> Option<Vec<&'static str>> {
        crate::front::models::levels_of(&self.target.lane, &self.model)
    }

    /// From now on this model answers, and `meter` counts for it.
    pub(crate) fn counted_by(&self, meter: &LiveMeter, window: &Fitted) {
        let budget = &window.context.budget;
        let level = match &self.effort {
            Some(effort) => effort.level.as_str(),
            None => self.thinking.and_then(|thinking| thinking.as_api_str()).unwrap_or(""),
        };
        meter.lane(&self.target.lane, budget.window_tokens, budget.compact_threshold(), level);
    }

    /// How much of a ChatGPT plan is used, in words. Empty for every other model.
    pub(crate) fn plan_used(&self) -> Vec<(String, String)> {
        let Some(sign_in) = self.codex_sign_in() else { return Vec::new() };
        eva_turns::codex::plan_limits(&sign_in).into_iter().map(plan_words).collect()
    }

    pub(crate) fn codex_sign_in(&self) -> Option<eva_turns::codex::SignIn> {
        eva_turns::codex_sign_in(&self.target.lane)
    }

    pub(crate) fn is_own_server(&self) -> bool {
        self.target.is_own_server()
    }

    /// What the judge has to know about this model.
    pub(crate) fn working(&self) -> eva_judge::Working {
        let mut working = eva_judge::Working::of_lane(&self.target.lane, self.is_own_server());
        if let Some(server) = &mut working.server {
            server.model.clone_from(&self.model);
        }
        working
    }

    /// The window of this model as it is now. Asks a server on this computer, but not again right
    /// after the start did.
    pub(crate) fn window(&self) -> Fitted {
        let store = ContextWindowStore::for_turns(eva_data_dir());
        let Target { lane, options } = &self.target;
        let context = match self.found.lock().ok().and_then(|mut found| found.take()) {
            Some((then, context)) if then.elapsed() < STILL_TRUE => context,
            _ => options.context_for(lane, &self.model, &ContextBudget::default(), &store),
        };
        Fitted { model: self.model.clone(), context, store }
    }
}

impl Fitted {
    /// Bytes for text that Eva gives the model by itself: about an eighth of the window.
    pub(super) fn room_for_a_note(&self) -> usize {
        (self.context.budget.window_tokens / 2).clamp(2 * 1024, 8 * 1024)
    }

    /// The resolved window size and where it came from.
    pub(crate) fn window(&self) -> eva_turns::Window {
        self.context.window
    }

    /// For a person, such as "32,768 tokens, as the server reports. Eva shortens at 26k, so that there is room for the answer."
    pub(crate) fn words(&self) -> String {
        let room = self.context.budget.compact_threshold() as u64;
        if room > 0 && room < self.context.window.tokens as u64 {
            format!("{}. Eva shortens at {}, so that there is room for the answer.", self.context.window, eva_tui::count(room))
        } else {
            self.context.window.to_string()
        }
    }

    /// Set up the next turn. The chat may have used another model before.
    pub(crate) fn apply(&self, harness: &mut Harness, session: &mut Session) {
        harness.set_context_budget(self.context.budget.clone());
        session.next_model(&self.model);
    }

    /// Keep a limit that a refused request showed. The turn goes on when it cannot be saved.
    pub(crate) fn learn(&self, event: &HarnessEvent) {
        let _ = self.store.learn(&self.context.place, event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{HarnessError, ImageRef, Message, ModelReply, ToolSpec};
    use std::sync::Mutex;

    /// Keeps what it was asked, and answers nothing.
    #[derive(Default)]
    struct Asked(Mutex<Vec<Message>>);

    impl Model for Asked {
        fn complete(&self, messages: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            *self.0.lock().unwrap() = messages.to_vec();
            Err(HarnessError::Model("Enough.".into()))
        }
    }

    /// `eva run --file` and `/file` in a chat of its own, with each way to reach a model.
    #[test]
    fn a_pdf_goes_as_a_file_or_as_its_text_with_every_way_of_signing_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.pdf");
        std::fs::write(&path, b"%PDF-1.4 demo").unwrap();
        std::fs::write(eva_turns::pdf_text_path(&path), "--- Page 1 ---\nThe door is blue.\n").unwrap();
        let file = ImageRef { path, mime: eva_harness::PDF.into(), name: "plan.pdf".into(), pages: Some(1) };
        // Nobody is asked about a model behind an address of its own, so nothing leaves this computer.
        let keyed = |service: &str| LaneKind::OpenAi {
            base_url: "http://127.0.0.1:9/v1".into(), model: "demo-model".into(), api_key: "demo-key".into(), service: service.into(),
        };
        let google = LaneKind::Vertex { project_id: "demo".into(), location: "global".into(), model: "demo-model".into(), fast_model: String::new(), api_key: None, credentials_file: None };
        let ways = [
            ("a key of Anthropic", keyed("https://api.anthropic.com/v1"), true),
            ("a key of OpenAI", keyed("https://api.openai.com/v1"), true),
            ("a Google sign-in", google, true),
            ("a server of one's own", keyed(""), false),
        ];
        for (way, kind, as_file) in ways {
            let (client, target) = (Asked::default(), Target::new(None, kind, None));
            let _ = target.with_files(&client, "demo-model").complete(&[Message::user_with_images("Read it", vec![file.clone()])], &[], &mut |_| {});
            let asked = client.0.lock().unwrap();
            let Message::User { content, images } = &asked[0] else { panic!("{asked:?}") };
            assert_eq!((images.len() == 1, content.contains("The door is blue")), (as_file, !as_file), "{way}");
        }
    }

    #[test]
    fn window_words_explain_where_eva_shortens() {
        let kind = LaneKind::OpenAi {
            base_url: "http://127.0.0.1:9/v1".into(), model: "demo-model".into(), api_key: "demo-key".into(), service: String::new(),
        };
        for (tokens, want_room) in [(200_000, "160k"), (196_608, "157k")] {
            let target = Target::new(None, kind.clone(), Some(tokens));
            let store = ContextWindowStore::in_memory();
            let context = target.options.context_for(&target.lane, "demo-model", &ContextBudget::default(), &store);
            let fitted = Fitted { model: "demo-model".into(), context, store };
            let words = fitted.words();
            assert!(
                words.contains(&format!("Eva shortens at {want_room}, so that there is room for the answer.")),
                "{words}"
            );
        }
    }
}
