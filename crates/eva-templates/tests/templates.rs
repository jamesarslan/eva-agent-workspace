use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use eva_templates::{
    bundled_templates, check_file, check_str, evaluate_needs, extract_placeholders, fill_template,
    get_template, list_template_entries, list_templates, load_templates_with_warnings,
    next_command, user_templates_dir, EnvironmentCheck, NeedKind, TemplateAction, TemplateError,
    TemplateKind, TemplateLevel, TemplateNeeds, TemplateSource,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-templates-test-{prefix}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct FakeEnv {
    packs: BTreeSet<String>,
    plugins: BTreeSet<String>,
    code_folder: bool,
    factories: Vec<String>,
    tool_model: bool,
}

impl EnvironmentCheck for FakeEnv {
    fn is_pack_ready(&self, pack_id: &str) -> bool {
        self.packs.contains(pack_id)
    }

    fn is_plugin_on(&self, plugin_id: &str) -> bool {
        self.plugins.contains(plugin_id)
    }

    fn has_code_folder(&self) -> bool {
        self.code_folder
    }

    fn factory_names(&self) -> Vec<String> {
        self.factories.clone()
    }

    fn has_tool_model(&self) -> bool {
        self.tool_model
    }
}

#[test]
fn every_builtin_template_loads_with_all_fields_and_matching_blanks() {
    let builtins = bundled_templates();
    assert!(
        builtins.len() >= 20,
        "expected at least 20 built-in templates, found {}",
        builtins.len()
    );

    let mut ids = BTreeSet::new();
    for t in &builtins {
        assert!(ids.insert(t.id.clone()), "duplicate built-in id {}", t.id);
        assert!(!t.id.trim().is_empty());
        assert!(!t.title.trim().is_empty());
        assert!(!t.description.trim().is_empty());
        assert!(
            !t.description.contains('\n'),
            "description for {} must be one line",
            t.id
        );
        assert!(!t.words.trim().is_empty());

        let placeholders: BTreeSet<String> = extract_placeholders(&t.words).into_iter().collect();
        let declared: BTreeSet<String> = t.blanks.iter().map(|b| b.name.clone()).collect();
        assert_eq!(
            declared.len(),
            t.blanks.len(),
            "duplicate blank names in {}",
            t.id
        );
        assert_eq!(
            placeholders, declared,
            "placeholders in words must match [[blanks]] for {}",
            t.id
        );
        for blank in &t.blanks {
            assert!(!blank.question.trim().is_empty());
        }
    }
}

#[test]
fn three_lists_have_expected_counts_levels_and_needs() {
    let chats = list_templates(None, Some(TemplateKind::Chat), None);
    let works = list_templates(None, Some(TemplateKind::Work), None);
    let factories = list_templates(None, Some(TemplateKind::Factory), None);

    assert!(chats.len() >= 8, "expected >= 8 chat templates");
    assert!(works.len() >= 6, "expected >= 6 work templates");
    assert!(factories.len() >= 6, "expected >= 6 factory templates");

    assert!(chats
        .iter()
        .all(|t| t.template.level == TemplateLevel::Chat));
    assert!(works
        .iter()
        .all(|t| t.template.level == TemplateLevel::Work));
    assert!(works.iter().all(|t| !t.template.needs.is_empty()));
    assert!(factories
        .iter()
        .all(|t| t.template.level == TemplateLevel::Build));
    assert!(factories
        .iter()
        .all(|t| t.template.needs.code_folder && t.template.needs.factory));

    // Level filtering matches the three lists too.
    assert_eq!(
        list_templates(None, None, Some(TemplateLevel::Chat)).len(),
        chats.len()
    );
    assert_eq!(
        list_templates(None, None, Some(TemplateLevel::Work)).len(),
        works.len()
    );
    assert_eq!(
        list_templates(None, None, Some(TemplateLevel::Build)).len(),
        factories.len()
    );
}

#[test]
fn user_template_and_builtin_override_and_broken_user_file() {
    let home = TempDir::new("user-override");
    let tpl_dir = user_templates_dir(&home.0);
    fs::create_dir_all(&tpl_dir).expect("create user templates dir");

    // 1. A brand-new user template.
    fs::write(
        tpl_dir.join("daily-journal.toml"),
        r#"id = "daily-journal"
title = "End-of-day journal"
description = "Reflect on three wins and one focus for tomorrow."
kind = "chat"
level = "chat"
words = "Help me reflect on {today}."

[[blanks]]
name = "today"
question = "How did today go?"
"#,
    )
    .expect("write user template");

    // 2. A user template overriding a built-in id (`explain-new`).
    fs::write(
        tpl_dir.join("custom-explain.toml"),
        r#"id = "explain-new"
title = "My custom explainer"
description = "Explain with diagrams and analogies."
kind = "chat"
level = "chat"
words = "Explain {topic} with one analogy."

[[blanks]]
name = "topic"
question = "Which topic?"
"#,
    )
    .expect("write override template");

    // 3. A broken user file (should be warned and skipped, not crash loading).
    fs::write(
        tpl_dir.join("broken.toml"),
        "id = \"broken\"\ntitle = \"Broken\"\nkind = \"chat\"\n",
    )
    .expect("write broken template");

    let (loaded, warnings) = load_templates_with_warnings(Some(&home.0));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].path.ends_with("broken.toml"));

    let custom = get_template(Some(&home.0), "daily-journal").expect("user template found");
    assert_eq!(custom.source, TemplateSource::User);

    let overridden = get_template(Some(&home.0), "explain-new").expect("override found");
    assert_eq!(overridden.source, TemplateSource::UserOverridesBuiltIn);
    assert_eq!(overridden.template.title, "My custom explainer");
    assert!(loaded
        .iter()
        .any(|item| { item.template.id == "explain-new" && item.source.overrides_built_in() }));
}

