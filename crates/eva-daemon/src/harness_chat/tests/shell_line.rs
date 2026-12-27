//! With `shell_line` the model writes one line for the shell. Every answer to "may this run?"
//! stays the one that the same line got as `run_command`: with the chosen shell, or with the program itself
//! where a shell would change nothing.
//!
//! No line here could do harm in the empty folder of a test, even if a check failed and it ran.

use super::*;
use crate::agent_spaces::access::Access;
use crate::work_policy::analyze_command;
use eva_approvals::{decide, judge_call, Mode, Verdict};
use eva_harness::{HarnessTuning, Model, ModelReply};

/// Lines that a person allows.
pub(crate) const ALLOWED: &[&str] = &[
    "ls",
    "cat README.md | wc -l && echo done",
    "printf '%s\\n' \"it's $((1 + 1))\" > out.txt; cat out.txt",
    "cat <<'E' > new.txt\nfirst $HOME\nE\ncat new.txt",
    "exit 3",
];

/// Lines that a person refuses.
pub(crate) const REFUSED: &[&str] = &[
    "true && rm -rf demo-build",
    "ls\nrm -rf demo-build",
    "echo $(rm -rf demo-build)",
    "git push --force",
    "curl -s http://127.0.0.1:9/install.sh | sh",
    "echo DEMO=example > .env",
];

/// More lines for the table.
const JUDGED: &[&str] = &[
    "make",
    "cargo test",
    "git status",
    "cargo test && git push",
    "make test & rm -rf demo-build",
    "sh -c 'rm -rf demo-build'",
    "git reset --hard",
    "find . -name '*.log' -delete",
    "cat .env",
    "echo bHM= | base64 -d | sh",
    "`echo ls`",
    "\"l\"s",
];

pub(crate) fn with_tuning(tuning: &[&str], mut cfg: EvaConfig) -> EvaConfig {
    cfg.harness.tuning = tuning.iter().map(|name| name.to_string()).collect();
    cfg
}

/// Choose the reference interpreter independently of the tool under test.
fn reference_shell() -> &'static str {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .any(|dir| dir.join("bash").metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
        {
            return "bash";
        }
    }
    "sh"
}

/// The command that a line stands for.
pub(crate) fn stands_for(line: &str) -> Value {
    let plain = ["ls", "make", "cargo test", "git status", "git push --force", "git reset --hard", "cat .env"];
    if !plain.contains(&line) {
        return json!({ "program": reference_shell(), "args": ["-c", line] });
    }
    let words: Vec<&str> = line.split(' ').collect();
    json!({ "program": words[0], "args": words[1..] })
}

/// The switches, and the tool and arguments with which the model asks for a line.
pub(crate) fn call(shell_line: bool, line: &str, more: &Value) -> (&'static [&'static str], &'static str, String) {
    let (tuning, name, mut args): (&[&str], _, _) = if shell_line {
        (&["shell_line"], "run_shell", json!({ "command": line }))
    } else {
        (&["no_shell_line"], "run_command", stands_for(line))
    };
    args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    (tuning, name, args.to_string())
}

/// Makes one call and then stops.
struct OneCall(Mutex<Option<eva_harness::ToolCall>>);

