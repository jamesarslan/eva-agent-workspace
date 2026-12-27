//! A model of a lane together with a working context it can hold, and answers that fit in it.
//!
//! An OpenAI-compatible server counts the prompt and the answer against one window, and several
//! refuse a request whose `max_tokens` does not fit behind the prompt. Gemini on Vertex has room
//! for both far beyond what Eva uses, so its requests stay as they are.

use std::cell::Cell;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};

use eva_harness::{
    is_context_too_long, ContextBudget, HarnessError, Message, Model, ModelReply, Refusals, TokenEstimator, ToolSpec,
};
use eva_model_api::{Memory, Service};
use eva_router::{Lane, LaneKind, ModelPurpose};

use crate::context_store::ContextWindowStore;
use crate::effort::{as_sent, codex_models, decide_for, least_level, own_level, thinking_of, Effort, EffortSource};
use crate::facts::{at_service, ensure_for, known_answer, model_facts, service_levels};
use crate::lane_model::{lane_to_model, LaneModelError, LaneModelOptions};
use crate::plan;
use crate::window::{
    is_own_openai_server, may_ask, Context, Window, WindowSource, OWN_SERVER_ASSUMED,
    OWN_SERVER_ASSUMED_NOTICE,
};

/// The longest answer Eva asks a server for on its own.
const LONGEST_ANSWER: usize = 32_000;
/// The same for a model of Anthropic or OpenAI that is told to think very long.
const LONGEST_THINKING: usize = 64_000;

/// A lane that is ready for a turn.
pub struct ReadyLane {
    pub model: Box<dyn Model>,
    pub model_id: String,
    pub context: Context,
    /// How hard the model thinks, and who chose that.
    pub effort: Effort,
}

/// Build the model of `lane`, and work out its window and effort level. `baseline` is the caller's budget; the
/// default one means that Eva decides.
pub fn prepare_lane(
    lane: &Lane,
    purpose: ModelPurpose,
    options: &LaneModelOptions,
    baseline: &ContextBudget,
    store: &ContextWindowStore,
) -> Result<ReadyLane, LaneModelError> {
    let mut built = lane_to_model(lane, purpose, options)?;
    match lane.kind {
        LaneKind::Codex { .. } => {
            let models = codex_models(lane);
            if let (true, Some(usual)) = (built.model_id.is_empty(), models.into_iter().find(|model| model.is_default)) {
                built.model_id = usual.id;
            }
        }
        LaneKind::ChatGpt { .. } => {
            let model = plan::model(lane)?;
            if model != built.model_id {
                let mut chosen = lane.clone();
                if let LaneKind::ChatGpt { model: name, .. } = &mut chosen.kind {
                    *name = model;
                }
                return prepare_lane(&chosen, purpose, options, baseline, store);
            }
        }
        _ => ensure_for(lane, &built.model_id),
    }
    let context = options.context_for(lane, &built.model_id, baseline, store);
    // The server was asked for its window, and its answer holds the rest too.
    if let (Some(note), Some(address)) = (&options.on_notice, may_ask(lane)) {
        if let Some(trouble) = store.tool_trouble(address, &built.model_id) {
            note(&trouble.to_string());
        }
    }
    let thinking = thinking_of(lane, &built.model_id, store);
    let effort = thinking.as_ref().map(|thinking| decide_for(lane, thinking));
    let sent = lane;
    let mut lane = lane.clone();
    let mut options = options.clone();
    options.refusals = Refusals::default();
    options.api_memory = Memory::default();
    if let Some(effort) = &effort {
        lane.limits.thinking_level = effort.level.clone();
        options.least_effort = thinking.as_ref().and_then(least_level);
        built.model = lane_to_model(&lane, purpose, &options)?.model;
        if let (Some(tell), Some(notice)) = (&options.on_notice, effort.notice()) {
            tell(&notice);
        }
    }
    let asked = longest_answer(&options, &lane, &built.model_id, &context.window);
    let on_notice = options.on_notice.clone();
    let model = match lane.kind {
        LaneKind::OpenAi { .. } => Box::new(FittedModel {
            inner: lane_to_model(&limited(&lane, asked), purpose, &options)?.model,
            asked,
            usual: options.answer_tokens(&lane),
            lane,
            purpose,
            options,
            least: context.budget.reserve_for_reply / 2,
            known: Mutex::new(Known {
                window: context.budget.window_tokens,
                // A guess must not cut the answers of a model that may hold far more.
                guess: context.window.source.is_guess(),
                tokens_per_estimate: 1.0,
            }),
        }),
        _ => built.model,
    };
    if let Some(note) = &on_notice {
        if is_own_openai_server(sent)
            && context.window.source == WindowSource::Assumed
            && context.window.tokens == OWN_SERVER_ASSUMED
        {
            note(OWN_SERVER_ASSUMED_NOTICE);
        }
    }
    let mut effort = effort.unwrap_or_else(|| as_sent(&sent));
    if effort.source == EffortSource::Model {
        effort.usual = own_level(&sent, &built.model_id);
    }
    Ok(ReadyLane { model, model_id: built.model_id, context, effort })
}