#[test]
fn check_reports_exact_line_of_first_mistake() {
    let home = TempDir::new("check");

    // Syntax error on line 4.
    let bad_syntax =
        "id = \"bad\"\ntitle = \"Bad\"\ndescription = \"One line\"\nkind = [unclosed\n";
    let res = check_str(bad_syntax);
    assert!(!res.ok);
    let issue = res.issue.expect("syntax issue");
    assert_eq!(issue.line, 4);

    // Undeclared placeholder on line 7.
    let undeclared = r#"id = "missing-blank"
title = "Missing blank"
description = "Uses a placeholder without declaring it."
kind = "chat"
level = "chat"
words = """
Hello {who}, welcome to {place}.
"""

[[blanks]]
name = "who"
question = "Who?"
"#;
    let res = check_str(undeclared);
    assert!(!res.ok);
    let issue = res.issue.expect("undeclared placeholder issue");
    assert_eq!(issue.line, 7);
    assert!(issue.message.contains("{place}"));

    // Unused declared blank on line 11.
    let unused = r#"id = "unused-blank"
title = "Unused blank"
description = "Declares a blank not used in words."
kind = "chat"
level = "chat"
words = "Hello world."

[[blanks]]
name = "extra"
question = "Unused?"
"#;
    let path = home.0.join("unused.toml");
    fs::write(&path, unused).expect("write unused.toml");
    let res = check_file(&path).expect("check_file");
    assert!(!res.ok);
    let issue = res.issue.expect("unused blank issue");
    assert_eq!(issue.line, 9);
    assert!(issue.message.contains("extra"));
}

#[test]
fn fill_template_handles_set_values_defaults_and_missing_blanks() {
    let tpl = get_template(None, "explain-new")
        .expect("explain-new built-in")
        .template;

    // Missing required blank `topic`.
    let err = fill_template(&tpl, &BTreeMap::new()).expect_err("missing topic");
    assert_eq!(err, TemplateError::MissingBlanks(vec!["topic".to_string()]));

    // Setting `topic` uses default for `length`.
    let mut vals = BTreeMap::new();
    vals.insert("topic".to_string(), "how bicycles stay upright".to_string());
    let filled = fill_template(&tpl, &vals).expect("filled with default");
    assert!(filled.words.contains("how bicycles stay upright"));
    assert!(filled.words.contains("a few short paragraphs"));
    assert_eq!(
        filled.values.get("length").map(String::as_str),
        Some("a few short paragraphs")
    );

    // Setting both overrides default and never double-substitutes `{length}` inside `topic`.
    vals.insert("topic".to_string(), "literal {length} braces".to_string());
    vals.insert("length".to_string(), "two sentences".to_string());
    let filled = fill_template(&tpl, &vals).expect("filled both");
    assert!(filled.words.contains("literal {length} braces"));
    assert!(filled.words.contains("two sentences"));
}

