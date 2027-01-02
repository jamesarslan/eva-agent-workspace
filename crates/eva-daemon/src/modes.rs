//! One step of Eva Native, judged for Chat, Work and the agent's screen: the rules of
//! `eva-approvals` and the check for real keys. An app's tool is judged in `eva_plugins::access`.
use crate::{db::EvaDb, secret_values, work_sessions::TrustMode};
use eva_approvals::{decide, judge_call, reason, Boxes, Mode, Step, Verdict};
use eva_harness::ApprovalRequest;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `folder` is the project folder of the chat or session.
pub(crate) fn judge(db: &EvaDb, tool: &str, arguments: &Value, folder: &Path) -> Step {
    let starts = eva_approvals::command_to_judge(tool, arguments).is_some_and(|line| eva_trust::git_starts(&db.data_dir(), folder, &line));
    judge_call(tool, arguments, folder)
        .with(secret_values::in_call(db, tool, arguments).then_some(reason::SECRET_VALUE))
        .with(starts.then_some(reason::FOLDER_PROGRAMS))
}

/// Recheck the destination both when offering a web grant and when saving it.
pub(crate) fn scoped_grant(tool: &str, arguments: &Value, step: &Step, folder: &Path) -> Option<eva_approvals::ScopedGrant> {
    if tool == "read_page" && !arguments.get("url")?.as_str().is_some_and(eva_webtools::public_page_candidate) {
        return None;
    }
    eva_approvals::ScopedGrant::web(tool, step).or_else(|| eva_approvals::scoped_grant(tool, arguments, step, folder, &[]))
}

/// The rule for a tool gate: what no mode allows. It also sees the calls that only read. `note`
/// writes down what was refused and why.
pub(crate) fn never(
    folder: &Path,
    note: impl Fn(&ApprovalRequest, &str) + Send + 'static,
) -> impl Fn(&ApprovalRequest) -> Option<String> + Send + 'static {
    let folder: PathBuf = folder.into();
    move |request| {
        let why = judge_call(&request.tool_name, &request.arguments, &folder).refused()?;
        note(request, why);
        Some(why.to_string())
    }
}

/// Whether the file tools may name this place outside the project now: in "Allow everything" all but
/// Eva's own, in Smart what `cat` would read there without a question. A change there asks in Smart.
pub(crate) fn elsewhere(mode: Mode, folder: &Path, real: &Path) -> bool {
    let step = judge_call("run_command", &serde_json::json!({"program": "cat", "args": [real]}), folder);
    match mode {
        Mode::Smart => decide(mode, &step) == Verdict::Run,
        Mode::Everything(_) => step.refused().is_none(),
        _ => false,
    }
}

/// Reading steps that still need a decision include sensitive files and
/// prompts to an image provider that may spend quota.
pub(crate) fn asked_reads(folder: &Path) -> impl Fn(&ApprovalRequest) -> bool + Send + Sync + 'static {
    let folder: PathBuf = folder.into();
    move |request| request.tool_name == eva_images::NAME
        || eva_approvals::reads_secret_in(&request.tool_name, &request.arguments, &folder)
}

/// The note of a chat, a task and a routine: a line in the activity log.
pub(crate) fn refused_in_log(db: &EvaDb, actor: &str) -> impl Fn(&ApprovalRequest, &str) + Send + 'static {
    let (db, actor) = (db.clone(), actor.to_string());
    move |request, why| {
        db.append_audit(&actor, "step_refused", &format!("tool={} {why}", request.tool_name));
    }
}

impl TrustMode {
    /// The same choice in the words of `eva-approvals`. "Bypass all permissions" is "Allow
    /// everything" with both groups left on.
    pub(crate) fn mode(self) -> Mode {
        match self {
            // Read only also removes the action tools before the turn starts.
            Self::ReadOnly | Self::Strict => Mode::Strict,
            Self::Ask => Mode::Changes,
            Self::Edits => Mode::Edits,
            Self::ExperiencedEngineer => Mode::Smart,
            Self::Turbo => Mode::Everything(Boxes::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use eva_approvals::{Boxes, Mode, BOX_DELETES, BOX_IN_MY_NAME, NEVER, WARNING};

    #[test]
    fn a_file_tool_goes_elsewhere_as_far_as_a_command_that_reads_there() {
        let folder = std::path::Path::new("/home/user/demo-repo");
        let free = Mode::Everything(Boxes { in_my_name: false, deletes: false });
        let goes = |mode, to: &str| super::elsewhere(mode, folder, std::path::Path::new(to));
        for mode in [Mode::Strict, Mode::Changes, Mode::Edits] {
            assert!(!goes(mode, "/home/user/papers/one.txt"), "{mode:?}");
        }
        assert!(goes(Mode::Smart, "/home/user/papers/one.txt") && goes(free, "/home/user/papers/one.txt"));
        for secret in ["/home/user/.ssh/id_ed25519", "/home/user/papers/.env", "/home/user/.aws/credentials"] {
            assert!(!goes(Mode::Smart, secret), "{secret}");
        }
        let own = std::env::var_os("EVA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::Path::new(&std::env::var("HOME").unwrap_or_default()).join(".eva-runtime"));
        for name in ["judge.json", "work-level.json", "secrets.env"] {
            assert!(!goes(Mode::Smart, own.join(name).to_str().unwrap()) && !goes(free, own.join(name).to_str().unwrap()), "{name}");
        }
    }

    /// The web interface writes the modes itself, because a chat has them before Eva answers.
    #[test]
    fn the_web_interface_says_the_same_words_about_the_modes() {
        let page = String::from_utf8(eva_web::asset("ui/box-mode.js").expect("the menu").bytes.to_vec()).unwrap();
        for (id, mode) in [("strict", Mode::Strict), ("ask", Mode::Changes), ("edits", Mode::Edits), ("smart", Mode::Smart)] {
            let line = format!("{id}: [\"{}\", \"{}\"]", mode.label(), mode.line());
            assert!(page.contains(&line), "box-mode.js should say: {line}");
        }
        let everything = Mode::Everything(Boxes::default());
        assert!(page.contains(&format!("EVERYTHING = \"{}\"", everything.line())));
        let shared = String::from_utf8(eva_web::asset("ui/approval-session.js").expect("the cards").bytes.to_vec()).unwrap();
        assert!(shared.contains(&format!("ALLOW_ALL_LABEL = \"{}\"", everything.label())));
        // The warning and the two boxes come from Eva and are written nowhere else.
        for text in [WARNING, NEVER, BOX_IN_MY_NAME, BOX_DELETES] {
            assert!(!page.contains(text) && !shared.contains(text), "{text}");
        }
    }
}