/// Tokens for thinking and the answer when there is room. The lane's own limit counts. Without
/// one, a model whose window is known may use up to half of it, and a person's own server whose
/// window is guessed may use up to a quarter of that guess: a model that thinks, or writes a long
/// file, must not be cut off while its server has room. A service refuses a request for more than
/// its model can write, so it has to say how much that is, and nobody can ask for more.
fn longest_answer(options: &LaneModelOptions, lane: &Lane, model: &str, window: &Window) -> usize {
    let usual = options.answer_tokens(lane);
    let service = Service::at(lane.kind.service_url());
    let listed = || model_facts(lane.kind.service_url(), model).and_then(|facts| facts.answer);
    let known = || (service == Some(Service::OpenAi)).then(|| known_answer(model)).flatten();
    let most = at_service(lane).then(|| listed().or_else(known)).flatten().map(|most| most as usize);
    if lane.limits.max_output_tokens.is_some() {
        return most.map_or(usual, |most| usual.min(most));
    }
    let thinks_long = service.is_some() && matches!(lane.effort().as_str(), "xhigh" | "max");
    let room = usual.max((window.tokens / 2).min(if thinks_long { LONGEST_THINKING } else { LONGEST_ANSWER }));
    if at_service(lane) {
        // OpenAI does not say it, but its models that think can all write far more than this.
        let thinks = service == Some(Service::OpenAi) && !service_levels(lane.kind.service_url(), model).is_empty();
        return most.map_or(if thinks { room } else { usual }, |most| room.min(most));
    }
    if window.source.is_guess() {
        if is_own_openai_server(lane) {
            usual.max((window.tokens / 4).min(LONGEST_ANSWER))
        } else {
            usual
        }
    } else {
        room
    }
}

/// `lane` with this limit for thinking and the answer together.
fn limited(lane: &Lane, answer: usize) -> Lane {
    let mut lane = lane.clone();
    lane.limits.max_output_tokens = Some(answer as u32);
    lane.limits.thinking_headroom_tokens = 0;
    lane
}

struct FittedModel {
    inner: Box<dyn Model>,
    lane: Lane,
    purpose: ModelPurpose,
    options: LaneModelOptions,
    /// Tokens a request allows for thinking and the answer when there is room.
    asked: usize,
    /// The same where nothing is known about the window.
    usual: usize,
    /// The shortest answer worth asking for. The budget keeps twice this free.
    least: usize,
    known: Mutex<Known>,
}

/// What the requests of this turn have shown so far.
struct Known {
    /// Tokens for the prompt and the answer together.
    window: usize,
    /// Nothing is known about the window, and no request was refused yet.
    guess: bool,
    /// Tokens the server counted for each token Eva estimated.
    tokens_per_estimate: f64,
}

impl Known {
    fn prompt(&self, estimate: usize) -> usize {
        (estimate as f64 * self.tokens_per_estimate).ceil() as usize
    }

    /// Tokens left behind a prompt of this size. The size is an estimate, so a little more than
    /// that stays free.
    fn room(&self, prompt: usize) -> usize {
        self.window.saturating_sub(prompt + prompt / 16 + 128)
    }

    /// The shortest answer worth asking for. In a window that turned out smaller the harness keeps
    /// a quarter free, and an answer longer than that would be refused again.
    fn least(&self, usual: usize) -> usize {
        usual.min(self.window / 8).max(1)
    }
}

impl FittedModel {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The same model, asked for at most `answer` tokens.
    fn shorter(&self, answer: usize) -> Result<Box<dyn Model>, HarnessError> {
        lane_to_model(&limited(&self.lane, answer), self.purpose, &self.options)
            .map(|built| built.model)
            .map_err(|e| HarnessError::Model(e.to_string()))
    }

