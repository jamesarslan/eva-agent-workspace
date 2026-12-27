//! What a conversation has used and how fast it goes: the numbers of the status line. This is the
//! only place where they are made. What nobody said is missing, never guessed and never 0.

use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eva_harness::{crowd, HarnessEvent, ModelProgress, Usage, UsageObserver};
use eva_model_api::Service;
use eva_router::{Lane, LaneKind};
use serde::{Deserialize, Serialize};

use crate::event::{LaneEvent, TurnEvent};
use crate::facts::runs_nearby;
use crate::prices::{lane_model_price, ModelPrice};

thread_local! {
    /// Side requests such as `/btw` share a model client; their progress must not reach the
    /// running turn's work line.
    static QUIET_PROGRESS: Cell<bool> = const { Cell::new(false) };
}

/// Run `work` on this thread without letting its model progress reach the meter or work line.
pub fn without_progress<T>(work: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            QUIET_PROGRESS.with(|flag| flag.set(self.0));
        }
    }
    let was = QUIET_PROGRESS.with(|flag| flag.replace(true));
    let _reset = Reset(was);
    work()
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The numbers of one conversation. An older Eva leaves out what she does not know.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gauges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading: Option<Reading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<Speed>,
    /// Of this conversation.
    pub tokens: Tokens,
    /// Of this turn.
    pub turn: Tokens,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    /// Conversation spend and plan worth kept strictly apart (never added together).
    #[serde(default, skip_serializing_if = "Spend::is_empty")]
    pub spend: Spend,
    /// This turn's spend and plan worth kept strictly apart.
    #[serde(default, skip_serializing_if = "Spend::is_empty")]
    pub turn_spend: Spend,
    /// The model is not on a computer of the person and no price is known for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cost_unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Limits of a plan, when reported by the program or service.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<Limit>,
}

/// Separate money really paid vs public-list worth inside a plan vs free local usage.
/// Plan worth and money really paid are NEVER added together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spend {
    /// Money really paid via an API key (`None` when nothing was paid or any paid call had unknown price).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub paid_used: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub paid_up_to: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub paid_unknown: bool,
    /// Public-list worth of tokens used inside a plan (`None` when no plan was used or any plan call had unknown price).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_worth: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub plan_used: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub plan_up_to: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub plan_unknown: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub free: bool,
}

impl Spend {
    pub fn is_empty(&self) -> bool {
        !self.paid_used && !self.plan_used && !self.free && !self.paid_unknown && !self.plan_unknown
    }

    /// Whether any real-money (API-key / paid-account) call has been recorded in this spend.
    pub fn has_paid(&self) -> bool {
        self.paid_used || self.paid_unknown
    }

    /// Whether any subscription-plan call has been recorded in this spend.
    pub fn has_plan(&self) -> bool {
        self.plan_used || self.plan_unknown
    }

    fn record_free(&mut self) {
        self.free = true;
    }

    fn record_paid(&mut self, dollars: Option<f64>, up_to: bool) {
        self.paid_used = true;
        match dollars {
            Some(amount) if !self.paid_unknown => {
                self.paid = Some(self.paid.unwrap_or(0.0) + amount);
                self.paid_up_to |= up_to;
            }
            _ => {
                self.paid_unknown = true;
                self.paid = None;
            }
        }
    }

    fn record_plan(&mut self, worth: Option<f64>, up_to: bool) {
        self.plan_used = true;
        match worth {
            Some(amount) if !self.plan_unknown => {
                self.plan_worth = Some(self.plan_worth.unwrap_or(0.0) + amount);
                self.plan_up_to |= up_to;
            }
            _ => {
                self.plan_unknown = true;
                self.plan_worth = None;
            }
        }
    }
}

/// How full the conversation is, in tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Context {
    pub used: u64,
    /// What there is room for. At this point `of` happens.
    pub room: u64,
    /// What the model can hold at most.
    pub window: u64,
    /// Counted by Eva, not by the model.
    pub about: bool,
    pub of: Of,
}

/// What a full conversation means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Of {
    /// Eva makes it shorter by herself.
    #[default]
    Shorten,
    /// The model holds no more.
    #[serde(other)]
    Window,
}

/// How much of a request the server has read, in tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub done: u64,
    pub total: u64,
}

/// How many tokens a second the model writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    pub per_second: f64,
    /// The server says it while it writes. Otherwise Eva worked it out from the last answer.
    pub live: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    /// What the model read anew.
    pub read: u64,
    /// What it had read before and used again.
    pub reused: u64,
    pub written: u64,
    /// The answers that these numbers are of.
    pub requests: u32,
}

impl Tokens {
    /// What came since `before`, which is an earlier count of the same conversation.
    pub fn since(&self, before: &Tokens) -> Tokens {
        Tokens {
            read: self.read.saturating_sub(before.read),
            reused: self.reused.saturating_sub(before.reused),
            written: self.written.saturating_sub(before.written),
            requests: self.requests.saturating_sub(before.requests),
        }
    }

    fn add(&mut self, usage: &Usage) {
        let reused = usage.cached_tokens.min(usage.prompt_tokens);
        self.read += usage.prompt_tokens - reused;
        self.reused += reused;
        self.written += usage.completion_tokens;
        self.requests += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub kind: CostKind,
    #[serde(default)]
    pub dollars: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostKind {
    /// The model runs nearby, or its service takes nothing for it.
    Free,
    /// The person pays for a plan and not for this.
    Plan,
    Price,
    /// Tokens were used again, and the lower price for those is not known.
    UpTo,
    /// Another program worked it out.
    About,
    /// From a newer Eva.
    #[serde(other)]
    Unknown,
}

/// The places of a model server that this Eva uses. Nobody knows what others use there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub taken: u32,
    pub of: u32,
    /// Requests that wait in Eva for a place.
    pub line: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub used_percent: f64,
    pub resets_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// Fewer tokens, or less time, say nothing about the speed.
const ENOUGH_TOKENS: u64 = 20;
const ENOUGH_TIME: Duration = Duration::from_secs(1);

/// Who pays for a request, along with the public list price when known.
#[derive(Clone, Copy, PartialEq)]
enum Pays {
    Nobody,
    Plan(Option<ModelPrice>),
    Person(ModelPrice),
    /// External CLI/ACP program billed on a paid account that reports its own cost.
    ExternalPaid,
    NotKnown,
}

#[derive(Default)]
enum Active {
    #[default]
    None,
    Lane(Lane),
    Program { in_plan: bool },
}

fn pays(lane: &Lane) -> Pays {
    if matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. }) {
        return Pays::Plan(lane_model_price(lane));
    }
    if runs_nearby(lane) {
        return Pays::Nobody;
    }
    match lane_model_price(lane) {
        Some(price) if price.is_free() => Pays::Nobody,
        Some(price) => Pays::Person(price),
        None => Pays::NotKnown,
    }
}

