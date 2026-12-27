//! What the status line tells about a conversation.

use super::details::Details;
use super::place::Place;
use crate::asking_off::Allowed;
use eva_tui::panels::{HelperRow, Step};
use eva_tui::{Fullness, Keys, Screen, Status};
use eva_turns::gauges::{Cost, CostKind, Gauges};
use std::io::Write;
use std::sync::{Arc, Mutex};

/// So many steps can be looked at again.
const MOST_STEPS: usize = 500;
/// So many pasted parts of sent messages are kept for Ctrl+O.
const MOST_PASTES: usize = 100;

/// One pasted part of a sent message, kept whole so Ctrl+O can show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptPaste {
    /// Short form as shown in the conversation, e.g. `Pasted text · 112 lines`.
    pub(crate) label: String,
    /// The whole text that was sent.
    pub(crate) text: String,
    /// Number of steps recorded before this paste, for chronological ordering in Ctrl+O.
    pub(crate) after_step: usize,
}

/// Each side keeps one of these up to date. What is empty is not known, or not there.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    /// Whom a message goes to, when it is not Eva.
    pub(crate) to: String,
    pub(crate) allowed: Allowed,
    pub(crate) model: String,
    pub(crate) effort: String,
    /// The name of the open conversation, when it has one.
    pub(crate) title: String,
    /// Active goal of this conversation, when one is set.
    pub(crate) goal: String,
    pub(crate) place: Place,
    /// Offer inline previews once in this folder session.
    pub(crate) offered_previews: bool,
    /// The numbers of this conversation.
    pub(crate) gauges: Gauges,
    /// Resolved context window of the active model in tokens, when known ahead of the first reply.
    pub(crate) window: Option<usize>,
    /// Helpers that are at work now.
    pub(crate) helpers: usize,
    /// Skills already loaded in memory, for the "/" menu.
    pub(crate) skills: Option<usize>,
    /// Ready plugins already loaded in memory, for the "/" menu.
    pub(crate) plugins: Option<usize>,
    /// Who can be asked about them, also about those that are done.
    pub(crate) crew: Option<super::helpers_seen::Crew>,
    /// Helpers seen through events when there is no `crew` (daemon chat or Work).
    pub(crate) seen_helpers: Arc<Mutex<Vec<HelperRow>>>,
    /// Where the lines and the output of a step can be read.
    pub(crate) details: Option<Details>,
    /// The steps so far, for the window that Ctrl+O opens.
    pub(crate) steps: Vec<Step>,
    /// Pasted parts of sent messages so far, for the window that Ctrl+O opens.
    pub(crate) pastes: Vec<KeptPaste>,
    /// Which conversation they are of.
    pub(crate) of: String,
    /// The person's own check runs after the turn. What Eva saw of the tests is no verdict then.
    pub(crate) checked_after: bool,
    /// What went wrong last, and how often in a row.
    pub(crate) failed: (String, u32),
}

impl Facts {
    /// The numbers with the model and the level that are chosen here, also before the first answer.
    pub(crate) fn here(&self) -> Gauges {
        let chosen = |now: &String, answered: &Option<String>| Some(now.clone()).filter(|now| !now.is_empty()).or_else(|| answered.clone());
        Gauges { model: chosen(&self.model, &self.gauges.model), effort: chosen(&self.effort, &self.gauges.effort), ..self.gauges.clone() }
    }

    /// The steps from now on belong to this conversation. Those of another one go.
    pub(crate) fn look_in(&mut self, conversation: &str, details: impl FnOnce() -> Details) {
        if self.of != conversation {
            let switching = !self.of.is_empty();
            (self.of, self.details) = (conversation.into(), Some(details()));
            self.steps.clear();
            if switching {
                self.pastes.clear();
            }
            self.crew = None;
            self.seen_helpers = Arc::default();
        }
    }