    /// The answer length for the first try.
    fn first_length(&self, estimate: usize) -> usize {
        let known = self.known();
        if known.guess { self.asked } else { self.fitting(&known, estimate) }
    }

    /// A shorter length after the server refused prompt and answer together, if there is one. A
    /// shorter answer may be all it takes, so this comes before any text is given up.
    fn next_length(&self, estimate: usize, refused: usize, error: &HarnessError) -> Option<usize> {
        let mut known = self.known();
        let tightened = eva_harness::stated_context_limit(error).is_some_and(|limit| {
            let smaller = limit < known.window;
            if smaller {
                known.window = limit;
            }
            smaller
        });
        let fitting = self.fitting(&known, estimate);
        let next = if (std::mem::take(&mut known.guess) || tightened) && fitting < refused {
            fitting
        } else {
            (refused / 2).min(self.usual)
        };
        let least = known.least(self.least);
        (refused > least).then(|| next.max(least))
    }

    fn fitting(&self, known: &Known, estimate: usize) -> usize {
        self.asked.min(known.room(known.prompt(estimate)).max(known.least(self.least)))
    }

    /// Learn from the end of a request: the last length that was `refused`, if any, and the reply.
    fn note(&self, estimate: usize, answer: usize, refused: Option<usize>, result: &Result<ModelReply, HarnessError>) {
        let mut known = self.known();
        match result {
            Ok(reply) => {
                if let Some(counted) = reply.usage.as_ref().map(|usage| usage.prompt_tokens).filter(|&n| n > 0) {
                    known.tokens_per_estimate = counted as f64 / estimate.max(1) as f64;
                }
                let prompt = known.prompt(estimate);
                // With the true size of the prompt this should have fitted, so the window is smaller.
                if refused.is_some_and(|refused| prompt + refused <= known.window) {
                    known.window = prompt + answer;
                }
            }
            // The harness now goes on with less text. What it leaves out must not become a longer answer.
            Err(e) if is_context_too_long(e) => {
                if let Some(limit) = eva_harness::stated_context_limit(e) {
                    known.window = known.window.min(limit);
                } else if known.prompt(estimate) <= known.window {
                    known.window = known.window.min(known.prompt(estimate) * 3 / 4);
                }
            }
            Err(_) => {}
        }
    }
}