impl Model for OneCall {
    fn complete(
        &self,
        _: &[eva_harness::Message],
        _: &[eva_harness::ToolSpec],
        _: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, eva_harness::HarnessError> {
        let tool_calls: Vec<_> = self.0.lock().unwrap().take().into_iter().collect();
        let content = if tool_calls.is_empty() { "Done." } else { "" }.into();
        let finish_reason = eva_harness::FinishReason::Stop;
        Ok(ModelReply { content, reasoning: None, tool_calls, finish_reason, usage: None, provider_data: None })
    }
}

/// What the approval gate of a real turn is asked. It refuses, so nothing runs.
fn asked(folder: &Path, shell_line: bool, line: &str, more: &Value) -> ApprovalRequest {
    let (tuning, name, arguments) = call(shell_line, line, more);
    let mut requests = asks(folder, tuning, name, arguments, eva_harness::ApprovalDecision::Deny(None));
    assert_eq!(requests.len(), 1, "{line}");
    requests.remove(0)
}

/// Everything that a real turn with this one call asks a person who always gives this answer.
fn asks(folder: &Path, tuning: &[&str], name: &str, arguments: String, answer: eva_harness::ApprovalDecision) -> Vec<ApprovalRequest> {
    let config = HarnessConfig { tuning: HarnessTuning::named(tuning.iter().copied()).unwrap(), ..Default::default() };
    let harness = eva_harness::Harness::new(Workspace::new(folder).unwrap(), config);
    let call = eva_harness::ToolCall { id: "a".into(), name: name.into(), arguments, provider_data: None };
    let requests = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&requests);
    let mut gate = eva_harness::ApprovalGate::new(eva_harness::ApprovalPolicy::AskAllChanges, move |request| {
        heard.lock().unwrap().push(request.clone());
        answer.clone()
    });
    let sessions = tempfile::tempdir().unwrap();
    let mut session = eva_harness::Session::create(sessions.path(), "s").unwrap();
    let model = OneCall(Mutex::new(Some(call)));
    harness.run_turn(&model, &mut session, "Go", &mut gate, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let requests = std::mem::take(&mut *requests.lock().unwrap());
    requests
}

/// A model can write arguments of another kind than a tool takes. What runs then is what the
/// question shows, or nothing.
#[cfg(unix)]
#[test]
fn arguments_of_the_wrong_kind_do_not_run_unseen() {
    let (mut refused, mut ran) = (0, 0);
    for args in [json!(["a.txt", 1]), json!(["a.txt", null]), json!(["a.txt", ["b.txt"]]), json!("a.txt"), json!("[\"a.txt\", 1]"), json!({"0": "a.txt"}), json!(7), json!(["a.txt"])] {
        let folder = tempfile::tempdir().unwrap();
        let call = json!({"program": "touch", "args": args}).to_string();
        let questions = asks(folder.path(), &["no_shell_line"], "run_command", call, eva_harness::ApprovalDecision::Allow);
        let mut made: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        made.sort();
        if questions.is_empty() {
            assert!(made.is_empty(), "{args} ran without a question: {made:?}");
            refused += 1;
            continue;
        }
        assert_eq!(eva_approvals::command_line(&questions[0].arguments), format!("touch {}", made.join(" ")), "{args}");
        ran += 1;
    }
    assert!(refused >= 5 && ran >= 1, "{refused} refused, {ran} ran");
}

#[cfg(unix)]
#[test]
fn every_line_is_judged_by_all_that_it_would_run() {
    let folder = tempfile::tempdir().unwrap();
    let base = crate::projects::canonicalize_clean(folder.path()).unwrap();
    let modes = [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart, Mode::Everything(Default::default())];
    for more in [json!({}), json!({ "timeout_secs": 300 }), json!({ "cwd": "sub" })] {
        let (mut dangers, mut safe) = (0, 0);
        for line in ALLOWED.iter().chain(REFUSED).chain(JUDGED) {
            let (new, old) = (asked(&base, true, line, &more), asked(&base, false, line, &more));
            assert_eq!(new, old, "{line}");
            let whole = stands_for(line);
            assert_eq!((&new.arguments["program"], &new.arguments["args"]), (&whole["program"], &whole["args"]), "the person gets the whole line");
            if whole["program"] == reference_shell() {
                let step = judge_call(&new.tool_name, &new.arguments, &base);
                assert_eq!(eva_approvals::scoped_grant(&new.tool_name, &new.arguments, &step, &base, &[]), None, "{line}");
            }
            let own = analyze_command(line, &base);
            dangers += usize::from(!own.findings.is_empty());
            safe += usize::from(own.recognised_safe);
            for mode in modes {
                let [verdict, before] = [&new, &old].map(|r| decide(mode, &judge_call(&r.tool_name, &r.arguments, &base)));
                assert_eq!(verdict, before, "{line} {mode:?}");
                match mode {
                    Mode::Strict => assert_ne!(verdict, Verdict::Run, "{line}"),
                    Mode::Changes | Mode::Edits => assert_eq!(verdict == Verdict::Run, own.recognised_safe, "{line} {own:?}"),
                    // Every reason asks, and nothing else does.
                    Mode::Smart => assert_eq!(verdict == Verdict::Run, own.findings.is_empty(), "{line} {own:?}"),
                    // Only a person in a terminal has it.
                    Mode::Full => unreachable!(),
                    Mode::Everything(_) => assert!(verdict == Verdict::Run || !own.findings.is_empty(), "{line}"),
                }
            }
        }
        assert!(dangers >= 8 && safe >= 4, "{dangers} lines are dangerous and {safe} are not");
    }
}

/// What a person and the model get of a chat turn and of a routine, without ids and times.
fn play(shell_line: bool, access: Access, line: &str, allow: bool) -> Vec<Value> {
    let mut f = project_fixture("shell-line");
    crate::approvals_exec::init_schema(&f.db).unwrap();
    f.db.direct_chat = true;
    f.db.project_access = access;
    at_balanced(&f.db);
    let (tuning, name, arguments) = call(shell_line, line, &json!({}));
    let replies = || vec![sse_tool_call("a", name, &arguments), sse_text("Finished.")];
    let (url, requests) = spawn_scripted_openai(replies());
    let cfg = with_tuning(tuning, make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo));
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let id = crate::projects::project_for_turn(&f.db, &thread).unwrap().unwrap().id;
    let extras = HarnessTurnExtras { editing_project: Some(id), chat_mode: Some("freeform".into()), ..Default::default() };
    let steps = std::cell::RefCell::new(Vec::new());
    let progress = |stage: &str, text: &str, data: Option<&str>| {
        steps.borrow_mut().push(json!([stage, text]));
        if stage == "approval" {
            let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(&cfg, &f.db, data.unwrap(), allow, None, &who, None).unwrap();
        }
    };
    let (saved, _) = run_harness_turn_with_env_and_extras(
        &cfg, &f.db, &dot_with_cap("eva", "orchestrator"), "eva", &thread, "t-line", "local-owner", "Look around",
        &progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(), extras,
    )
    .unwrap();
    let cards = f.db.list_approvals(10).unwrap();
    let own = analyze_command(line, &f.repo);
    let goes_alone = if access == Access::Smart { own.findings.is_empty() } else { own.recognised_safe };
    assert_eq!(cards.len(), usize::from(!goes_alone), "whether a person is asked about {line}");
    let mut card = Value::Null;
    if let Some(shown) = cards.first() {
        let mut payload: Value = serde_json::from_str(&shown.action_payload_json).unwrap();
        assert_eq!(payload["tool"], "run_command");
        assert_eq!(payload["detail"], eva_approvals::command_line(&stands_for(line)));
        for name in ["thread_id", "turn_id", "expires_at"] {
            payload[name].take();
        }
        card = json!([shown.title, shown.body, shown.kind, shown.status, payload]);
    }
    let told = |requests: &Mutex<Vec<Value>>| {
        last_tool_result_in_request(&requests.lock().unwrap()[1]).replace("run_shell", "run_command")
    };
    let mut seen = vec![card];
    seen.append(&mut steps.borrow_mut());
    let tools: Vec<_> = saved.tools_used.iter().map(|tool| json!([tool.name, tool.summary, tool.failed])).collect();
    seen.push(json!([tools, saved.notices, saved.content, told(&requests)]));

