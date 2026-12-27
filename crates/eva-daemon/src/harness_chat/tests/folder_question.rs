//! Eva Native asks about the programs of a project's folder only in a chat that can run commands.
use super::*;

#[test]
fn eva_native_asks_about_a_folder_only_where_she_can_run_commands() {
    let f = project_fixture("folder-question");
    at_balanced(&f.db);
    std::fs::create_dir_all(f.project.join(".git/hooks")).unwrap();
    std::fs::write(f.project.join(".git/hooks/pre-commit"), "#!/bin/sh\nmake check\n").unwrap();
    let thread = chat_in_project(&f.db, "eva", &f.project);
    let project = crate::projects::project_for_turn(&f.db, &thread).unwrap().unwrap().id;
    // The cards about the folder, and the lines about Git, of one turn.
    let turn = |commands: bool, person: bool| {
        let (url, _) = spawn_scripted_openai(vec![sse_text("Done.")]);
        let cfg = make_test_cfg(&url, &f.ws, &f.dir.join("no-workbench"), &f.repo);
        let extras = HarnessTurnExtras {
            editing_project: commands.then(|| project.clone()),
            chat_mode: commands.then(|| "freeform".into()),
            questions: person.then(|| Arc::new(crate::questions_api::QuestionBroker::new())),
            ..Default::default()
        };
        let seen = std::cell::Cell::new((0, 0));
        let progress = |stage: &str, text: &str, id: Option<&str>| {
            let (cards, lines) = seen.get();
            if stage == "approval" {
                assert!(crate::folder_trust::leave_open(&f.db, id.unwrap()));
                seen.set((cards + 1, lines));
            } else if text.contains("does not run without a yes") {
                seen.set((cards, lines + 1));
            }
        };
        run_harness_turn_with_env_and_extras(
            &cfg, &f.db, &dot_with_cap("eva", "orchestrator"), "eva", &thread, &format!("t-{commands}-{person}"), "local-owner", "Go",
            &progress, &no_delta, &AtomicBool::new(false), None, &BinEnv::default(), extras,
        )
        .unwrap();
        seen.get()
    };
    assert_eq!([turn(false, true), turn(false, false)], [(0, 0); 2], "no command, no question");
    assert_eq!(turn(true, false), (0, 1), "nobody is there");
    assert_eq!(turn(true, true), (1, 0));
    assert_eq!(turn(true, true), (0, 0), "once in a chat");
    assert!(eva_trust::all(&f.db.data_dir()).is_empty());
    let _ = std::fs::remove_dir_all(&f.dir);
}
