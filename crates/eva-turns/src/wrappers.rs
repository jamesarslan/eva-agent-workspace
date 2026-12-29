//! Thin tools around another tool. Everything a tool says about itself passes through unchanged:
//! a wrapper that forgets a method hides it from Chat, Work and routines without any error.

use std::sync::Arc;

use eva_harness::{PromptSize, Tool, ToolContext, ToolKind, ToolOutput, ToolSpec};
use serde_json::Value;

use crate::phrases::{tool_finish_phrase, tool_start_phrase};

/// Allows one caller-supplied tool to be used again for the next model.
pub(crate) struct SharedTool(pub Arc<dyn Tool>);

impl Tool for SharedTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn compact_description(&self) -> &str {
        self.0.compact_description()
    }

    fn parameters_schema(&self) -> Value {
        self.0.parameters_schema()
    }

    fn compact_parameters_schema(&self) -> Value {
        self.0.compact_parameters_schema()
    }

    fn usage_hint(&self) -> Option<&str> {
        self.0.usage_hint()
    }

    fn kind(&self) -> ToolKind {
        self.0.kind()
    }

    fn spec(&self) -> ToolSpec {
        self.0.spec()
    }

    fn spec_for(&self, size: PromptSize) -> ToolSpec {
        self.0.spec_for(size)
    }

    fn summarize(&self, args: &Value) -> String {
        self.0.summarize(args)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        self.0.run(args, ctx)
    }

    fn run_with_budget(&self, args: Value, ctx: &ToolContext<'_>, remaining: usize) -> (ToolOutput, usize) {
        self.0.run_with_budget(args, ctx, remaining)
    }
}

/// Replaces the start and finish summaries of a tool with plain-language phrases derived from
/// arguments and results.
pub(crate) struct PlainTool(pub Box<dyn Tool>);