impl Model for FittedModel {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.complete_stream(messages, tools, &AtomicBool::new(false), on_text, &mut |_| {})
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let estimate = TokenEstimator::raw_estimate_request(messages, tools);
        let mut answer = self.first_length(estimate);
        let mut refused = None;
        let shown = Cell::new(false);
        let mut text = |piece: &str| {
            shown.set(true);
            on_text(piece);
        };
        let mut thinking = |piece: &str| {
            // An empty piece is only a sign of life.
            shown.set(shown.get() || !piece.is_empty());
            on_thinking(piece);
        };
        loop {
            let result = if answer < self.asked {
                self.shorter(answer)?.complete_stream(messages, tools, cancel, &mut text, &mut thinking)
            } else {
                self.inner.complete_stream(messages, tools, cancel, &mut text, &mut thinking)
            };
            // The credit of an account has to cover the longest answer, not the one that comes.
            let too_dear = matches!(&result, Err(HarnessError::ModelHttp { status: 402, .. }));
            if !shown.get() && too_dear && answer > self.usual {
                answer = self.usual;
                continue;
            }
            // What a person has seen must not come a second time.
            if !shown.get() {
                if let Err(err) = &result {
                    if is_context_too_long(err) && !eva_harness::prompt_exceeds_window(err) {
                        if let Some(next) = self.next_length(estimate, answer, err) {
                            refused = Some(answer);
                            answer = next;
                            continue;
                        }
                    }
                }
            }
            self.note(estimate, answer, refused, &result);
            return result;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows a piece of the answer and then says that the window is full.
    struct FullHalfway;

    impl Model for FullHalfway {
        fn complete(&self, _: &[Message], _: &[ToolSpec], on_text: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            on_text("Half an answer");
            Err(HarnessError::Model("context_length_exceeded".into()))
        }
    }

    #[test]
    fn a_request_is_not_sent_again_after_its_answer_started() {
        let kind = LaneKind::OpenAi {
            // Nothing listens here. A second request would fail in another way.
            base_url: "http://127.0.0.1:1".into(),
            model: "example".into(),
            api_key: String::new(),
            service: String::new(),
        };
        let lane = Lane {
            id: "local".into(),
            label: "Local".into(),
            enabled: true,
            kind,
            limits: Default::default(),
            purposes: Vec::new(),
            read_only: false,
        };
        let model = FittedModel {
            inner: Box::new(FullHalfway),
            lane,
            purpose: ModelPurpose::Reasoning,
            options: LaneModelOptions::default(),
            asked: 8_192,
            usual: 8_192,
            least: 512,
            known: Mutex::new(Known { window: 8_192, guess: true, tokens_per_estimate: 1.0 }),
        };
        let mut shown = String::new();
        let error = model.complete(&[Message::user("Hello")], &[], &mut |piece| shown.push_str(piece)).unwrap_err();
        assert_eq!(shown, "Half an answer");
        assert!(is_context_too_long(&error), "{error}");
    }

    #[test]
    fn own_server_guess_uses_quarter_of_32k_without_changing_hosted_or_explicit_limits() {
        let make_lane = |base_url: &str, model: &str, api_key: &str, service: &str| Lane {
            id: "demo".into(),
            label: "Demo".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: base_url.into(),
                model: model.into(),
                api_key: api_key.into(),
                service: service.into(),
            },
            limits: Default::default(),
            purposes: Vec::new(),
            read_only: false,
        };
        let default = LaneModelOptions::default();
        let assumed_32k = Window { tokens: OWN_SERVER_ASSUMED, source: WindowSource::Assumed };

        // Own servers without a reported size get a quarter of the 32K guess, with or without a key.
        for (address, key) in [
            ("http://127.0.0.1:8080/v1", ""),
            ("http://127.0.0.1:8080/v1", "secret"),
            ("http://192.0.2.10:8080/v1", ""),
            ("http://192.0.2.10:8080/v1", "secret"),
        ] {
            let lane = make_lane(address, "example", key, "");
            assert_eq!(longest_answer(&default, &lane, "example", &assumed_32k), 8_192, "{address} {key}");
        }

        // A higher usual answer stays as it is and is not raised further.
        let own = make_lane("http://127.0.0.1:8080/v1", "example", "", "");
        let higher = LaneModelOptions { default_answer_budget: 12_000, ..Default::default() };
        assert_eq!(longest_answer(&higher, &own, "example", &assumed_32k), 12_000);
        let mut with_thinking = own.clone();
        with_thinking.limits.thinking_headroom_tokens = 10_000;
        assert_eq!(longest_answer(&default, &with_thinking, "example", &assumed_32k), 12_048);

        // Explicit output and window limits are honored.
        for explicit in [1_024, 3_000] {
            let mut capped = own.clone();
            capped.limits.max_output_tokens = Some(explicit);
            assert_eq!(longest_answer(&default, &capped, "example", &assumed_32k), explicit as usize);
        }
        assert_eq!(longest_answer(&default, &own, "example", &Window { tokens: 4_096, source: WindowSource::Setting }), 2_048);
        assert_eq!(longest_answer(&default, &own, "example", &Window { tokens: 8_192, source: WindowSource::Setting }), 4_096);
        assert_eq!(longest_answer(&default, &own, "example", &Window { tokens: 131_072, source: WindowSource::Server }), 32_000);

        // Hosted providers and relayed unknown services keep their existing answer caps.
        let openai_unlisted = make_lane("https://api.openai.com/v1", "chatgpt-demo", "demo-key", "");
        assert_eq!(
            longest_answer(&default, &openai_unlisted, "chatgpt-demo", &Window { tokens: 65_536, source: WindowSource::Assumed }),
            2_048
        );
        let openai_known = make_lane("https://api.openai.com/v1", "gpt-4o", "demo-key", "");
        assert_eq!(
            longest_answer(&default, &openai_known, "gpt-4o", &Window { tokens: 128_000, source: WindowSource::Usual }),
            16_384
        );
        let hosted_https = make_lane("https://window.example.com/v1", "demo/unheard-of", "demo-key", "");
        assert_eq!(
            longest_answer(&default, &hosted_https, "demo/unheard-of", &Window { tokens: 65_536, source: WindowSource::Assumed }),
            2_048
        );
        let relay = make_lane("http://127.0.0.1:50000/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/v1", "example", "held", "");
        assert_eq!(
            longest_answer(&default, &relay, "example", &Window { tokens: 8_192, source: WindowSource::Assumed }),
            2_048
        );
    }
}