/// Counts one conversation. The only place where these numbers are made.
#[derive(Default)]
pub struct Meter {
    now: Gauges,
    active: Active,
    /// The server said its speed for the answer that comes now.
    speed_is_live: bool,
    /// The current active lane reported its own USD cost on its last answer (e.g. canonical
    /// OpenRouter `usage.cost`), so cost is known even without a fixed per-token list price.
    active_cost_reported: bool,
    spend: Spend,
    turn_spend: Spend,
}

impl Meter {
    pub fn new() -> Self {
        Self::default()
    }

    fn active_lane(&self) -> Option<&Lane> {
        match &self.active {
            Active::Lane(lane) => Some(lane),
            Active::None | Active::Program { .. } => None,
        }
    }

    fn active_pays(&self) -> Option<Pays> {
        match &self.active {
            Active::None => None,
            Active::Lane(lane) => Some(pays(lane)),
            Active::Program { in_plan: true } => Some(Pays::Plan(None)),
            Active::Program { in_plan: false } => Some(Pays::ExternalPaid),
        }
    }

    /// This model answers now. It holds `window` tokens, and at `room` Eva makes the conversation
    /// shorter.
    pub fn lane(&mut self, lane: &Lane, window: usize, room: usize) {
        let different = match &self.active {
            Active::Lane(before) => before.kind != lane.kind,
            Active::Program { .. } => true,
            Active::None => false,
        };
        if matches!(self.active, Active::None) || different {
            self.now.speed = None;
            self.active_cost_reported = false;
        }
        self.now.model = Some(lane.display_label(&lane.id).to_string()).filter(|label| !label.is_empty());
        self.now.effort = Some(lane.effort()).filter(|effort| !effort.is_empty());
        self.now.reading = None;
        if let Some(context) = &mut self.now.context {
            let resized = (context.window > 0 && context.window != window as u64)
                || (context.room > 0 && context.room != room as u64);
            // Switching models or windows invalidates the earlier exact server count.
            if context.used > 0 && (different || resized) {
                context.about = true;
            }
            (context.window, context.room) = (window as u64, room as u64);
        } else {
            self.now.context = Some(Context { window: window as u64, room: room as u64, ..Context::default() });
        }
        self.active = Active::Lane(lane.clone());
    }

    /// An external vendor program answers now (`in_plan`: covered by a subscription plan rather than
    /// a pay-as-you-go account).
    pub fn program(&mut self, in_plan: bool) {
        let different = !matches!(self.active, Active::Program { in_plan: was } if was == in_plan);
        if different {
            self.now.speed = None;
            self.active_cost_reported = false;
        }
        self.now.reading = None;
        if let Some(context) = &mut self.now.context {
            if context.used > 0 && different {
                context.about = true;
            }
        }
        self.active = Active::Program { in_plan };
    }

    /// One answer of the conversation ended. `wrote`: from its first piece to its end.
    pub fn usage(&mut self, usage: Option<&Usage>, wrote: Option<Duration>, thought_shown: bool) {
        self.usage_with_cost(usage, None, wrote, thought_shown);
    }

    /// Like [`Self::usage`], with an optional provider-reported USD cost for this reply (such as
    /// canonical OpenRouter `usage.cost`).
    pub fn usage_with_cost(
        &mut self,
        usage: Option<&Usage>,
        reported_cost: Option<f64>,
        wrote: Option<Duration>,
        thought_shown: bool,
    ) {
        let live = std::mem::take(&mut self.speed_is_live);
        self.now.reading = None;
        self.spent_with_cost(None, usage, reported_cost);
        let Some(usage) = usage.filter(|usage| counted(usage)) else { return };
        if let Some(context) = &mut self.now.context {
            (context.used, context.about) = (usage.prompt_tokens + usage.completion_tokens, false);
        }
        if live || usage.completion_tokens < ENOUGH_TOKENS || !self.clock_sees_all(thought_shown) {
            return;
        }
        if let Some(time) = wrote.filter(|time| *time >= ENOUGH_TIME) {
            self.now.speed = Some(Speed { per_second: usage.completion_tokens as f64 / time.as_secs_f64(), live: false });
        }
    }

    /// A model that thinks without showing it is counted for tokens that no clock saw. Only a
    /// server nearby shows everything it writes; a vendor's own interface shows a short version.
    fn clock_sees_all(&self, thought_shown: bool) -> bool {
        self.active_lane().is_some_and(|lane| {
            let own_words = matches!(lane.kind, LaneKind::OpenAi { .. }) && Service::at(lane.kind.service_url()).is_none();
            runs_nearby(lane) || (thought_shown && own_words)
        })
    }

    /// One answer beside the conversation ended: a summary, or one of a helper, whose model is
    /// `lane`. It counts for tokens and cost, and not for how full the conversation is.
    pub fn spent(&mut self, lane: Option<&Lane>, usage: Option<&Usage>) {
        self.spent_with_cost(lane, usage, None);
    }

