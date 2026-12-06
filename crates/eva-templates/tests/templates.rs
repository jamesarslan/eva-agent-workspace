use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use eva_templates::{
    bundled_templates, check_file, check_str, evaluate_needs, extract_placeholders, fill_template,
    get_template, list_template_entries, list_templates, load_templates_with_warnings,
    next_command, user_templates_dir, EnvironmentCheck, NeedKind, TemplateError, TemplateKind,
    TemplateLevel, TemplateNeeds, TemplateSource,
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

    assert!(chats.iter().all(|t| t.template.level == TemplateLevel::Chat));
    assert!(works.iter().all(|t| t.template.level == TemplateLevel::Work));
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
    assert!(loaded.iter().any(|item| {
        item.template.id == "explain-new" && item.source.overrides_built_in()
    }));
}

#[test]
fn check_reports_exact_line_of_first_mistake() {
    let home = TempDir::new("check");

    // Syntax error on line 4.
    let bad_syntax = "id = \"bad\"\ntitle = \"Bad\"\ndescription = \"One line\"\nkind = [unclosed\n";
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
