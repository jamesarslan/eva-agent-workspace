//! The model and effort for one message or session, turned into the vendor tool's own flags.
//! Chat and Work share it, so a choice means the same in both.
use super::*;

const UNKNOWN: &str = "Choose a model and effort that this agent offers.";

#[derive(Debug, Default, PartialEq, Eq)]
struct Choice<'a> {
    model: &'a str,
    effort: &'a str,
}

/// `model`, `model:effort` or `thinking:effort`. Anything after a colon that is not a level
/// belongs to the model name.
fn parse(raw: &str) -> Result<Choice<'_>> {
    let raw = raw.trim();
    if matches!(raw, "" | "default") {
        return Ok(Choice::default());
    }
    let known = |effort: &str| eva_router::EFFORT_LEVELS.contains(&effort);
    let choice = match raw.rsplit_once(':') {
        Some(("thinking", effort)) if known(effort) => Choice { model: "", effort },
        Some(("thinking", _)) => return Err(UNKNOWN),
        Some((model, effort)) if known(effort) => Choice { model, effort },
        _ => Choice { model: raw, effort: "" },
    };
    if !choice.model.is_empty() && !codex::valid_model(choice.model) {
        return Err(UNKNOWN);
    }
    Ok(choice)
}

/// The model and effort of a choice, to save with a session. Either can be empty.
pub(crate) fn split(raw: &str) -> Result<(String, String)> {
    parse(raw).map(|c| (c.model.to_owned(), c.effort.to_owned()))
}

/// The choice a saved model and effort stand for.
pub(crate) fn join(model: &str, effort: &str) -> String {
    match (model, effort) {
        (model, "") => model.to_owned(),
        ("", effort) => format!("thinking:{effort}"),
        (model, effort) => format!("{model}:{effort}"),
    }
}

fn flags(agent: &str, choice: &Choice<'_>) -> Result<Vec<String>> {
    let Choice { model, effort } = *choice;
    let mut out = Vec::new();
    if agent == "agy" && !model.is_empty() && !effort.is_empty() {
        // Antigravity's model names end in their level.
        return Ok(vec!["--model".into(), format!("{model}-{effort}")]);
    }
    if !model.is_empty() {
        out.extend(["--model".into(), model.to_owned()]);
    }
    if !effort.is_empty() {
        out.extend(match agent {
            "codex" => ["-c".into(), format!("model_reasoning_effort={effort}")],
            "claude" | "agy" => ["--effort".into(), effort.to_owned()],
            _ => return Err(UNKNOWN),
        });
    }
    Ok(out)
}

/// Add the flags for `chosen` to a Codex, Claude Code or Antigravity command. A model chosen for
/// this message replaces the account's saved one; an effort alone keeps it.
pub(crate) fn apply(agent: &str, chosen: Option<&str>, saved_model: &str, argv: &mut Vec<String>) -> Result<()> {
    // OMP and Pi take their choice elsewhere, and name models as `provider/model`.
    if !matches!(agent, "codex" | "claude" | "agy") {
        return Ok(());
    }
    let mut choice = parse(chosen.unwrap_or_default())?;
    if choice.model.is_empty() && !saved_model.is_empty() {
        choice.model = parse(saved_model)?.model;
    }
    if choice == Choice::default() {
        return Ok(());
    }
    let flags = flags(agent, &choice)?;
    if agent == "codex" {
        // They belong to `exec`, before `resume` or the stdin marker.
        if argv.first().map(String::as_str) != Some("exec") {
            return Err(INVALID);
        }
        argv.splice(1..1, flags);
    } else {
        argv.extend(flags);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(agent: &str, chosen: Option<&str>, saved: &str) -> Result<Vec<String>> {
        let base: &[&str] = if agent == "codex" { &["exec", "--json", "resume", "demo", "-"] } else { &["-p"] };
        let mut argv = base.iter().map(|s| s.to_string()).collect();
        apply(agent, chosen, saved, &mut argv).map(|()| argv)
    }

    #[test]
    fn each_agent_gets_its_own_flags() {
        assert_eq!(argv("codex", Some("demo-6.2:xhigh"), "").unwrap(),
            ["exec", "--model", "demo-6.2", "-c", "model_reasoning_effort=xhigh", "--json", "resume", "demo", "-"]);
        assert_eq!(argv("claude", Some("opus:max"), "").unwrap(), ["-p", "--model", "opus", "--effort", "max"]);
        assert_eq!(argv("claude", Some("thinking:low"), "").unwrap(), ["-p", "--effort", "low"]);
        assert_eq!(argv("agy", Some("demo-neon:xhigh"), "").unwrap(), ["-p", "--model", "demo-neon-xhigh"]);
        assert_eq!(argv("agy", Some("thinking:high"), "").unwrap(), ["-p", "--effort", "high"]);
        assert_eq!(argv("claude", None, "").unwrap(), ["-p"]);
        assert_eq!(argv("omp", Some("demo.cpp/demo-model:high"), "").unwrap(), ["-p"]);
        assert_eq!(argv("claude", Some("default"), "").unwrap(), ["-p"]);
    }

    #[test]
    fn a_choice_for_this_message_replaces_the_saved_model_once() {
        assert_eq!(argv("codex", Some("demo-new"), "demo-old").unwrap(),
            ["exec", "--model", "demo-new", "--json", "resume", "demo", "-"]);
        assert_eq!(argv("codex", Some("thinking:high"), "demo-old").unwrap(),
            ["exec", "--model", "demo-old", "-c", "model_reasoning_effort=high", "--json", "resume", "demo", "-"]);
        assert_eq!(argv("codex", None, "demo-old").unwrap(),
            ["exec", "--model", "demo-old", "--json", "resume", "demo", "-"]);
    }

    #[test]
    fn a_saved_session_gets_the_same_choice_back() {
        for raw in ["", "opus", "opus:max", "thinking:high"] {
            let (model, effort) = split(raw).unwrap();
            assert_eq!(join(&model, &effort), raw);
        }
    }

    #[test]
    fn unknown_levels_and_option_like_names_are_refused() {
        for bad in ["thinking:ultra", "thinking:", "--yolo", "-m:high", "demo model"] {
            assert!(argv("codex", Some(bad), "").is_err(), "{bad}");
        }
        // Not a level, so it is part of the name and the vendor tool decides.
        assert_eq!(argv("claude", Some("vendor.demo-v1:0"), "").unwrap(), ["-p", "--model", "vendor.demo-v1:0"]);
    }
}