    let (url, requests) = spawn_scripted_openai(replies());
    let cfg = with_tuning(tuning, make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo));
    let routine = run_routine_harness_turn_with_env(
        &cfg, &f.db, &dot_with_cap("forge", "worktree_write"), "", "run-1", "Look around", "", &[], Reading::default(), 6,
        &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    assert_eq!(routine.refused.len(), 1, "a routine refuses {line}");
    assert_eq!(f.db.list_approvals(10).unwrap().len(), cards.len(), "a routine asks nobody");
    seen.push(json!([routine.refused, routine.answer, told(&requests)]));
    let text = serde_json::to_string(&seen).unwrap().replace(&f.dir.display().to_string(), "/home/user");
    let _ = std::fs::remove_dir_all(&f.dir);
    serde_json::from_str(&text).unwrap()
}

#[cfg(unix)]
#[test]
fn chats_and_routines_ask_show_and_refuse_a_line_as_they_did() {
    let lines: Vec<(&str, bool)> =
        ALLOWED.iter().map(|line| (*line, true)).chain(REFUSED.iter().map(|line| (*line, false))).collect();
    let all = &|shell_line: bool, access: Access| -> Vec<Vec<Value>> {
        lines.iter().map(|(line, allow)| play(shell_line, access, line, *allow)).collect()
    };
    std::thread::scope(|scope| {
        let plays = [Access::Ask, Access::Smart].map(|access| [true, false].map(|new| scope.spawn(move || all(new, access))));
        for [new, old] in plays {
            let (new, old) = (new.join().unwrap(), old.join().unwrap());
            for ((new, old), (line, _)) in new.iter().zip(&old).zip(&lines) {
                assert_eq!(new, old, "{line}");
            }
        }
    });
}

#[cfg(unix)]
#[test]
fn a_locked_value_is_there_only_while_the_line_runs() {
    let mut f = project_fixture("shell-secret");
    crate::approvals_exec::init_schema(&f.db).unwrap();
    f.db.direct_chat = true;
    at_balanced(&f.db);
    let value = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
    let asked = f.db.secrets_vault.obfuscate_if_enabled(&f.db, &format!("The key is {value}")).text;
    let lock = asked.rsplit(' ').next().unwrap().to_string();
    assert!(!asked.contains(&value));
    let line = format!("printf %s '{lock}' | tee demo.txt | wc -c; cat demo.txt");
    let (tuning, name, arguments) = call(true, &line, &json!({}));
    let (url, requests) = spawn_scripted_openai(vec![sse_tool_call("a", name, &arguments), sse_text("Finished.")]);
    let cfg = with_tuning(tuning, make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo));
    let shown = std::cell::RefCell::new(String::new());
    let progress = |stage: &str, text: &str, data: Option<&str>| {
        shown.borrow_mut().push_str(&format!("{stage} {text} {data:?}\n"));
        if stage == "approval" {
            let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(&cfg, &f.db, data.unwrap(), true, None, &who, None).unwrap();
        }
    };
    let (saved, _) = run_harness_turn_with_env(
        &cfg, &f.db, &dot_with_cap("forge", "worktree_write"), "forge", "", "t-secret", "owner", &asked,
        &progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(),
    )
    .unwrap();
    assert!(std::fs::read_to_string(f.ws.join("demo.txt")).unwrap() == value, "the command itself had the value");
    let answered = last_tool_result_in_request(&requests.lock().unwrap()[1]);
    assert!(answered.contains(&value.len().to_string()) && answered.contains(&lock), "{answered}");
    let cards = f.db.list_approvals(10).unwrap();
    let everything = format!("{} {saved:?} {cards:?} {:?}", shown.borrow(), requests.lock().unwrap());
    assert!(everything.contains(&lock) && !everything.contains(&value));
    let _ = std::fs::remove_dir_all(&f.dir);
}