impl Tool for PlainTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn compact_description(&self) -> &str {
        self.0.compact_description()
    }

    fn parameters_schema(&self) -> Value {
        self.0.parameters_schema()
    }

    fn compact_parameters_schema(&self) -> Value {
        self.0.compact_parameters_schema()
    }

    fn usage_hint(&self) -> Option<&str> {
        self.0.usage_hint()
    }

    fn kind(&self) -> ToolKind {
        self.0.kind()
    }

    fn spec(&self) -> ToolSpec {
        self.0.spec()
    }

    fn spec_for(&self, size: PromptSize) -> ToolSpec {
        self.0.spec_for(size)
    }

    fn summarize(&self, args: &Value) -> String {
        let fallback = self.0.summarize(args);
        tool_start_phrase(self.0.name(), args, &fallback)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let mut out = self.0.run(args.clone(), ctx);
        out.summary = tool_finish_phrase(self.0.name(), &args, &out);
        out
    }

    fn run_with_budget(&self, args: Value, ctx: &ToolContext<'_>, remaining: usize) -> (ToolOutput, usize) {
        let (mut out, steps) = self.0.run_with_budget(args.clone(), ctx, remaining);
        out.summary = tool_finish_phrase(self.0.name(), &args, &out);
        (out, steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Answers every method with something the trait's own default would not say.
    struct Probe;

    impl Tool for Probe {
        fn name(&self) -> &str {
            "probe"
        }
        fn description(&self) -> &str {
            "The long description."
        }
        fn compact_description(&self) -> &str {
            "Short."
        }
        fn parameters_schema(&self) -> Value {
            json!({ "type": "object", "properties": { "long": { "type": "string" } } })
        }
        fn compact_parameters_schema(&self) -> Value {
            json!({ "type": "object", "properties": { "short": { "type": "string" } } })
        }
        fn usage_hint(&self) -> Option<&str> {
            Some("Send `long`.")
        }
        fn kind(&self) -> ToolKind {
            ToolKind::ReadOnly
        }
        fn summarize(&self, _: &Value) -> String {
            "Probing".into()
        }
        fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
            ToolOutput::ok("done", "Probed")
        }
        fn run_with_budget(&self, _: Value, _: &ToolContext<'_>, remaining: usize) -> (ToolOutput, usize) {
            (ToolOutput::ok(format!("{remaining} available"), "Probed"), remaining.min(2))
        }
        fn spec(&self) -> ToolSpec {
            spec("own spec")
        }
        fn spec_for(&self, size: PromptSize) -> ToolSpec {
            spec(&format!("own spec for {size:?}"))
        }
    }

    fn spec(description: &str) -> ToolSpec {
        ToolSpec { name: "probe".into(), description: description.into(), parameters_schema: json!({}) }
    }

    #[test]
    fn a_wrapped_tool_says_the_same_about_itself_as_the_tool_inside() {
        let shared = SharedTool(Arc::new(Probe));
        let plain = PlainTool(Box::new(Probe));
        for (wrapper, tool) in [("SharedTool", &shared as &dyn Tool), ("PlainTool", &plain)] {
            assert_eq!(tool.name(), Probe.name(), "{wrapper}");
            assert_eq!(tool.description(), Probe.description(), "{wrapper}");
            assert_eq!(tool.compact_description(), Probe.compact_description(), "{wrapper}");
            assert_eq!(tool.parameters_schema(), Probe.parameters_schema(), "{wrapper}");
            assert_eq!(tool.compact_parameters_schema(), Probe.compact_parameters_schema(), "{wrapper}");
            assert_eq!(tool.usage_hint(), Probe.usage_hint(), "{wrapper}");
            assert_eq!(tool.kind(), Probe.kind(), "{wrapper}");
            assert_eq!(tool.spec(), Probe.spec(), "{wrapper}");
            for size in [PromptSize::Compact, PromptSize::Standard, PromptSize::Full] {
                assert_eq!(tool.spec_for(size), Probe.spec_for(size), "{wrapper}");
            }
        }
    }

    #[test]
    fn wrappers_forward_the_remaining_steps_and_report_the_actual_cost() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = ToolContext::new(&workspace, &cancel);
        let nested = PlainTool(Box::new(SharedTool(Arc::new(Probe))));
        for remaining in [0, 1, 7] {
            let (output, charged) = nested.run_with_budget(json!({}), &ctx, remaining);
            assert_eq!(output.content, format!("{remaining} available"));
            assert_eq!(charged, remaining.min(2));
        }
    }

    /// The names of the methods between `start` and the line that closes that block.
    fn methods(source: &str, start: &str) -> Vec<String> {
        let block = source.split_once(start).unwrap_or_else(|| panic!("no {start}")).1;
        let block = block.split_once("\n}").map_or(block, |(block, _)| block);
        block
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("fn "))
            .filter_map(|line| line.split_once('('))
            .map(|(name, _)| name.to_string())
            .collect()
    }

    // The comparison above only knows today's methods. This one fails as soon as the trait has a
    // method that a wrapper, or the comparison, leaves to the default.
    #[test]
    fn every_method_of_the_tool_trait_passes_through_both_wrappers() {
        let trait_methods = methods(include_str!("../../eva-harness/src/tool.rs"), "pub trait Tool: Send + Sync {");
        assert!(trait_methods.len() > 8, "{trait_methods:?}");
        let here = include_str!("wrappers.rs");
        let (shipped, tests) = here.split_once("mod tests {").unwrap();
        for (wrapper, source, start) in [
            ("SharedTool", shipped, "impl Tool for SharedTool {"),
            ("PlainTool", shipped, "impl Tool for PlainTool {"),
        ] {
            let has = methods(source, start);
            for name in &trait_methods {
                assert!(has.contains(name), "{wrapper} must pass `{name}` on to the tool inside");
            }
        }
        for name in &trait_methods {
            assert!(tests.contains(&format!("        fn {name}(&self")), "give the probe its own `{name}` and compare it");
        }
    }
}
