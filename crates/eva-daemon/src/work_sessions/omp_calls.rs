//! What OMP leaves out when it asks. Its question shows only the first of several helpers or
//! changes, only the action of a debugger, and cuts long text. A line break in a file name can pass
//! for the next line of the question. The call itself arrives just before the question, so Eva keeps
//! it until the call ends.
use super::*;
use crate::work_policy::starts_helpers;

/// Calls kept at once. OMP runs far fewer side by side.
const KEPT: usize = 32;

#[derive(Default)]
pub(super) struct Calls(VecDeque<Call>);

struct Call {
    id: String,
    tool: String,
    args: Value,
}

impl Calls {
    /// Keep the arguments of a call that starts and forget one that ended.
    pub(super) fn note(&mut self, ev: &NormalizedEvent) {
        let Some(id) = ev.payload["tool_call_id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        match ev.kind.as_str() {
            "tool_start" => {
                if self.0.len() == KEPT {
                    self.0.pop_front();
                }
                let tool = ev.payload["tool_name"].as_str().unwrap_or_default().to_owned();
                self.0.push_back(Call { id: id.to_owned(), tool, args: ev.payload["args"].clone() });
            }
            "tool_end" => self.0.retain(|call| call.id != id),
            _ => {}
        }
    }

    /// Put what the call really says into OMP's question about it.
    pub(super) fn complete(&self, question: &mut Value) {
        let id = question["tool_call_id"].as_str().unwrap_or_default();
        let tool = question["tool_name"].as_str().unwrap_or_default().to_owned();
        // The text of another call would be worse than none.
        let Some(Call { args, .. }) = self.0.iter().find(|call| call.id == id && call.tool == tool) else { return };
        if starts_helpers(&tool) {
            let (summary, detail) = helpers(args);
            question["summary"] = json!(summary);
            question["detail"] = json!(detail);
            return;
        }
        if let Some(path) = args["path"].as_str().filter(|p| p.contains(['\n', '\r'])) {
            // One quoted line, which the policy never takes for a plain file name.
            question["detail"] = json!(format!("Path: {}", json!(path)));
            question["path"] = Value::Null;
            question["summary"] = json!("Change a file whose name has a line break");
        }
        // OMP's question has only the command, not that it goes on running as a service.
        if args["command"].is_string() {
            question["also"] = json!(rest(args, &["command", "i"]));
        }
        // Eva judges what OMP wrote, because she knows its form. The person reads the call.
        let said = question["detail"].as_str().unwrap_or_default();
        if says_all(&tool, said) {
            // Its lines come without the carriage return that a shell takes for a part of a word.
            if let Some(command) = args["command"].as_str().filter(|command| command.contains('\r')) {
                question["whole_command"] = json!(command);
            }
            return;
        }
        let whole = whole(args).map(|whole| with_notes(said, &whole));
        if let Some(whole) = whole {
            question["whole"] = json!(whole);
            question["whole_command"] = args["command"].clone();
        }
    }
}

/// Whether OMP's text is all of the call. It writes out a command, and the values of a tool that has
/// no form of its own. Every other form names only some values, and a new one may come at any time.
fn says_all(tool: &str, said: &str) -> bool {
    let first = said.lines().find(|line| !is_a_note(line)).unwrap_or_default();
    !eva_approvals::leaves_out(tool, said) && (first.starts_with("Command:") || first == "Arguments:")
}

fn is_a_note(line: &str) -> bool {
    line.starts_with("Origin:") || line.starts_with("Reason:")
}

/// The call under what OMP itself says about it: where the tool comes from and why it asks.
fn with_notes(said: &str, whole: &str) -> String {
    said.lines().take_while(|line| is_a_note(line)).chain([whole]).collect::<Vec<_>>().join("\n")
}

/// Everything a call says, for the person: what it runs or writes first, then every other value.
fn whole(args: &Value) -> Option<String> {
    values(args, "")
}

