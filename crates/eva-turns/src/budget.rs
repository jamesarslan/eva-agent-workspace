//! Choose a working budget for each provider independently. Keep unknown
//! compatible endpoints conservative. A large server limit is not a request
//! to send the entire archive back to the model on every step.
use crate::LaneModelOptions;
use eva_harness::ContextBudget;
use eva_router::{Lane, LaneKind};

const VERTEX_WORKING_WINDOW: usize = 65_536;
const MAX_WINDOW: usize = 1_048_576;

impl LaneModelOptions {
    /// Prefer an explicit context size for this exact route. Preserve custom
    /// budgets supplied by callers. A rejection previously seen on that route
    /// can lower the budget, never silently enlarge the user's limit.
    pub fn context_for(
        &self,
        lane: &Lane,
        baseline: &ContextBudget,
        learned: Option<usize>,
    ) -> ContextBudget {
        let selected = self
            .context_window
            .as_ref()
            .filter(|(id, size)| id == &lane.id && (2048..=MAX_WINDOW).contains(size))
            .map(|(_, size)| *size);
        let mut budget = baseline.clone();
        let automatic = baseline == &ContextBudget::default();
        if let Some(size) = selected.or_else(|| {
            (automatic && matches!(lane.kind, LaneKind::Vertex { .. }))
                .then(|| VERTEX_WORKING_WINDOW.min(lane.effective_context_window() as usize))
        }) {
            // Do not turn a large per-provider answer limit into a tiny input window.
            let reply =
                lane.effective_max_tokens(self.default_answer_budget)
                    .saturating_add(lane.limits.thinking_headroom_tokens) as usize;
            budget = ContextBudget::new(
                size,
                reply.max(1024).min(size / 4),
                baseline.compact_at_ratio,
            );
        }
        if let Some(window) = learned {
            budget = budget.with_window(window.min(budget.window_tokens));
            budget.reserve_for_reply = budget.reserve_for_reply.min(budget.window_tokens / 4);
        }
        budget
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local() -> Lane {
        Lane {
            id: "small".into(),
            label: "Example".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: "http://127.0.0.1:8080".into(),
                model: "example".into(),
                api_key: String::new(),
            },
            limits: Default::default(),
            purposes: Vec::new(),
            read_only: false,
        }
    }
    #[test]
    fn large_routes_stop_using_the_small_unknown_server_limit() {
        let opt = LaneModelOptions::default();
        let l = local();
        let v = Lane {
            id: "large".into(),
            kind: LaneKind::Vertex {
                project_id: "demo".into(),
                location: "global".into(),
                model: "gemini".into(),
                fast_model: "".into(),
            },
            ..l.clone()
        };
        let base = ContextBudget::default();
        assert_eq!(opt.context_for(&l, &base, None), base);
        let b = opt.context_for(&v, &base, None);
        assert!(b.compact_threshold() > 48000 && b.window_tokens <= 65536);
        let explicit = ContextBudget::new(24000, 3000, 0.7);
        assert_eq!(opt.context_for(&v, &explicit, None), explicit);
        assert_eq!(opt.context_for(&v, &base, Some(3000)).window_tokens, 3000);
        let custom = LaneModelOptions {
            context_window: Some(("small".into(), 32768)),
            ..opt
        };
        assert_eq!(custom.context_for(&l, &base, None).window_tokens, 32768);
        assert_eq!(custom.context_for(&v, &base, None), b);
        assert_eq!(
            custom.context_for(&l, &base, Some(40000)).window_tokens,
            32768
        );
        assert_eq!(
            custom.context_for(&l, &base, Some(2048)).window_tokens,
            2048
        );
    }
}