#[test]
fn empty_answers_follow_the_same_rules_as_skipping_a_question() {
    let recipe = get_template(None, "meeting-notes").unwrap().template;
    let mut answers = BTreeMap::from([
        ("recording".to_string(), " \n\t".to_string()),
        ("meeting_title".to_string(), String::new()),
    ]);
    assert_eq!(
        fill_template(&recipe, &answers),
        Err(TemplateError::MissingBlanks(vec!["recording".into()]))
    );

    answers.insert("recording".into(), "team sync.wav".into());
    let filled = fill_template(&recipe, &answers).unwrap();
    assert_eq!(filled.values["meeting_title"], "Team sync");
    assert_eq!(filled.action, TemplateAction::Run);
    assert_eq!(recipe.needs.packs, ["recording-notes"]);
    assert!(recipe.needs.tool_model);
}

#[test]
fn pasted_notes_and_release_results_stay_in_chat_and_keep_the_original_text() {
    let notes = "  [09:14] Design will review on Friday.\n[09:15] ¿Quién confirma?";
    let evidence = "build 7: unit passed\nbuild 8: {candidate} skipped  ";
    for (id, fields, source) in [
        ("meeting-actions", vec![("notes", notes)], notes),
        (
            "release-evidence",
            vec![("candidate", "build 8"), ("evidence", evidence)],
            evidence,
        ),
    ] {
        let recipe = get_template(None, id).unwrap().template;
        assert!(recipe.needs.is_empty(), "{id}");
        let expected = fields.iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(
            fill_template(&recipe, &BTreeMap::new()),
            Err(TemplateError::MissingBlanks(expected)),
            "{id}"
        );
        let answers = fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let filled = fill_template(&recipe, &answers).unwrap();
        assert_eq!(filled.action, TemplateAction::Chat);
        assert_eq!(next_command(&filled, &FakeEnv::default()), "eva chat");
        assert!(filled.words.contains(source), "{id}");
        assert!(filled.words.contains("Do not use tools"), "{id}");
    }
}

#[test]
fn project_first_check_and_cleanup_need_only_a_code_folder_and_tool_model() {
    let ready = FakeEnv {
        code_folder: true,
        tool_model: true,
        ..FakeEnv::default()
    };
    let (work, _) = list_template_entries(None, &ready, Some(TemplateKind::Work), None);
    for (id, field, input) in [
        (
            "project-first-check",
            "goal",
            "Vilket test kan jag köra lokalt?",
        ),
        ("cleanup-review", "targets", "build/\nrapport {targets}.txt"),
    ] {
        let row = work.iter().find(|r| r.template.id == id).unwrap();
        assert_eq!(row.source, TemplateSource::BuiltIn);
        assert!(row.ready, "{id}");
        let recipe = &row.template;
        assert_eq!(
            recipe.needs,
            TemplateNeeds {
                code_folder: true,
                tool_model: true,
                ..TemplateNeeds::default()
            }
        );
        let answers = BTreeMap::from([(field.into(), input.into())]);
        let filled = fill_template(recipe, &answers).unwrap();
        assert_eq!(filled.action, TemplateAction::Run);
        assert!(filled.words.contains(input), "{id}");
        assert!(filled.words.contains("confirmation before"), "{id}");
        assert!(next_command(&filled, &ready).starts_with("eva run \""));
    }

    let first = get_template(None, "project-first-check").unwrap().template;
    let default = fill_template(&first, &BTreeMap::new()).unwrap();
    assert_eq!(default.values["goal"], "Find the smallest local test");
    let cleanup = get_template(None, "cleanup-review").unwrap().template;
    assert_eq!(
        fill_template(&cleanup, &BTreeMap::new()),
        Err(TemplateError::MissingBlanks(vec!["targets".into()]))
    );
}