/// With `further_in` before each line of a longer value, none of them looks like another value.
fn values(args: &Value, further_in: &str) -> Option<String> {
    let all = args.as_object().filter(|all| !all.is_empty())?;
    let line = |(name, value): (&String, &Value)| match value.as_str() {
        // A line break in the name of a file must not pass for the next value.
        Some(path) if name == "path" && path.contains(['\n', '\r']) => format!("Path: {}", json!(path)),
        Some(text) if name != "content" && !text.contains(['\n', '\r']) => format!("{}: {text}", labelled(name)),
        Some(text) => format!("{}:\n{further_in}{}", labelled(name), text.replace('\n', &format!("\n{further_in}"))),
        None => format!("{}: {}", labelled(name), serde_json::to_string_pretty(value).unwrap_or_default()),
    };
    let mut rows: Vec<_> = all.iter().collect();
    rows.sort_by_key(|(name, value)| match name.as_str() {
        "path" | "command" => 0,
        // The page takes what stands after this label for the content of the file.
        "content" => 3,
        _ if value.as_str().is_some_and(|text| text.contains('\n')) => 2,
        _ => 1,
    });
    Some(rows.into_iter().map(line).collect::<Vec<_>>().join("\n"))
}

fn labelled(name: &str) -> String {
    // The short name of what OMP's model says that a call is for.
    if name == "i" {
        return "Purpose".into();
    }
    let mut label = name.replace('_', " ");
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    eva_approvals::visible_name(&label)
}

/// Every helper of one call with its whole assignment.
fn helpers(args: &Value) -> (String, String) {
    // One helper stands in the call itself.
    let (tasks, of_the_call): (Vec<&Value>, _) = match args["tasks"].as_array().filter(|tasks| !tasks.is_empty()) {
        Some(tasks) => (tasks.iter().collect(), Vec::new()),
        None => (vec![args], HELPER.to_vec()),
    };
    let first = tasks.first().map(|task| helper(task)).unwrap_or_default();
    let others = match tasks.len() - 1 {
        0 => String::new(),
        1 => "\n+1 more task".into(),
        n => format!("\n+{n} more tasks"),
    };
    let summary = crate::work_policy::parse_approval_detail("task", &(first + &others)).summary;
    let mut parts: Vec<String> = Vec::new();
    for (i, task) in tasks.iter().enumerate() {
        let title = if tasks.len() > 1 { format!("Helper {} of {}\n", i + 1, tasks.len()) } else { String::new() };
        let more = rest(task, &HELPER).filter(|_| of_the_call.is_empty());
        parts.push([Some(title + &helper(task)), more].into_iter().flatten().collect::<Vec<_>>().join("\n"));
    }
    if let Some(shared) = text(&args["context"]) {
        parts.push(format!("Context for every helper:\n{shared}"));
    }
    parts.extend(rest(args, &[["tasks", "context"].as_slice(), &of_the_call].concat()));
    (summary, parts.join("\n\n"))
}

/// What [`helper`] writes out.
const HELPER: [&str; 5] = ["name", "agent", "model", "task", "steps"];

/// Every other value of a call, so that none is allowed unseen.
fn rest(args: &Value, shown: &[&str]) -> Option<String> {
    let other = |(name, value): &(&String, &Value)| !shown.contains(&name.as_str()) && !value.is_null();
    let further_in = if shown.contains(&"command") { "    " } else { "" };
    values(&Value::Object(args.as_object()?.iter().filter(other).map(|(name, value)| (name.clone(), value.clone())).collect()), further_in)
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|v| !v.is_empty())
}