    /// Like [`Self::spent`], preferring a valid provider-reported USD cost for canonical
    /// OpenRouter paid lanes when available.
    pub fn spent_with_cost(&mut self, lane: Option<&Lane>, usage: Option<&Usage>, reported_cost: Option<f64>) {
        let target_lane = lane.or_else(|| self.active_lane());
        let pays = match lane {
            Some(lane) => pays(lane),
            None => self.active_pays().unwrap_or(Pays::NotKnown),
        };
        let canonical_openrouter = target_lane.is_some_and(|l| {
            matches!(l.kind, LaneKind::OpenAi { .. })
                && crate::prices::is_canonical_openrouter(l.kind.service_url())
        });
        let reported = reported_cost
            .filter(|&dollars| canonical_openrouter && dollars.is_finite() && dollars >= 0.0);
        let usage = usage.filter(|usage| counted(usage));
        let split = usage.map(|u| {
            let reused = u.cached_tokens.min(u.prompt_tokens);
            (u.prompt_tokens - reused, reused, u.completion_tokens)
        });
        if let Some(usage) = usage {
            self.now.tokens.add(usage);
            self.now.turn.add(usage);
        }
        match (pays, split, reported) {
            (Pays::Nobody, _, _) => {
                self.spend.record_free();
                self.turn_spend.record_free();
            }
            (Pays::Plan(Some(price)), Some((read, reused, written)), _) => {
                let (worth, up_to) = price.dollars(read, reused, written);
                self.spend.record_plan(Some(worth), up_to);
                self.turn_spend.record_plan(Some(worth), up_to);
            }
            (Pays::Plan(_), _, _) => {
                self.spend.record_plan(None, false);
                self.turn_spend.record_plan(None, false);
            }
            (Pays::Person(_) | Pays::NotKnown, _, Some(dollars)) => {
                self.spend.record_paid(Some(dollars), false);
                self.turn_spend.record_paid(Some(dollars), false);
                if lane.is_none() {
                    self.active_cost_reported = true;
                }
            }
            (Pays::Person(price), Some((read, reused, written)), None) => {
                let (dollars, up_to) = price.dollars(read, reused, written);
                self.spend.record_paid(Some(dollars), up_to);
                self.turn_spend.record_paid(Some(dollars), up_to);
            }
            (Pays::Person(_), None, None) | (Pays::ExternalPaid, _, _) | (Pays::NotKnown, _, None) => {
                self.spend.record_paid(None, false);
                self.turn_spend.record_paid(None, false);
                if lane.is_none() {
                    self.active_cost_reported = false;
                }
            }
        }
    }

    /// Record tokens and an already-computed dollar amount from an external program (such as Claude
    /// Code's `total_cost_usd` or ACP's `usage_update`).
    pub fn record_external(&mut self, usage: Option<&Usage>, dollars: Option<f64>, in_plan: bool) {
        if let Some(usage) = usage.filter(|u| counted(u)) {
            self.now.tokens.add(usage);
            self.now.turn.add(usage);
        }
        if in_plan {
            self.spend.record_plan(dollars, false);
            self.turn_spend.record_plan(dollars, false);
        } else {
            self.spend.record_paid(dollars, false);
            self.turn_spend.record_paid(dollars, false);
        }
    }

    /// Record exact context fullness reported by an external program (`used` tokens out of `size`).
    pub fn set_context(&mut self, used: u64, size: u64) {
        if size > 0 {
            self.now.context = Some(Context {
                used,
                room: size,
                window: size,
                about: false,
                of: Of::Window,
            });
        }
    }

    pub fn reading(&mut self, done: u64, total: u64) {
        self.now.reading = (done < total).then_some(Reading { done, total });
    }

    /// The server says how fast it writes.
    pub fn live_speed(&mut self, per_second: f64) {
        self.speed_is_live = true;
        self.now.reading = None;
        self.now.speed = Some(Speed { per_second, live: true });
    }

    /// Eva made the conversation shorter, or counted an opened chat before the next answer.
    pub fn shortened(&mut self, tokens_after: usize) {
        if let Some(context) = &mut self.now.context {
            (context.used, context.about) = (tokens_after as u64, true);
        } else if tokens_after > 0 {
            self.now.context = Some(Context { used: tokens_after as u64, about: true, ..Context::default() });
        }
    }

    /// The model holds less than it said.
    fn holds_less(&mut self, window: usize) {
        if let Some(context) = &mut self.now.context {
            if context.window > 0 {
                context.room = context.room * window as u64 / context.window;
            }
            context.window = window as u64;
        }
    }

    /// Go on with what was counted before this conversation was closed.
    fn resume(&mut self, kept: Gauges) {
        self.now.tokens = kept.tokens;
        if let Some(context) = kept.context {
            match &mut self.now.context {
                // The model that answers now may hold another number of tokens.
                Some(now) => now.used = context.used,
                none => *none = Some(context),
            }
            self.now.context.iter_mut().for_each(|context| context.about = true);
        }
        if !kept.spend.is_empty() {
            self.spend = kept.spend;
            if kept.cost_unknown && !self.spend.paid_unknown && !self.spend.plan_unknown {
                self.spend.paid_unknown = true;
                self.spend.paid = None;
            }
        } else {
            self.spend = Spend::default();
            if kept.cost_unknown {
                self.spend.paid_unknown = true;
            }
            if let Some(Cost { kind, dollars }) = kept.cost {
                match kind {
                    CostKind::Price => {
                        self.spend.paid_used = true;
                        if !kept.cost_unknown {
                            self.spend.paid = Some(dollars);
                        }
                    }
                    CostKind::UpTo => {
                        self.spend.paid_used = true;
                        self.spend.paid_up_to = true;
                        if !kept.cost_unknown {
                            self.spend.paid = Some(dollars);
                        }
                    }
                    CostKind::Plan => {
                        self.spend.plan_used = true;
                        if dollars > 0.0 {
                            self.spend.plan_worth = Some(dollars);
                        }
                    }
                    CostKind::Free => self.spend.free = true,
                    CostKind::About | CostKind::Unknown => {}
                }
            }
        }
    }

    pub fn begin_turn(&mut self) {
        self.now.turn = Tokens::default();
        self.turn_spend = Spend::default();
        self.now.speed = None;
        self.now.reading = None;
        self.speed_is_live = false;
    }

    pub fn set_limits(&mut self, limits: Vec<Limit>) {
        self.now.limits = limits;
    }

    pub fn now(&self) -> Gauges {
        let mut now = self.now.clone();
        now.context = now.context.filter(|context| context.used > 0 && context.room > 0);
        let active = self.active_pays();
        now.cost = self.cost();
        let mut spend = self.spend;
        // Switching away from a free model stops reporting "free" while preserving all past
        // tokens, paid money, and plan worth already recorded in this conversation.
        if active.is_some_and(|p| !matches!(p, Pays::Nobody)) {
            spend.free = false;
        }
        now.spend = spend;
        now.turn_spend = self.turn_spend;
        now.cost_unknown = self.spend.paid_unknown
            || (matches!(active, Some(Pays::NotKnown)) && !self.active_cost_reported);
        now.place = self.active_lane().and_then(place);
        now
    }

