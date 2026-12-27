//! A small window starts with room to talk: most tools wait by their names, and the words about a
//! tool come with it. What the person set and the rules of safety are there at every size.
use super::*;
use eva_harness::TokenEstimator;

/// What Eva itself may take of a window of 8,192 tokens, by Eva's own count, which is a little high.
const MOST: usize = 3_000;

struct Chat {
    f: ProjectFixture,
    cfg: EvaConfig,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl Chat {
    fn new(window: usize, answers: Vec<String>) -> Self {
        let mut f = project_fixture("harness-small-window");
        let (url, asked) = spawn_scripted_openai(answers);
        let mut cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
        cfg.web.enabled = true;
        // Skills of its own: a new computer has none in the home folder.
        for skill in ["demo-bread", "demo-invoices"] {
            let folder = f.dir.join("skills").join(skill);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("SKILL.md"), format!("---\nname: {skill}\ndescription: How {skill} goes\n---\nStep by step.\n")).unwrap();
        }
        cfg.connectors.skills_dirs = vec![f.dir.join("skills").to_string_lossy().into_owned()];
        // A second model, so that the chat can change to it.
        let mut second = cfg.lanes[0].clone();
        second.id = "second".into();
        cfg.lanes.push(second);
        f.db.save_core_note("bread", "Baked on Fridays.", "facts", crate::memory::Origin::Owner).unwrap();
        let options = json!({
            "model": {"engine": "harness", "model": format!("lane:{}", cfg.lanes[0].id)}, "context_window": window, "shared_memory": true
        });
        f.db.open_conn().unwrap().execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES ('eva',1,'key',0,0,?1)", [options.to_string()]).unwrap();
        f.db.agent = crate::agent_spaces::load(&f.db, "eva").unwrap();
        // The page of the app, open at a chat of its owner.
        f.db.direct_chat = true;
        f.db.reviewed_agent_revision = Some(1);
        Self { f, cfg, asked }
    }

    fn say(&self, text: &str) {
        let mut dot = dot_with_cap("eva", "orchestrator");
        dot.instructions = "Always name the bakery Demo Crumbs.".into();
        run_harness_turn_with_env_and_extras(
            &self.cfg, &self.f.db, &dot, "eva", "th-small", "turn", "local-owner", text, &crate::router::no_progress, &no_delta,
            &AtomicBool::new(false), None, &BinEnv::default(), HarnessTurnExtras::default(),
        )
        .unwrap();
    }

    fn request(&self, at: usize) -> (String, Vec<Value>) {
        let asked = self.asked.lock().unwrap();
        (asked[at]["messages"][0]["content"].as_str().unwrap().to_string(), asked[at]["tools"].as_array().unwrap().clone())
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.f.dir);
    }
}

fn names(tools: &[Value]) -> Vec<&str> {
    tools.iter().filter_map(|tool| tool["function"]["name"].as_str()).collect()
}

fn tokens(prompt: &str, tools: &[Value]) -> usize {
    let specs = tools.iter().map(|tool| eva_harness::ToolSpec {
        name: tool["function"]["name"].as_str().unwrap().into(),
        description: tool["function"]["description"].as_str().unwrap().into(),
        parameters_schema: tool["function"]["parameters"].clone(),
    });
    TokenEstimator::raw_estimate_request(&[eva_harness::Message::system(prompt)], &specs.collect::<Vec<_>>())
}

/// True at every size. The second form is for a small window.
const ALWAYS: &[(&str, &str)] = &[
    ("Always name the bakery Demo Crumbs.", "Always name the bakery Demo Crumbs."),
    ("bread: Baked on Fridays.", "bread: Baked on Fridays."),
    (UNTRUSTED_CONTENT_INSTRUCTION, UNTRUSTED_CONTENT_INSTRUCTION),
    ("drafts and approval", "drafts and approval"),
    ("Never ask for a password", "Never ask for a password"),
    ("never claim that you see their Chrome", "never claim that you see their Chrome"),
    ("never say that you cannot reach their files", "Never say that you cannot reach their files"),
    ("Never keep passwords", "never a password"),
    ("end the answer with up to three next steps", "end the answer with up to three next steps"),
];

#[test]
fn a_chat_in_a_small_window_has_most_of_it_for_the_conversation_and_every_rule() {
    let small = Chat::new(8_192, vec![sse_text("Hi.")]);
    small.say("Hello");
    let (prompt, tools) = small.request(0);
    let used = tokens(&prompt, &tools);
    assert!(used < MOST, "{used} tokens\n{:?}\n{prompt}", names(&tools));

    let large = Chat::new(100_000, vec![sse_text("Hi.")]);
    large.say("Hello");
    let (whole, all) = large.request(0);
    for (in_whole, in_small) in ALWAYS {
        assert!(whole.contains(in_whole), "a large window misses: {in_whole}");
        assert!(prompt.contains(in_small), "a small window misses: {in_small}\n{prompt}");
    }
    // Nothing is out of reach: a tool is there, or its name is, and the same goes for a skill.
    let waiting = tools.iter().find(|tool| tool["function"]["name"] == "load_tools").unwrap()["function"]["description"].as_str().unwrap();
    for name in names(&all) {
        assert!(names(&tools).contains(&name) || waiting.contains(name), "{name} is gone: {waiting}");
    }
    let skills = whole.split("Available skills").nth(1).unwrap().lines().filter_map(|line| line.strip_prefix("- ")?.split(':').next());
    let listed = prompt.split("Available skills").nth(1).unwrap();
    for skill in skills {
        assert!(listed.contains(skill), "the skill {skill} is gone");
    }
    // A large window has it all from the start.
    assert!(whole.contains("<eva_app>") && whole.contains("<folders>") && !whole.contains("eva-app"), "{whole}");
    assert!(!names(&all).contains(&"load_tools"), "{:?}", names(&all));
}

#[test]
fn the_words_about_routines_come_with_their_tool_and_the_guide_of_the_app_is_a_skill() {
    let chat = Chat::new(8_192, vec![
        sse_tool_call("a", "load_tools", r#"{"names":["set_up"]}"#),
        sse_tool_call("b", "read_skill", r#"{"name":"eva-app"}"#),
        sse_text("Ready."),
    ]);
    chat.say("Every weekday at 8 give me a brief about bread");
    let (before, _) = chat.request(0);
    let (after, tools) = chat.request(1);
    let rule = "The schedule alone decides when a routine runs";
    assert!(!before.contains(rule) && after.contains(rule), "{after}");
    assert!(names(&tools).contains(&"set_up"), "{:?}", names(&tools));
    let answer = chat.asked.lock().unwrap()[2]["messages"].to_string();
    assert!(answer.contains("[Routines](#/routines)"), "{answer}");
}
