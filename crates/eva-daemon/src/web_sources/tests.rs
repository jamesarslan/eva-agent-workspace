use super::*;

fn seen(url: &str, title: &str, opened: bool) -> SeenPage {
    SeenPage { url: url.into(), asked: None, title: title.into(), opened }
}

#[test]
fn addresses_are_found_in_sentences_and_in_markdown() {
    let text = "See https://example.com/a, [the law](https://www.example.org/law_(2025)/) and (http://example.net/x?y=1). \
        [a](https://example.com/b)[c](https://example.com/c) **https://example.com/d** <https://example.com/e> https://example.com/a/ \
        http://127.0.0.1:3000/x http://localhost:8080 https:// httpd";
    assert_eq!(links(text), [
        "https://example.com/a", "https://www.example.org/law_(2025)/", "http://example.net/x?y=1", "https://example.com/b",
        "https://example.com/c", "https://example.com/d", "https://example.com/e",
    ]);
    for same in ["http://example.com/a/", "https://www.Example.com/a#part"] {
        assert_eq!(key(same), key("https://example.com/a"));
    }
    assert_ne!(key("https://example.com/a?page=2"), key("https://example.com/a"));
}

#[test]
fn the_list_names_opened_pages_first_and_marks_links_that_no_tool_showed() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::from_now(dir.path());
    let before = Pages::after(&[]);
    before.add(seen("https://example.com/old", "Old", true));
    let earlier = before.listed("", &folder).unwrap();
    assert_eq!(earlier["text"], "Sources: 1 page, 1 opened");

    let pages = Pages::after(&[earlier]);
    assert_eq!(pages.listed("https://example.com/new", &folder), None, "a turn without the web has no list");
    pages.add(seen("https://example.com/a", "A", false));
    pages.add(seen("https://example.com/b", "B", false));
    pages.add(SeenPage { asked: Some("https://example.com/b".into()), ..seen("https://example.com/b-2026", "B in full", true) });
    pages.add(seen("https://example.com/a#more", "A again", false));
    std::fs::create_dir(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/research.md"), "https://example.com/made-up and https://example.com/a").unwrap();
    std::fs::write(dir.path().join("make.py"), "'https://example.com/code'").unwrap();
    let list = pages.listed("[B](https://example.com/b-2026), https://example.com/old and https://example.com/made-up.", &folder).unwrap();
    assert_eq!(list["text"], "Sources: 2 pages, 1 opened, 1 link not opened by Eva");
    let titles: Vec<_> = list["pages"].as_array().unwrap().iter().map(|page| (page["title"].as_str().unwrap(), page["opened"] == true)).collect();
    assert_eq!(titles, [("B in full", true), ("A", false)]);
    assert_eq!(list["unseen"], json!(["https://example.com/made-up"]));
}

#[test]
fn a_long_list_still_names_every_page_that_was_opened() {
    let dir = tempfile::tempdir().unwrap();
    let pages = Pages::after(&[]);
    (0..70).for_each(|n| pages.add(seen(&format!("https://example.com/{n}"), "", false)));
    pages.add(seen("https://example.org/read-last", "", true));
    let list = pages.listed("", &Folder::from_now(dir.path())).unwrap();
    assert_eq!((&list["text"], list["rest"].as_array().unwrap().len()), (&json!("Sources: 71 pages, 1 opened"), 11));
    assert_eq!(list["pages"][0], json!({"url": "https://example.org/read-last", "opened": true}));
    let next = Pages::after(&[list]);
    next.add(seen("https://example.net/new", "", true));
    assert_eq!(next.listed("https://example.com/69", &Folder::from_now(dir.path())).unwrap()["unseen"], json!([]));
}

#[test]
fn every_address_that_led_to_an_opened_page_is_known_in_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::from_now(dir.path());
    let (old, now) = ("https://example.com/old-address", "https://example.com/new-address");
    let moved = || SeenPage { asked: Some(old.into()), ..seen(now, "Moved", true) };
    for found_first in [false, true] {
        let first = Pages::after(&[]);
        if found_first {
            first.add(seen(old, "", false));
        }
        first.add(moved());
        first.add(moved());
        let list = first.listed("", &folder).unwrap();
        assert_eq!(list["text"], "Sources: 1 page, 1 opened");
        let next = Pages::after(&[list]);
        next.add(seen("https://example.net/other", "", true));
        let list = next.listed(&format!("{old} and {now} and https://example.com/made-up"), &folder).unwrap();
        assert_eq!(list["unseen"], json!(["https://example.com/made-up"]));
    }
}

#[test]
fn the_model_is_reminded_only_when_a_text_with_sources_names_none() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write("idea.md", "Three claims.");
    let old = SystemTime::now() - Duration::from_secs(600);
    std::fs::File::options().write(true).open(dir.path().join("idea.md")).unwrap().set_modified(old).unwrap();
    let pages = Pages::after(&[]);
    let folder = || Some(Folder::from_now(dir.path()));
    assert!(pages.check(false, folder()).is_none(), "nobody asked for sources");
    let check = pages.check(true, folder()).unwrap();
    assert_eq!(check("It is so."), None, "the web was not used");

    pages.add(seen("https://example.com/a", "A", false));
    let asked = check("It is so.").unwrap();
    assert!(asked.warning == ADDING && asked.note.contains("Your answer"), "{}", asked.note);
    assert_eq!(check("It is so: https://example.com/a"), None);

    write("research.md", "It is so.");
    write("make.py", "print('no link')");
    let asked = check("Done, see https://example.com/a").unwrap();
    assert!(asked.note.contains("names no page: research.md."), "{}", asked.note);
    write("research.md", "It is so ([A](https://example.com/a)).");
    write("notes.txt", "No link here.");
    assert_eq!(check("Done."), None, "the sources stand in the main text");
}

#[test]
fn an_app_that_searches_names_pages_too() {
    struct App(bool);
    impl Tool for App {
        fn name(&self) -> &str { "use_plugin_tool" }
        fn description(&self) -> &str { "" }
        fn parameters_schema(&self) -> Value { json!({}) }
        fn kind(&self) -> ToolKind { ToolKind::Command }
        fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
            ToolOutput { is_error: self.0, ..ToolOutput::ok(r#"[{"url":"https://example.com/found","title":"Found"}]"#, "1 result") }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for (failed, count) in [(true, 0), (false, 1)] {
        let pages = Pages::after(&[]);
        pages.watch(vec![Box::new(App(failed))])[0].run(json!({}), &ToolContext::new(&workspace, &cancel));
        assert_eq!(pages.seen().pages.len(), count);
    }
}

#[test]
fn a_scheduled_brief_checks_current_results_before_publishing() {
    let pages = Pages::after(&[]);
    let reminder = pages.brief_reminder();
    let answer = "See https://example.com/news";
    assert!(reminder(answer).unwrap().note.contains("search_web"));
    assert!(pages.check_brief(answer).is_err());
    pages.observer()(seen("https://example.com/news", "News", false));
    assert!(pages.check_brief("See https://example.com/unseen").is_err());
    let mixed = "See https://example.com/news and https://example.com/unseen";
    assert!(reminder(mixed).is_some());
    assert!(pages.check_brief(mixed).is_err());
    assert!(reminder("A report without a link").is_some());
    assert!(reminder(answer).is_none());
    assert!(pages.check_brief(answer).is_ok());
}