    /// Forget the steps of an earlier conversation when starting a new one.
    pub(crate) fn forget_steps(&mut self) {
        self.of.clear();
        self.details = None;
        self.steps.clear();
        self.pastes.clear();
        self.crew = None;
        self.seen_helpers = Arc::default();
    }

    /// Keep a helper row seen via `TurnEvent::Helper` for surfaces without a live `crew`.
    /// Returns `true` when the helper is new or its state changed.
    pub(crate) fn remember_helper(&self, row: HelperRow) -> bool {
        let mut seen = self.seen_helpers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = seen.iter_mut().find(|h| h.id == row.id) {
            let changed = old.state != row.state;
            *old = row.keep_from(old);
            changed
        } else {
            seen.push(row);
            true
        }
    }

    /// All helpers of this conversation, also finished ones.
    pub(crate) fn all_helpers(&self) -> Vec<HelperRow> {
        match &self.crew {
            Some(crew) => crew.0.rows(),
            None => self.seen_helpers.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    pub(crate) fn helper_steps(&self, id: &str) -> Vec<Step> {
        self.crew.as_ref().map(|crew| crew.0.steps(id)).unwrap_or_default()
    }

    pub(crate) fn helper_details(&self, id: &str) -> Option<Details> {
        self.crew.as_ref().and_then(|crew| crew.0.details(id))
    }

    pub(crate) fn helper_words(&self, id: &str) -> String {
        self.crew.as_ref().map(|crew| crew.0.words(id)).unwrap_or_default()
    }

    pub(crate) fn stop_helper(&self, id: &str) -> bool {
        let Some(crew) = &self.crew else { return false };
        crew.0.stop(id);
        true
    }

    pub(crate) fn helper_span(&self, ids: &[&str]) -> Option<std::time::Duration> {
        self.crew.as_ref().and_then(|crew| crew.0.span(ids))
    }

    /// A step is over.
    pub(crate) fn did(&mut self, step: Step) {
        if self.steps.len() >= MOST_STEPS {
            self.steps.remove(0);
            for paste in &mut self.pastes {
                paste.after_step = paste.after_step.saturating_sub(1);
            }
        }
        self.steps.push(step);
    }

    /// Remember every pasted part of a sent message so Ctrl+O can show it whole.
    pub(crate) fn pasted(&mut self, message: &eva_tui::Message) {
        let after_step = self.steps.len();
        for (label, text) in eva_tui::pasted_parts(&message.text, &message.folds) {
            if self.pastes.len() >= MOST_PASTES {
                self.pastes.remove(0);
            }
            self.pastes.push(KeptPaste { label, text, after_step });
        }
    }

    /// Something went wrong. Says how often, when that is worth a row: 2, 4, 8 times and so on.
    pub(crate) fn again(&mut self, error: &str) -> Option<String> {
        if self.failed.0 != error {
            self.failed = (error.into(), 0);
        }
        self.failed.1 += 1;
        let times = self.failed.1;
        (times > 1 && times.is_power_of_two()).then(|| format!("  The same again, {times} times now."))
    }

    /// `working` says that an answer is under way. How fast it comes, and who has a place at the
    /// model server, is only true then.
    pub(crate) fn status(&self, working: bool) -> Status {
        let gauges = &self.gauges;
        let effort = gauges.effort.as_ref().filter(|_| working || self.effort.is_empty()).unwrap_or(&self.effort);
        Status {
            mode: self.allowed.words.clone(),
            all_allowed: self.allowed.all,
            // Eva goes on with another model when the first one does not answer.
            model: gauges.model.as_ref().filter(|_| working || self.model.is_empty()).unwrap_or(&self.model).clone(),
            effort: if effort == "default" { String::new() } else { effort.clone() },
            folder: self.place.folder.clone(),
            branch: self.place.branch.clone(),
            title: self.title.clone(),
            context: gauges.context.as_ref().filter(|context| context.room > 0 && context.used > 0).map(|context| Fullness {
                percent: (((u128::from(context.used) * 100 + u128::from(context.room) / 2) / u128::from(context.room)) as u64).min(100),
                about: context.about,
            }),
            speed: gauges.speed.filter(|_| working).map(|speed| speed.per_second),
            cost: if gauges.spend.has_paid() || gauges.spend.has_plan() {
                crate::usage_cmd::format_status_spend(&gauges.spend)
            } else {
                gauges.cost.map(cost_words).unwrap_or_default()
            },
            limit: {
                let now = eva_turns::plan_usage::now_epoch();
                gauges
                    .limits
                    .iter()
                    .filter(|lim| lim.resets_at_epoch.is_none_or(|at| at > now))
                    .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
                    .map(|lim| {
                        let name = match &lim.model {
                            Some(m) => format!("{m} {}", lim.name),
                            None => lim.name.clone(),
                        };
                        (name, lim.used_percent.round() as u64)
                    })
            },
            tokens: (gauges.tokens.requests > 0).then_some((gauges.tokens.read, gauges.tokens.written)),
            places: gauges.place.filter(|_| working && self.helpers == 0).map(|place| (place.taken, place.of)),
            helpers: self.helpers,
            ..Status::default()
        }
    }

    /// Bring them to the status line, the "/" menu states, and the empty-input hint. Only what
    /// changed is written, with the next frame.
    pub(crate) fn show<K: Keys, W: Write>(&self, screen: &mut Screen<K, W>, working: bool) {
        let window = self
            .window
            .or_else(|| self.gauges.context.as_ref().map(|c| c.window as usize).filter(|w| *w > 0));
        screen.set_window(window);
        let invite = if !working {
            let to = if self.to.is_empty() { "Eva" } else { &self.to };
            format!("Write to {to} · {}", eva_tui::keymap::hint_text(eva_tui::keymap::Hint::Idle))
        } else if screen.zone_now().waiting_keys && !screen.zone_now().waiting.is_empty() {
            eva_tui::keymap::hint_text(eva_tui::keymap::Hint::Waiting)
        } else {
            eva_tui::keymap::hint_text(eva_tui::keymap::Hint::Working)
        };
        screen.invite(&invite);
        let mut status = self.status(working);
        if !screen.zone_now().helpers.is_empty() {
            status.places = None;
        }
        status.own = crate::own_programs::status_line(&status);
        let parts = status.parts();
        if screen.zone_now().status != parts {
            screen.zone().status = parts;
        }
        let _ = screen.set_title((!self.title.is_empty()).then_some(self.title.as_str()));
        super::refresh_menu_states(screen, self, screen.zone_now().waiting.len());
    }
}

/// `free`, `plan`, `$0.12`, `up to $0.12`, `about $0.12`. Empty when nobody knows.
pub(crate) fn cost_words(cost: Cost) -> String {
    let price = match cost.dollars {
        dollars if dollars < 0.005 => "under 1 cent".to_string(),
        dollars => format!("${dollars:.2}"),
    };
    match cost.kind {
        CostKind::Free => "free".into(),
        CostKind::Plan if cost.dollars > 0.0 => format!("worth {price}, in plan"),
        CostKind::Plan => "plan".into(),
        // Nothing was asked yet.
        _ if cost.dollars <= 0.0 => String::new(),
        CostKind::Price => price,
        CostKind::UpTo | CostKind::About if cost.dollars < 0.005 => price,
        CostKind::UpTo => format!("up to {price}"),
        CostKind::About => format!("about {price}"),
        CostKind::Unknown => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_turns::gauges::{Context, Place as Places, Speed, Tokens};

    #[test]
    fn the_status_line_tells_the_numbers_and_only_while_they_are_true() {
        let gauges = Gauges {
            context: Some(Context { used: 36_100, room: 96_000, window: 128_000, about: false, ..Context::default() }),
            speed: Some(Speed { per_second: 74.2, live: true }),
            tokens: Tokens { read: 68_000, reused: 5, written: 2_400, requests: 3 },
            cost: Some(Cost { kind: CostKind::Free, dollars: 0.0 }),
            place: Some(Places { taken: 3, of: 4, line: 0 }),
            ..Gauges::default()
        };
        let facts = Facts { model: "Demo 32B".into(), effort: "default".into(), gauges, ..Facts::default() };
        let words = |working| eva_tui::fit(&facts.status(working).parts(), 120).plain();
        assert_eq!(words(true), "Demo 32B · 38% used · 74 tok/s · free · 68k in 2.4k out · Eva uses 3 of 4 places");
        assert_eq!(words(false), "Demo 32B · 38% used · free · 68k in 2.4k out");
        let with_helpers = Facts { helpers: 3, ..facts.clone() };
        assert_eq!(
            eva_tui::fit(&with_helpers.status(true).parts(), 120).plain(),
            "Demo 32B · 38% used · 74 tok/s · free · 68k in 2.4k out"
        );
        assert_eq!(eva_tui::fit(&Facts::default().status(true).parts(), 120).plain(), "");
        // Rounded to the nearest percent, not rounded up.
        let near = Facts {
            gauges: Gauges {
                context: Some(Context { used: 18_457, room: 150_000, window: 200_000, about: true, ..Context::default() }),
                ..Gauges::default()
            },
            ..Facts::default()
        };
        assert_eq!(near.status(false).context, Some(Fullness { percent: 12, about: true }));
    }

    #[test]
    fn a_cost_is_said_the_way_it_is_known() {
        let words = |kind, dollars| cost_words(Cost { kind, dollars });
        assert_eq!(words(CostKind::Free, 0.0), "free");
        assert_eq!(words(CostKind::Plan, 0.0), "plan");
        assert_eq!(words(CostKind::Price, 0.0), "");
        assert_eq!([words(CostKind::Price, 0.001), words(CostKind::UpTo, 0.004)], ["under 1 cent", "under 1 cent"]);
        assert_eq!([words(CostKind::Price, 0.124), words(CostKind::UpTo, 1.5), words(CostKind::About, 0.2)], ["$0.12", "up to $1.50", "about $0.20"]);
        assert_eq!(words(CostKind::Unknown, 3.0), "");
    }

    #[test]
    fn show_puts_right_now_hints_in_empty_input_and_leaves_no_extra_hint_row() {
        use eva_tui::testing::{Paper, Script, Term};
        use eva_tui::{Editor, Paint};

        let facts = Facts {
            allowed: crate::asking_off::Allowed { words: "Smart".into(), all: false },
            model: "Demo 32B".into(),
            ..Facts::default()
        };
        let render = |working: bool, waiting: Vec<String>, keys: bool| -> Vec<String> {
            let paper = Paper::default();
            let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, Editor::default());
            screen.zone().waiting = waiting;
            screen.zone().waiting_keys = keys;
            facts.show(&mut screen, working);
            screen.frame().unwrap();
            let mut term = Term::new(80, 24);
            term.feed(paper.text().as_bytes());
            term.all().into_iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect()
        };

        assert_eq!(render(false, vec![], false), [
            "› Write to Eva · / commands · ? keys",
            "Smart · Demo 32B",
        ]);
        assert_eq!(render(true, vec![], false), [
            "› Esc stops · Enter queues · Ctrl+O steps",
            "Smart · Demo 32B",
        ]);
        assert_eq!(render(true, vec!["next".into()], false), [
            "  Then: next   (after this work)",
            "› Esc stops · Enter queues · Ctrl+O steps",
            "Smart · Demo 32B",
        ]);
        assert_eq!(render(true, vec!["next".into()], true)[1], "› Esc stops · Enter sends next · Up takes back");
    }

    #[test]
    fn show_hides_places_while_helper_rows_stand_above_input() {
        use eva_tui::panels::StepState;
        use eva_tui::testing::{Paper, Script};
        use eva_tui::{Editor, Paint};

        let facts = Facts {
            model: "Demo 32B".into(),
            gauges: Gauges { place: Some(Places { taken: 3, of: 4, line: 0 }), ..Gauges::default() },
            ..Facts::default()
        };
        let mut screen = Screen::new(Script::new().sized(120, 24), Paper::default(), Paint::PLAIN, Editor::default());
        facts.show(&mut screen, true);
        assert!(eva_tui::fit(&screen.zone_now().status, 120).plain().contains("Eva uses 3 of 4 places"));

        // Even once all helper rows are Done (facts.helpers == 0), places stays hidden while they stand above the input.
        screen.zone().helpers = vec![HelperRow { id: "h1".into(), name: "Prices".into(), state: StepState::Done, ..HelperRow::default() }];
        facts.show(&mut screen, true);
        assert!(!eva_tui::fit(&screen.zone_now().status, 120).plain().contains("places"));

        // Once helper rows clear, places returns.
        screen.zone().helpers.clear();
        facts.show(&mut screen, true);
        assert!(eva_tui::fit(&screen.zone_now().status, 120).plain().contains("Eva uses 3 of 4 places"));
    }

    #[test]
    fn status_line_drops_free_on_switch_and_keeps_paid_and_plan_worth_apart() {
        let mut meter = eva_turns::gauges::Meter::new();
        let local = eva_router::Lane {
            id: "local".into(),
            label: "Local".into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: "http://127.0.0.1:9/v1".into(),
                model: "demo".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let paid_url = "https://facts-status-paid.example.com/v1";
        eva_turns::learn_facts(
            paid_url,
            vec![(
                "paid-demo".into(),
                eva_endpoints::ModelFacts { input_price: Some(2.0), output_price: Some(10.0), ..Default::default() },
            )],
        );
        let paid = eva_router::Lane {
            kind: eva_router::LaneKind::OpenAi {
                base_url: paid_url.into(),
                model: "paid-demo".into(),
                api_key: String::new(),
                service: String::new(),
            },
            ..local.clone()
        };
        let unknown = eva_router::Lane {
            kind: eva_router::LaneKind::Vertex {
                project_id: "demo".into(),
                location: "global".into(),
                model: "cloud-unlisted".into(),
                fast_model: String::new(),
                api_key: None,
                credentials_file: None,
            },
            ..local.clone()
        };
        let plan = eva_router::Lane {
            kind: eva_router::LaneKind::Codex { model: "gpt-5.4".into(), bin: "codex".into(), home: String::new() },
            ..local.clone()
        };
        let status_cost = |gauges: Gauges| Facts { model: "M".into(), gauges, ..Facts::default() }.status(false).cost;
        let once = eva_harness::Usage { prompt_tokens: 100_000, completion_tokens: 10_000, total_tokens: 110_000, cached_tokens: 0 };

        meter.lane(&local, 40_000, 30_000);
        meter.usage(Some(&once), None, false);
        assert_eq!(status_cost(meter.now()), "free");

        // Free -> unknown / paid / plan before next answer: never keeps "free".
        meter.lane(&unknown, 200_000, 160_000);
        assert_eq!(status_cost(meter.now()), "");
        meter.lane(&paid, 40_000, 30_000);
        assert_eq!(status_cost(meter.now()), "");
        meter.lane(&plan, 200_000, 160_000);
        assert_eq!(status_cost(meter.now()), "plan");

        // Paid + plan in the same conversation: kept separate and never discarded on switch to free.
        meter.lane(&paid, 40_000, 30_000);
        meter.usage(Some(&once), None, false);
        assert_eq!(status_cost(meter.now()), "$0.30");
        meter.lane(&local, 40_000, 30_000);
        assert_eq!(status_cost(meter.now()), "$0.30");
        meter.lane(&plan, 200_000, 160_000);
        meter.usage(
            Some(&eva_harness::Usage { prompt_tokens: 100_000, completion_tokens: 10_000, total_tokens: 110_000, cached_tokens: 80_000 }),
            None,
            false,
        );
        assert_eq!(status_cost(meter.now()), "$0.30 · worth $0.22, in plan");
    }
}