#[test]
fn skill_and_evidence_drafts_keep_pasted_examples_in_chat() {
    let env = FakeEnv::default();
    let (chat, _) = list_template_entries(None, &env, Some(TemplateKind::Chat), None);
    for (id, fields) in [
        ("agent-handoff", vec![("notes", "Klart. Nästa steg är {task}.")]),
        ("debugging-lesson", vec![("notes", "Fixed the date filter and checked leap day.")]),
        (
            "layout-review",
            vec![
                ("task", "Navigate with Tab"),
                ("desktop", "1440px. Focus stays on the draft."),
                ("phone", "320px. Save is out of view."),
            ],
        ),
        (
            "draft-skill",
            vec![(
                "examples",
                "A. Ordna rader efter år.\nB. Sortera nya rader efter år.",
            )],
        ),
        (
            "compare-evidence",
            vec![
                ("question", "Är ändringen snabbare?"),
                ("first", "Build 1, 50 rows, {second} = 3 ms"),
                ("second", "Build 2, 500 rows, 20 ms"),
            ],
        ),
    ] {
        let row = chat.iter().find(|r| r.template.id == id).unwrap();
        assert_eq!(row.source, TemplateSource::BuiltIn);
        assert!(row.ready && row.needs_status.is_empty(), "{id}");
        let mut answers = BTreeMap::new();
        for (i, &(key, text)) in fields.iter().enumerate() {
            let missing = fields[i..].iter().map(|(key, _)| key.to_string()).collect();
            assert_eq!(
                fill_template(&row.template, &answers),
                Err(TemplateError::MissingBlanks(missing))
            );
            answers.insert(key.to_string(), text.to_string());
        }
        let filled = fill_template(&row.template, &answers).unwrap();
        assert_eq!(filled.action, TemplateAction::Chat);
        assert_eq!(next_command(&filled, &env), "eva chat");
        assert!(filled.words.contains("Do not use tools"), "{id}");
        for (_, text) in fields {
            assert_eq!(filled.words.matches(text).count(), 1, "{id}");
        }
    }
}

#[test]
fn bug_report_needs_an_expected_result_and_a_saved_factory_in_a_code_folder() {
    let recipe = get_template(None, "bug-to-regression").unwrap().template;
    let mut answers = BTreeMap::from([("report".into(), "Empty input prints {expected}".into())]);
    assert_eq!(
        fill_template(&recipe, &answers),
        Err(TemplateError::MissingBlanks(vec!["expected".into()]))
    );
    answers.insert("expected".into(), "Show a blank line".into());
    let filled = fill_template(&recipe, &answers).unwrap();
    assert_eq!(filled.action, TemplateAction::Factory);
    assert!(filled.words.contains("Empty input prints {expected}"));
    assert!(filled.words.contains("Show a blank line"));
    assert!(filled.words.contains("approval before edits"));
    assert!(filled.words.contains("rerun the same test unchanged"));

    let env = FakeEnv {
        code_folder: true,
        factories: vec!["demo-app".into()],
        ..FakeEnv::default()
    };
    let needs = evaluate_needs(&recipe.needs, &env);
    assert!(recipe.needs.code_folder && recipe.needs.factory);
    assert!(needs.iter().all(|need| need.met));
    let command = next_command(&filled, &env);
    assert!(command.starts_with("eva factory run demo-app \""));
    assert!(command.contains("Show a blank line"));
}

#[test]
fn documented_custom_template_passes_validation_and_uses_its_default() {
    let example = include_str!("../../../docs/templates.md")
        .split_once("```toml")
        .and_then(|(_, rest)| rest.split_once("```"))
        .expect("TOML example in the gallery guide")
        .0;
    let handoff = eva_templates::parse_and_validate(example).unwrap();
    assert_eq!(handoff.id, "handoff");
    let answers = BTreeMap::from([("notes".into(), "Review {audience}".into())]);
    let filled = fill_template(&handoff, &answers).unwrap();
    assert!(filled.words.contains("the next shift"));
    assert!(filled.words.contains("Review {audience}"));
}