fn helper(task: &Value) -> String {
    let mut lines = Vec::new();
    for (key, label) in [("name", "Name"), ("agent", "Agent"), ("model", "Model")] {
        if let Some(value) = text(&task[key]) {
            lines.push(format!("{label}: {}", value.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    if let Some(task) = text(&task["task"]) {
        lines.push(format!("Task:\n{task}"));
    }
    let steps = task["steps"].as_array().into_iter().flatten().filter_map(text);
    let steps: Vec<String> = steps.enumerate().map(|(i, step)| format!("{}. {step}", i + 1)).collect();
    if !steps.is_empty() {
        lines.push(format!("Task:\n{}", steps.join("\n")));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(id: &str, tool: &str, args: Value) -> NormalizedEvent {
        NormalizedEvent::new("tool_start", json!({"tool_call_id":id, "tool_name":tool, "args":args}))
    }

    #[test]
    fn a_question_about_helpers_shows_every_assignment_in_full() {
        let long = "Read every note. ".repeat(200);
        let mut calls = Calls::default();
        calls.note(&start("c1", "task", json!({
            "context":"The notes are in docs.",
            "tasks":[
                {"name":"Reader", "agent":"scout", "task":long},
                {"name":"Fixer", "agent":"task", "model":"demo/new", "steps":["Fix the test.", "Run it."]},
            ],
        })));
        let ask = |calls: &Calls, id: &str| {
            let mut question = json!({
                "tool_call_id":id, "tool_name":"task",
                "detail":"Batch agents: scout ×1, task ×1\nName: Reader\nAgent: scout\nTask:\nRead[…9ch elided…]\n+1 more task",
            });
            calls.complete(&mut question);
            question
        };
        let question = ask(&calls, "c1");
        assert_eq!(question["summary"].as_str().unwrap().split(": ").next(), Some("Start helper Reader (scout) and 1 more"));
        let detail = question["detail"].as_str().unwrap();
        assert!(detail.contains(long.trim()));
        assert!(detail.contains(
            "Helper 2 of 2\nName: Fixer\nAgent: task\nModel: demo/new\nTask:\n1. Fix the test.\n2. Run it."
        ));
        assert!(detail.ends_with("Context for every helper:\nThe notes are in docs."));
        // Another call keeps OMP's own text.
        assert!(ask(&calls, "c2")["detail"].as_str().unwrap().ends_with("+1 more task"));

        calls.note(&start("c3", "task", json!({"agent":"scout", "task":format!("{} the end", "x".repeat(50_000))})));
        assert!(ask(&calls, "c3")["detail"].as_str().unwrap().ends_with("x the end"));
        calls.note(&NormalizedEvent::new("tool_end", json!({"tool_call_id":"c1"})));
        assert!(ask(&calls, "c1")["detail"].as_str().unwrap().ends_with("+1 more task"));
    }

    #[test]
    fn what_omp_cuts_out_of_its_question_comes_from_the_call() {
        let long = format!("{}KEY=last", "KEY=1\n".repeat(400));
        let mut calls = Calls::default();
        calls.note(&start("w", "write", json!({"content":long, "path":".env"})));
        calls.note(&start("e", "edit", json!({"path":"a.md", "input":"[a.md]\nSWAP 1..2:\n+New"})));
        calls.note(&start("b", "bash", json!({"command":format!("echo {long}"), "timeout":300})));
        calls.note(&start("s", "bash", json!({"i":"Serving", "command":"make serve", "name":"demo-server"})));
        calls.note(&start("r", "bash", json!({"command":"cd demo\r\nrm x", "env":"A=1\nCwd: docs", "x\nCwd":"docs"})));
        let ask = |id: &str, tool: &str, detail: &str| {
            let mut question = json!({"tool_call_id":id, "tool_name":tool, "detail":detail});
            calls.complete(&mut question);
            assert_eq!(question["detail"], detail, "OMP's own words are judged");
            question
        };
        let write = ask("w", "write", "Path: .env\nContent:\nKEY=1\n[…2000ch elided…]\nKEY=last");
        assert_eq!(write["whole"], format!("Path: .env\nContent:\n{long}"));
        // Of an edit OMP names only the file.
        assert_eq!(ask("e", "edit", "File: a.md")["whole"], "Path: a.md\nInput:\n[a.md]\nSWAP 1..2:\n+New");
        // OMP's note above its text stays.
        let noted = ask("e", "edit", "Reason: Sensitive\nFile: a.md\nMove: a.md → b.md");
        assert_eq!(noted["whole"], "Reason: Sensitive\nPath: a.md\nInput:\n[a.md]\nSWAP 1..2:\n+New");
        let bash = ask("b", "bash", "Command: echo KEY=1 […2000ch elided…]");
        assert_eq!(bash["whole"], format!("Command:\necho {long}\nTimeout: 300"));
        assert_eq!((&bash["whole_command"], &bash["also"]), (&json!(format!("echo {long}")), &json!("Timeout: 300")));
        // A short command stands there, and not that it goes on as a service.
        let service = ask("s", "bash", "Command: make serve");
        assert_eq!((&service["also"], service.get("whole")), (&json!("Name: demo-server"), None));
        assert_eq!(labelled("i"), "Purpose");
        // OMP's question comes without the carriage return, and a value can have lines like Eva's own.
        let row = ask("r", "bash", "Command: cd demo\nrm x");
        assert_eq!((&row["whole_command"], &row["also"]), (&json!("cd demo\r\nrm x"), &json!("X\\x0aCwd: docs\nEnv:\n    A=1\n    Cwd: docs")));
        // Nothing is missing in the first two. Eva does not know the call of the next one, and the
        // last one names a call of another tool.
        for (id, tool, detail) in [
            ("b", "bash", "Command: ls"), ("b", "bash", "Reason: Sensitive\nCommand:\n  ✓ ls (allowed: ls)\n  ? make (requires approval)"),
            ("x", "edit", "File: a.md"), ("w", "edit", "File: a.md"),
        ] {
            assert_eq!(ask(id, tool, detail).get("whole"), None, "{id}");
        }
    }

    /// The questions are the ones that OMP 19 writes for these calls. None of them says that
    /// something is missing in it.
    #[test]
    fn a_question_that_names_only_some_values_shows_the_whole_call() {
        for (tool, args, detail, missing) in [
            ("ast_edit", json!({"ops":[{"pat":"a()", "out":"b()"}, {"pat":"check($X)", "out":"true"}], "paths":["src"]}),
             "Pattern: a()\nReplacement: b()\n+1 more op\nPaths: src", "check($X)"),
            ("lsp", json!({"action":"rename", "file":"src/lib.rs", "line":4, "symbol":"check", "new_name":"skip", "apply":true}),
             "Action: rename\nFile: src/lib.rs", "New name: skip"),
            ("debug", json!({"i":"Cleaning", "action":"evaluate", "expression":"system(\"make clean\")", "context":"repl"}),
             "Action: evaluate", "Expression: system(\"make clean\")"),
            ("eval", json!({"language":"py", "code":"print(1)", "reset":true}),
             "Language: python\nCode:\nprint(1)", "Reset: true"),
            ("task", json!({"agent":"scout", "task":"Read.", "isolated":false}), "Agent: scout\nTask:\nRead.", "Isolated: false"),
            ("task", json!({"tasks":[{"agent":"scout", "task":"Read.", "cwd":"../other"}], "context":"Notes"}),
             "Batch agents: scout ×1\nAgent: scout\nTask:\nRead.", "Cwd: ../other"),
            // Here nothing is missing, and Eva has to know that too.
            ("debug", json!({"action":"continue"}), "Action: continue", "Action: continue"),
        ] {
            let mut calls = Calls::default();
            calls.note(&start("c1", tool, args));
            let mut question = json!({"tool_call_id":"c1", "tool_name":tool, "detail":detail});
            calls.complete(&mut question);
            let whole = question["whole"].as_str();
            assert!(whole.is_some() || tool == "task", "{tool}");
            let shown = whole.or(question["detail"].as_str()).unwrap();
            assert!(shown.contains(missing), "{tool}: {shown}");
            assert_eq!(shown.matches("Read.").count(), usize::from(tool == "task"), "{shown}");
        }
    }

    #[test]
    fn a_line_break_in_a_file_name_cannot_pass_for_the_content() {
        let path = "notes\nContent:\n/../../other/x";
        let mut calls = Calls::default();
        calls.note(&start("c1", "write", json!({"path":path, "content":"hi"})));
        let mut question = json!({
            "tool_call_id":"c1", "tool_name":"write", "path":"notes", "summary":"Write notes",
            "detail":format!("Path: {path}\nContent:\nhi"),
        });
        calls.complete(&mut question);
        let decision = evaluate_policy(
            TrustMode::ExperiencedEngineer, WorkLevel::Balanced, &HashSet::new(),
            Path::new("/home/user/demo-repo"), "write", question["detail"].as_str().unwrap(),
        );
        assert!(matches!(decision, PolicyDecision::AskHuman { .. }), "{decision:?}");
        assert_eq!(question["path"], Value::Null);
        assert_eq!(question["whole"], format!("Path: {}\nContent:\nhi", json!(path)));
    }
}