    fn cost(&self) -> Option<Cost> {
        let now = self.active_pays();
        if self.spend.paid_unknown {
            return None;
        }
        if let Some(dollars) = self.spend.paid {
            let kind = if self.spend.paid_up_to { CostKind::UpTo } else { CostKind::Price };
            return Some(Cost { kind, dollars });
        }
        if matches!(now, Some(Pays::Plan(_))) || self.spend.plan_used {
            return Some(Cost { kind: CostKind::Plan, dollars: self.spend.plan_worth.unwrap_or(0.0) });
        }
        if matches!(now, Some(Pays::Nobody)) || (self.spend.free && now.is_none()) {
            return Some(Cost { kind: CostKind::Free, dollars: 0.0 });
        }
        None
    }
}

fn counted(usage: &Usage) -> bool {
    usage.prompt_tokens > 0 || usage.completion_tokens > 0
}

fn place(lane: &Lane) -> Option<Place> {
    let LaneKind::OpenAi { base_url, model, .. } = &lane.kind else { return None };
    let crowd = crowd(base_url, model.trim())?;
    Some(Place { taken: crowd.taken as u32, of: crowd.places as u32, line: crowd.waiting as u32 })
}

/// Hears new numbers.
type Tell = Arc<dyn Fn(Gauges) + Send + Sync>;

/// While a model reads or writes, new numbers go out this often.
const PACE: Duration = Duration::from_secs(1);

/// A [`Meter`] that the parts of a running turn fill from their threads. Copies share it.
#[derive(Clone, Default)]
pub struct LiveMeter {
    meter: Arc<Mutex<Meter>>,
    tell: Option<Tell>,
    told: Arc<Mutex<Option<Instant>>>,
}

impl LiveMeter {
    /// The same numbers, and `tell` hears of every change: at once after an answer, and at most
    /// once a second meanwhile.
    pub fn telling(&self, tell: impl Fn(Gauges) + Send + Sync + 'static) -> Self {
        Self { meter: Arc::clone(&self.meter), tell: Some(Arc::new(tell)), told: Arc::default() }
    }

    fn meter(&self) -> MutexGuard<'_, Meter> {
        self.meter.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now(&self) -> Gauges {
        self.meter().now()
    }

    fn change(&self, at_once: bool, change: impl FnOnce(&mut Meter)) {
        change(&mut self.meter());
        let Some(tell) = &self.tell else { return };
        {
            let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
            if !at_once && told.is_some_and(|at| at.elapsed() < PACE) {
                return;
            }
            *told = Some(Instant::now());
        }
        tell(self.now());
    }

    pub fn begin_turn(&self) {
        self.change(false, Meter::begin_turn);
    }

    /// Another conversation, with the same model.
    pub fn start_over(&self) {
        self.change(true, |meter| {
            let before = std::mem::take(meter);
            match &before.active {
                Active::Lane(lane) => {
                    if let Some(context) = &before.now.context {
                        meter.lane(lane, context.window as usize, context.room as usize);
                        meter.now.effort = before.now.effort;
                    }
                }
                Active::Program { in_plan } => meter.program(*in_plan),
                Active::None => {}
            }
        });
    }

    /// The conversation was closed and is open again. `kept` is what [`LiveMeter::now`] said then.
    pub fn resume(&self, kept: Gauges) {
        self.change(true, |meter| meter.resume(kept));
    }

    /// `lane` answers now, with this `effort` when the server knows better than the lane.
    pub fn lane(&self, lane: &Lane, window: usize, room: usize, effort: &str) {
        self.change(true, |meter| {
            meter.lane(lane, window, room);
            if !effort.is_empty() {
                meter.now.effort = Some(effort.to_string());
            }
        });
    }

    /// An external vendor program answers now (`in_plan`: subscription plan vs paid account).
    pub fn program(&self, in_plan: bool) {
        self.change(true, |meter| meter.program(in_plan));
    }

    /// For the harness of the conversation itself.
    pub fn observer(&self) -> UsageObserver {
        let own = self.clone();
        Arc::new(move |usage, answered| {
            let reported = eva_harness::reported_cost();
            own.change(true, |meter| match answered {
                Some(answered) => meter.usage_with_cost(usage, reported, answered.wrote, answered.thought_shown),
                None => meter.spent_with_cost(None, usage, reported),
            });
        })
    }

    /// An answer of another model, such as that of a helper.
    pub fn spent(&self, lane: &Lane, usage: Option<&Usage>) {
        let reported = eva_harness::reported_cost();
        self.change(true, |meter| meter.spent_with_cost(Some(lane), usage, reported));
    }

    /// Update the known plan quota windows on this conversation's gauges.
    pub fn set_limits(&self, limits: Vec<Limit>) {
        self.change(true, |meter| meter.set_limits(limits));
    }

    /// Record usage reported directly by an external CLI/ACP program.
    pub fn record_external(&self, usage: Option<&Usage>, dollars: Option<f64>, in_plan: bool) {
        self.change(true, |meter| meter.record_external(usage, dollars, in_plan));
    }

    /// Record exact context fullness reported by an external program.
    pub fn set_context(&self, used: u64, size: u64) {
        self.change(true, |meter| meter.set_context(used, size));
    }

    /// For the model of the conversation itself.
    pub fn on_progress(&self) -> Arc<dyn Fn(ModelProgress) + Send + Sync> {
        let own = self.clone();
        Arc::new(move |progress| {
            if QUIET_PROGRESS.with(Cell::get) {
                return;
            }
            own.change(false, |meter| match progress {
                ModelProgress::Reads { done, total } => meter.reading(done, total),
                ModelProgress::Writes { per_second } => meter.live_speed(per_second),
            });
        })
    }