#[test]
fn evaluate_needs_and_next_command_reflect_environment() {
    let needs = TemplateNeeds {
        packs: vec!["research-reading".to_string()],
        plugins: vec!["imap".to_string()],
        code_folder: true,
        factory: true,
        tool_model: true,
    };

    let empty_env = FakeEnv::default();
    let unmet = evaluate_needs(&needs, &empty_env);
    assert_eq!(unmet.len(), 5);
    assert!(unmet.iter().all(|n| !n.met));
    assert!(unmet
        .iter()
        .any(|n| n.kind == NeedKind::Pack && n.fix_command == "eva packs setup research-reading"));
    assert!(unmet
        .iter()
        .any(|n| n.kind == NeedKind::Plugin && n.fix_command == "eva plugins add imap <name>"));

    let mut ready_env = FakeEnv::default();
    ready_env.packs.insert("research-reading".to_string());
    ready_env.plugins.insert("imap".to_string());
    ready_env.code_folder = true;
    ready_env.factories.push("demo-app".to_string());
    ready_env.tool_model = true;

    let met = evaluate_needs(&needs, &ready_env);
    assert!(met.iter().all(|n| n.met));

    // Listings report ready vs not ready.
    let (listings_empty, _) =
        list_template_entries(None, &empty_env, Some(TemplateKind::Factory), None);
    assert!(listings_empty.iter().all(|l| !l.ready));

    let (listings_ready, _) =
        list_template_entries(None, &ready_env, Some(TemplateKind::Factory), None);
    assert!(listings_ready.iter().all(|l| l.ready));

    // Factory next_command uses the first saved factory name when available, or NAME when absent.
    let factory_tpl = get_template(None, "fix-failing-test")
        .expect("fix-failing-test")
        .template;
    let mut vals = BTreeMap::new();
    vals.insert("test_name".to_string(), "parser_handles_empty".to_string());
    let filled = fill_template(&factory_tpl, &vals).expect("fill factory template");

    assert!(next_command(&filled, &empty_env).starts_with("eva factory run NAME \""));
    assert!(next_command(&filled, &ready_env).starts_with("eva factory run demo-app \""));
}

#[test]
fn release_templates_keep_their_stop_points_and_never_send_by_themselves() {
    let promote = get_template(None, "promote-release").unwrap().template;
    assert!(promote.needs.code_folder && promote.needs.tool_model);
    let missing = fill_template(&promote, &BTreeMap::new()).unwrap_err();
    assert_eq!(missing, TemplateError::MissingBlanks(vec!["candidate".into(), "checks".into()]));
    let answers = BTreeMap::from([
        ("candidate".to_string(), "1a2b3c4".to_string()),
        ("checks".to_string(), "unit and smoke".to_string()),
    ]);
    let words = fill_template(&promote, &answers).unwrap().words;
    // Without a recorded approval the prompt must say so and stop before the promotion.
    assert!(words.contains("Approval on record: none"));
    let stop = words.find("STOP. Wait for The project owner to say go").expect("owner stop");
    let act = words.find("After the go, do only the approved step").expect("promotion step");
    assert!(stop < act);
    for step in [
        "Choose the rule", "Wait for the staging build", "without rebuilding", "Rollback target",
        "Held items", "read the version or revision it reports", "cannot enforce the approval",
    ] {
        assert!(words.contains(step), "{step}");
    }

    for (id, kind, guard) in [
        ("tester-guide", TemplateKind::Work, "Read only"),
        ("ticket-triage", TemplateKind::Work, "Draft, not sent"),
        ("release-notes-audiences", TemplateKind::Chat, "Do not use tools, post or send anything"),
        ("alert-triage", TemplateKind::Chat, "do not use tools"),
        ("release-walkthrough", TemplateKind::Chat, "Do not use tools, record or publish"),
    ] {
        let template = get_template(None, id).unwrap().template;
        assert_eq!(template.kind, kind, "{id}");
        assert!(template.words.contains(guard), "{id}");
        assert_eq!(template.needs.is_empty(), kind == TemplateKind::Chat, "{id}");
    }
}