    /// Takes what the events of a turn say. `lanes` are the models that it can use.
    pub fn hears(&self, event: &TurnEvent, lanes: &[Lane]) {
        match event {
            TurnEvent::Lane(LaneEvent::LaneStarted { lane_id, window, room, effort, .. }) => {
                if let Some(lane) = lanes.iter().find(|lane| lane.id == *lane_id) {
                    let effort = effort.as_ref().map_or("", |effort| effort.level.as_str());
                    self.lane(lane, window.map_or(0, |window| window.tokens), *room, effort);
                }
            }
            TurnEvent::Lane(_) => {}
            TurnEvent::Harness(event) => self.hears_harness(event),
        }
    }

    /// A person made the conversation shorter between two messages.
    pub fn shortened(&self, tokens_after: usize) {
        self.change(true, |meter| meter.shortened(tokens_after));
    }

    pub fn hears_harness(&self, event: &HarnessEvent) {
        match event {
            HarnessEvent::ContextCompacted { tokens_after, .. } => self.change(true, |meter| meter.shortened(*tokens_after)),
            HarnessEvent::ContextWindowLowered { new_window, .. } => self.change(true, |meter| meter.holds_less(*new_window)),
            HarnessEvent::TextDelta { .. } | HarnessEvent::ThinkingDelta { .. } if self.meter().now.reading.is_some() => {
                self.change(true, |meter| meter.now.reading = None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_endpoints::ModelFacts;
    use eva_harness::Answered;

    fn lane(base_url: &str, service: &str, model: &str) -> Lane {
        Lane {
            id: "demo".into(),
            label: "Demo 32B".into(),
            enabled: true,
            kind: LaneKind::OpenAi { base_url: base_url.into(), model: model.into(), api_key: String::new(), service: service.into() },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        }
    }

    fn near() -> Lane {
        lane("http://192.0.2.10:9/v1", "", "demo-32b")
    }

    fn usage(read: u64, reused: u64, written: u64) -> Usage {
        Usage { prompt_tokens: read, completion_tokens: written, total_tokens: read + written, cached_tokens: reused }
    }

    fn price(model: &str, read: f64, written: f64) -> (String, ModelFacts) {
        (model.into(), ModelFacts { input_price: Some(read), output_price: Some(written), ..Default::default() })
    }

    const SECONDS: Option<Duration> = Some(Duration::from_secs(2));

    #[test]
    fn a_conversation_that_is_opened_again_goes_on_counting() {
        let paid = lane("https://api.example.com/v1", "", "demo-model");
        crate::learn_facts("https://api.example.com/v1", vec![price("demo-model", 1.0, 2.0)]);
        let before = LiveMeter::default();
        before.lane(&paid, 40_000, 30_000, "");
        before.observer()(Some(&usage(9_000, 0, 1_000)), Some(Answered { wrote: SECONDS, thought_shown: false }));
        let kept: Gauges = serde_json::from_str(&serde_json::to_string(&before.now()).unwrap()).unwrap();
        assert!(kept.cost.is_some_and(|cost| cost.dollars > 0.0));

        let again = LiveMeter::default();
        again.resume(kept.clone());
        let now = again.now();
        assert_eq!((now.tokens, now.cost), (kept.tokens, kept.cost));
        let context = now.context.unwrap();
        assert_eq!((context.used, context.room, context.about), (10_000, 30_000, true));
        // The next answer is added, and another model has room of its own.
        again.lane(&paid, 80_000, 60_000, "");
        again.observer()(Some(&usage(11_000, 10_000, 500)), Some(Answered { wrote: SECONDS, thought_shown: false }));
        let now = again.now();
        assert_eq!((now.tokens.requests, now.tokens.written, now.context.unwrap().room), (2, 1_500, 60_000));
        assert_eq!(now.cost.unwrap().kind, CostKind::UpTo);
        assert!(now.cost.unwrap().dollars > kept.cost.unwrap().dollars);
        // What nobody could price stays unknown.
        let unknown = LiveMeter::default();
        unknown.resume(Gauges { cost_unknown: true, ..kept });
        assert!(unknown.now().cost_unknown && unknown.now().cost.is_none());
    }

    #[test]
    fn a_conversation_with_several_requests_counts_what_was_read_anew() {
        let mut meter = Meter::new();
        meter.lane(&lane("http://127.0.0.1:9/v1", "", "demo-32b"), 40_000, 30_000);
        let start = meter.now();
        assert_eq!((start.context, start.tokens), (None, Tokens::default()), "nothing is known before the first answer");
        assert_eq!(start.cost, Some(Cost { kind: CostKind::Free, dollars: 0.0 }));
        meter.usage(Some(&usage(9_000, 0, 100)), SECONDS, false);
        meter.usage(Some(&usage(9_300, 9_000, 200)), SECONDS, false);
        let now = meter.now();
        assert_eq!(now.tokens, Tokens { read: 9_300, reused: 9_000, written: 300, requests: 2 });
        // The last request alone holds the whole conversation.
        assert_eq!(now.context, Some(Context { used: 9_500, room: 30_000, window: 40_000, about: false, of: Of::Shorten }));
        assert_eq!(now.speed, Some(Speed { per_second: 100.0, live: false }));
        meter.begin_turn();
        // A summary, a helper and a server that counts nothing change nothing of the context.
        meter.spent(None, Some(&usage(8_000, 0, 500)));
        meter.usage(None, None, false);
        let now = meter.now();
        assert_eq!((now.tokens.read, now.turn.read, now.turn.requests), (17_300, 8_000, 1));
        assert_eq!((now.context.unwrap().used, now.speed), (9_500, None));
    }

    #[test]
    fn shortening_shows_eva_s_own_count_until_the_next_answer() {
        let mut meter = Meter::new();
        meter.lane(&near(), 40_000, 30_000);
        meter.usage(Some(&usage(29_000, 0, 500)), None, false);
        meter.shortened(9_000);
        assert_eq!(meter.now().context.map(|c| (c.used, c.about)), Some((9_000, true)));
        meter.usage(Some(&usage(8_700, 0, 500)), None, false);
        assert_eq!(meter.now().context.map(|c| (c.used, c.about)), Some((9_200, false)));
        meter.holds_less(20_000);
        assert_eq!(meter.now().context.map(|c| (c.window, c.room)), Some((20_000, 15_000)));
    }

    #[test]
    fn a_cost_is_only_told_when_every_price_is_known() {
        let cost = |used: &[(&Lane, Usage)]| {
            let mut meter = Meter::new();
            for (lane, usage) in used {
                meter.lane(lane, 40_000, 30_000);
                meter.usage(Some(usage), None, false);
            }
            meter.now().cost.map(|cost| (cost.kind, (cost.dollars * 1e6).round() as u64))
        };
        let home = lane("http://127.0.0.1:9/v1", "", "demo");
        let service = "https://paid.example.com/v1";
        crate::learn_facts(service, vec![price("paid", 2.0, 10.0), price("gift", 0.0, 0.0)]);
        let (paid, gift) = (lane(service, "", "paid"), lane(service, "", "gift"));
        let silent = lane("https://silent.example.com/v1", "", "demo");
        let once = usage(1_000, 0, 100);
        assert_eq!(cost(&[(&home, once.clone())]), Some((CostKind::Free, 0)));
        assert_eq!(cost(&[(&gift, once.clone())]), Some((CostKind::Free, 0)));
        assert_eq!(cost(&[(&paid, once.clone())]), Some((CostKind::Price, 3_000)));
        assert_eq!(cost(&[(&paid, once.clone()), (&paid, usage(1_000, 900, 100))]), Some((CostKind::UpTo, 6_000)));
        // A change of the model: the first part keeps its price.
        assert_eq!(cost(&[(&paid, once.clone()), (&home, once.clone())]), Some((CostKind::Price, 3_000)));
        assert_eq!(cost(&[(&paid, once.clone()), (&silent, once.clone())]), None);
        assert_eq!(cost(&[(&paid, usage(0, 0, 0))]), None, "an answer that nobody counted");
        let plan = Lane { kind: LaneKind::Codex { model: "demo".into(), bin: "codex".into(), home: String::new() }, ..near() };
        assert_eq!(cost(&[(&plan, once.clone())]), Some((CostKind::Plan, 0)));
    }

    /// Eva's relay listens on this computer, also for a service that costs money.
    #[test]
    fn a_relay_of_eva_is_never_called_free() {
        let relay = format!("http://127.0.0.1:9/{}/v1", "a".repeat(43));
        for (lane, free) in [
            (lane(&relay, "", "demo"), false),
            (lane(&relay, "https://silent.example.com/v1", "demo"), false),
            (lane(&relay, "http://127.0.0.1:8080/v1", "demo"), true),
        ] {
            let mut meter = Meter::new();
            meter.lane(&lane, 40_000, 30_000);
            meter.usage(Some(&usage(1_000, 0, 100)), None, false);
            assert_eq!(meter.now().cost.is_some(), free, "{lane:?}");
        }
    }

    #[test]
    fn a_speed_is_only_told_when_the_clock_saw_every_token() {
        let speed = |lane: &Lane, written, time, shown| {
            let mut meter = Meter::new();
            meter.lane(lane, 40_000, 30_000);
            meter.usage(Some(&usage(1_000, 0, written)), time, shown);
            meter.now().speed.map(|speed| speed.per_second)
        };
        let home = lane("http://127.0.0.1:9/v1", "", "demo");
        let far = lane("https://silent.example.com/v1", "", "demo");
        let vendor = lane("https://api.anthropic.com/v1", "", "demo");
        assert_eq!(speed(&home, 100, SECONDS, false), Some(50.0));
        assert_eq!(speed(&home, 19, SECONDS, false), None);
        assert_eq!(speed(&home, 100, Some(Duration::from_millis(900)), false), None);
        assert_eq!(speed(&home, 100, None, false), None);
        assert_eq!((speed(&far, 100, SECONDS, false), speed(&far, 100, SECONDS, true)), (None, Some(50.0)));
        assert_eq!(speed(&vendor, 100, SECONDS, true), None);

        let mut meter = Meter::new();
        meter.lane(&home, 40_000, 30_000);
        meter.reading(300, 900);
        assert_eq!(meter.now().reading, Some(Reading { done: 300, total: 900 }));
        meter.live_speed(74.2);
        meter.usage(Some(&usage(1_000, 0, 500)), SECONDS, false);
        assert_eq!((meter.now().speed, meter.now().reading), (Some(Speed { per_second: 74.2, live: true }), None));
        // It stays between two requests, and goes when another model answers.
        meter.lane(&home, 40_000, 30_000);
        assert!(meter.now().speed.is_some());
        meter.lane(&far, 40_000, 30_000);
        assert!(meter.now().speed.is_none());
    }

    #[test]
    fn new_numbers_go_out_after_every_answer_and_not_with_every_token() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let copy = Arc::clone(&heard);
        let shared = LiveMeter::default();
        let live = shared.telling(move |gauges| copy.lock().unwrap().push(gauges));
        let home = lane("http://127.0.0.1:9/v1", "", "demo");
        live.lane(&home, 40_000, 30_000, "high");
        let progress = live.on_progress();
        for n in 0..50 {
            progress(ModelProgress::Writes { per_second: n as f64 });
        }
        live.observer()(Some(&usage(1_000, 0, 500)), Some(Answered { wrote: SECONDS, thought_shown: false }));
        live.observer()(Some(&usage(500, 0, 50)), None);
        live.spent(&home, Some(&usage(500, 0, 50)));
        let heard = heard.lock().unwrap();
        assert_eq!(heard.len(), 4);
        assert_eq!(heard[0].effort.as_deref(), Some("high"));
        assert_eq!(heard[1].speed, Some(Speed { per_second: 49.0, live: true }));
        assert_eq!(heard[3].tokens.read, 2_000);
        assert_eq!(shared.now().tokens.read, 2_000, "the numbers outlive the turn");
    }

    #[test]
    fn the_numbers_of_another_eva_are_read_without_the_parts_that_are_not_there() {
        let gauges: Gauges = serde_json::from_str(r#"{"cost":{"kind":"new_kind"},"context":{"used":5,"room":10,"of":"window"},"later":1}"#).unwrap();
        assert_eq!(gauges.cost.map(|cost| cost.kind), Some(CostKind::Unknown));
        assert_eq!(gauges.context.as_ref().map(|c| (c.used, c.of)), Some((5, Of::Window)));
        let words = serde_json::to_string(&Gauges { context: gauges.context, ..Gauges::default() }).unwrap();
        assert!(!words.contains("speed") && !words.contains("limits") && !words.contains("cost_unknown"), "{words}");
        assert_eq!(serde_json::from_str::<Gauges>("{}").unwrap(), Gauges::default());
    }

    #[test]
    fn a_model_change_marks_the_gauge_as_estimated_and_an_early_estimate_waits_for_the_window() {
        let mut meter = Meter::new();
        // Estimate arrives before the model window is known (as in `eva -c`).
        meter.shortened(19_000);
        assert!(meter.now().context.is_none());
        let big = near();
        meter.lane(&big, 200_000, 160_000);
        assert_eq!(meter.now().context.map(|c| (c.used, c.room, c.about)), Some((19_000, 160_000, true)));
        meter.usage(Some(&usage(18_500, 0, 500)), None, false);
        assert_eq!(meter.now().context.map(|c| (c.used, c.room, c.about)), Some((19_000, 160_000, false)));
        // Same lane and window keep the exact server count.
        meter.lane(&big, 200_000, 160_000);
        assert_eq!(meter.now().context.map(|c| c.about), Some(false));
        // Switching to a smaller model recomputes against the new room and marks it "~".
        let small = lane("http://192.0.2.10:9/v1", "", "demo-8b");
        meter.lane(&small, 50_000, 39_000);
        assert_eq!(meter.now().context.map(|c| (c.used, c.room, c.about)), Some((19_000, 39_000, true)));
    }

    #[test]
    fn vertex_and_unpriced_remote_models_mark_cost_unknown_while_local_does_not() {
        let mut meter = Meter::new();
        let vertex_unlisted = Lane {
            kind: LaneKind::Vertex { project_id: "demo".into(), location: "global".into(), model: "gemini-unlisted-demo".into(), fast_model: String::new(), api_key: None, credentials_file: None },
            ..near()
        };
        meter.lane(&vertex_unlisted, 200_000, 160_000);
        let now = meter.now();
        assert!(now.cost.is_none() && now.cost_unknown);
        // Listed Vertex models use the public list price.
        let mut priced_vertex = Meter::new();
        let vertex = Lane {
            kind: LaneKind::Vertex { project_id: "demo".into(), location: "global".into(), model: "gemini-2.5-pro".into(), fast_model: String::new(), api_key: None, credentials_file: None },
            ..near()
        };
        priced_vertex.lane(&vertex, 200_000, 160_000);
        priced_vertex.usage(Some(&usage(10_000, 8_000, 1_000)), None, false);
        assert!(!priced_vertex.now().cost_unknown);
        assert!(priced_vertex.now().cost.is_some_and(|c| c.kind == CostKind::Price && c.dollars > 0.0));
        let mut remote = Meter::new();
        remote.lane(&lane("https://silent.example.com/v1", "", "demo"), 40_000, 30_000);
        assert!(remote.now().cost.is_none() && remote.now().cost_unknown);
        let mut local = Meter::new();
        local.lane(&lane("http://127.0.0.1:9/v1", "", "demo"), 40_000, 30_000);
        assert!(local.now().cost.is_some() && !local.now().cost_unknown);
    }

    #[test]
    fn plan_worth_and_paid_money_are_never_added_together() {
        let mut meter = Meter::new();
        let plan = Lane {
            kind: LaneKind::Codex { model: "gpt-5.4".into(), bin: "codex".into(), home: String::new() },
            ..near()
        };
        let paid_service = "https://paid-separate.example.com/v1";
        crate::learn_facts(paid_service, vec![price("paid-demo", 2.0, 10.0)]);
        let paid = lane(paid_service, "", "paid-demo");

        // Turn 1: inside a plan with cached tokens (reused tokens cheaper at $0.25/M vs $2.50/M).
        meter.lane(&plan, 200_000, 160_000);
        meter.usage(Some(&usage(100_000, 80_000, 10_000)), None, false);
        // 20k * 2.50 + 80k * 0.25 + 10k * 15.0 = 0.05 + 0.02 + 0.15 = $0.22
        let after_plan = meter.now();
        assert!((after_plan.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9);
        assert_eq!(after_plan.spend.paid, None);

        // Turn 2: paid API key in the same conversation.
        meter.begin_turn();
        meter.lane(&paid, 40_000, 30_000);
        meter.usage(Some(&usage(100_000, 0, 10_000)), None, false);
        // 100k * 2.0 + 10k * 10.0 = $0.30
        let both = meter.now();
        assert!((both.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9, "plan worth stays separate");
        assert!((both.spend.paid.unwrap() - 0.30).abs() < 1e-9, "paid money stays separate");
        assert_eq!(both.turn_spend.plan_worth, None);
        assert!((both.turn_spend.paid.unwrap() - 0.30).abs() < 1e-9);
    }

    #[test]
    fn quiet_progress_keeps_side_requests_off_the_work_line() {
        let live = LiveMeter::default();
        let progress = live.on_progress();
        without_progress(|| {
            progress(ModelProgress::Reads { done: 0, total: 3_400 });
            progress(ModelProgress::Writes { per_second: 50.0 });
        });
        assert_eq!((live.now().reading, live.now().speed), (None, None));
        progress(ModelProgress::Reads { done: 100, total: 3_400 });
        assert_eq!(live.now().reading, Some(Reading { done: 100, total: 3_400 }));
    }

    #[test]
    fn switching_from_a_free_model_to_a_paid_or_unknown_model_clears_free_before_the_next_answer() {
        let mut meter = Meter::new();
        let home = lane("http://127.0.0.1:9/v1", "", "demo");
        let service = "https://paid-switch.example.com/v1";
        crate::learn_facts(service, vec![price("paid", 2.0, 10.0)]);
        let paid = lane(service, "", "paid");
        let vertex = Lane {
            kind: LaneKind::Vertex { project_id: "demo".into(), location: "global".into(), model: "gemini-demo".into(), fast_model: String::new(), api_key: None, credentials_file: None },
            ..near()
        };
        let plan = Lane { kind: LaneKind::Codex { model: "demo".into(), bin: "codex".into(), home: String::new() }, ..near() };

        meter.lane(&home, 40_000, 30_000);
        meter.usage(Some(&usage(1_000, 0, 100)), None, false);
        let on_free = meter.now();
        assert_eq!(on_free.cost, Some(Cost { kind: CostKind::Free, dollars: 0.0 }));
        assert!(on_free.spend.free);

        meter.lane(&paid, 40_000, 30_000);
        let on_paid = meter.now();
        assert_eq!(on_paid.cost, None, "paid model must not still show free before its first answer");
        assert!(!on_paid.spend.free && !on_paid.cost_unknown);
        assert_eq!(on_paid.tokens, Tokens { read: 1_000, reused: 0, written: 100, requests: 1 });

        meter.lane(&vertex, 200_000, 160_000);
        let on_unknown = meter.now();
        assert_eq!(on_unknown.cost, None, "vertex model must not still show free before its first answer");
        assert!(!on_unknown.spend.free && on_unknown.cost_unknown);
        assert_eq!(on_unknown.tokens.requests, 1);

        meter.lane(&plan, 40_000, 30_000);
        let on_plan = meter.now();
        assert_eq!(on_plan.cost, Some(Cost { kind: CostKind::Plan, dollars: 0.0 }));
        assert!(!on_plan.spend.free && !on_plan.cost_unknown);

        // Switching to a vendor program (plan or paid account) also drops free.
        meter.lane(&home, 40_000, 30_000);
        assert!(meter.now().spend.free, "switching back to free restores free");
        meter.program(true);
        let on_plan_prog = meter.now();
        assert_eq!(on_plan_prog.cost, Some(Cost { kind: CostKind::Plan, dollars: 0.0 }));
        assert!(!on_plan_prog.spend.free && !on_plan_prog.cost_unknown);
        meter.program(false);
        let on_paid_prog = meter.now();
        assert_eq!(on_paid_prog.cost, None);
        assert!(!on_paid_prog.spend.free && !on_paid_prog.cost_unknown);
    }

    #[test]
    fn switching_models_preserves_usage_paid_money_and_plan_worth_separately() {
        let home = lane("http://127.0.0.1:9/v1", "", "demo");
        let service = "https://paid-transitions.example.com/v1";
        crate::learn_facts(service, vec![price("paid", 2.0, 10.0)]);
        let paid = lane(service, "", "paid");
        let unknown = lane("https://unknown-transitions.example.com/v1", "", "unlisted");
        let priced_plan = Lane {
            kind: LaneKind::Codex { model: "gpt-5.4".into(), bin: "codex".into(), home: String::new() },
            ..near()
        };
        let unpriced_plan = Lane {
            kind: LaneKind::Codex { model: "unlisted-plan-demo".into(), bin: "codex".into(), home: String::new() },
            ..near()
        };

        // Free -> Paid -> Free -> Plan (known) -> Unknown (before answer): keeps tokens, paid money, and plan worth separate.
        let mut meter = Meter::new();
        meter.lane(&home, 40_000, 30_000);
        meter.usage(Some(&usage(1_000, 0, 100)), None, false);

        meter.begin_turn();
        meter.lane(&paid, 40_000, 30_000);
        meter.usage(Some(&usage(100_000, 0, 10_000)), None, false); // $0.30 paid
        let after_paid = meter.now();
        assert!((after_paid.spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert_eq!(after_paid.spend.plan_worth, None);

        // Switching back to free and running a free turn never discards the $0.30 already paid.
        meter.begin_turn();
        meter.lane(&home, 40_000, 30_000);
        assert!((meter.now().spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert_eq!(meter.now().cost.map(|c| c.kind), Some(CostKind::Price));
        meter.usage(Some(&usage(2_000, 0, 200)), None, false);
        let after_free_turn = meter.now();
        assert!((after_free_turn.spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert!(after_free_turn.turn_spend.free && !after_free_turn.turn_spend.has_paid());

        // Switching to a priced plan adds plan worth separately from paid money.
        meter.begin_turn();
        meter.lane(&priced_plan, 200_000, 160_000);
        assert!((meter.now().spend.paid.unwrap() - 0.30).abs() < 1e-9);
        meter.usage(Some(&usage(100_000, 80_000, 10_000)), None, false); // $0.22 plan worth
        let after_plan = meter.now();
        assert!((after_plan.spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert!((after_plan.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9);
        assert_eq!(after_plan.tokens.requests, 4);

        // Switching to an unknown-price model (before its first answer) keeps both paid money and plan worth.
        meter.lane(&unknown, 40_000, 30_000);
        let before_unknown_answer = meter.now();
        assert!((before_unknown_answer.spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert!((before_unknown_answer.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9);
        assert!(!before_unknown_answer.spend.paid_unknown);
        assert!(before_unknown_answer.cost_unknown);

        // Once the unknown-price paid model answers, paid total is unknown while plan worth stays intact.
        meter.begin_turn();
        meter.usage(Some(&usage(500, 0, 50)), None, false);
        let after_unknown = meter.now();
        assert!(after_unknown.spend.paid_unknown && after_unknown.spend.paid.is_none());
        assert!((after_unknown.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9);
        assert_eq!(after_unknown.tokens.requests, 5);

        // Plan (known worth) -> Free keeps plan worth and does not revert to Free.
        let mut plan_first = Meter::new();
        plan_first.lane(&priced_plan, 200_000, 160_000);
        plan_first.usage(Some(&usage(100_000, 80_000, 10_000)), None, false);
        plan_first.lane(&home, 40_000, 30_000);
        let switched_free = plan_first.now();
        assert_eq!(switched_free.cost.map(|c| c.kind), Some(CostKind::Plan));
        assert!((switched_free.spend.plan_worth.unwrap() - 0.22).abs() < 1e-9);

        // Unpriced plan -> Paid keeps paid money intact while plan stays unknown.
        let mut unpriced = Meter::new();
        unpriced.lane(&unpriced_plan, 200_000, 160_000);
        unpriced.usage(Some(&usage(1_000, 0, 100)), None, false);
        unpriced.begin_turn();
        unpriced.lane(&paid, 40_000, 30_000);
        unpriced.usage(Some(&usage(100_000, 0, 10_000)), None, false);
        let mixed = unpriced.now();
        assert!((mixed.spend.paid.unwrap() - 0.30).abs() < 1e-9);
        assert!(mixed.spend.plan_unknown && mixed.spend.plan_worth.is_none());
    }
}
