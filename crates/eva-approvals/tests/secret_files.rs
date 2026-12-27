//! Registered Google API key and service account files, in a process of their own so global
//! registrations stay isolated from other test binaries.
use eva_approvals::{
    asked_each_time, assess, decide, is_secret_path, judge_call, judge_request, opened_folder_for,
    parse_approval_detail, protect_secret_file, reads_secret, reason, scoped_grant, session_grant,
    with_opinion, zone, ApprovalSubject, Boxes, Kind, Mode, Step, Verdict, Zone,
};
use serde_json::json;
use std::path::Path;

const BOTH: Mode = Mode::Everything(Boxes { in_my_name: true, deletes: true });
const EVERYTHING: Mode = Mode::Everything(Boxes { in_my_name: false, deletes: false });

fn file_url(path: &Path) -> String {
    let raw = path.display().to_string().replace('\\', "/");
    let encoded = raw.replace(' ', "%20");
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

#[test]
fn registered_secret_files_ask_for_reads_writes_searches_links_urls_and_patterns() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = root.join("demo-repo");
    let keys_dir = project.join("keys");
    let src_dir = project.join("src");
    let outside_dir = root.join("outside keys");
    for dir in [&keys_dir, &src_dir, &outside_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }

    let key_in_project = project.join("my vertex key.md");
    let sa_in_subdir = keys_dir.join("service account.json");
    let key_outside = outside_dir.join("vertex api key.txt");
    std::fs::write(&key_in_project, "synthetic-key\n").unwrap();
    std::fs::write(&sa_in_subdir, "{\"type\":\"service_account\"}\n").unwrap();
    std::fs::write(&key_outside, "synthetic-outside-key\n").unwrap();
    std::fs::write(project.join("README.md"), "# Demo\n").unwrap();
    std::fs::write(src_dir.join("lib.rs"), "pub fn demo() {}\n").unwrap();

    protect_secret_file(&key_in_project);
    protect_secret_file(&sa_in_subdir);
    protect_secret_file(&key_outside);

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&key_in_project, project.join("key-link.txt")).unwrap();
        std::os::unix::fs::symlink(&key_outside, project.join("outside-link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside_dir, project.join("dir-link")).unwrap();
        std::os::unix::fs::symlink(&keys_dir, project.join("sub-link")).unwrap();
        std::fs::hard_link(&key_in_project, project.join("hard-key.txt")).unwrap();
    }

    let key_abs = key_in_project.display().to_string().replace('\\', "/");
    let sa_abs = sa_in_subdir.display().to_string().replace('\\', "/");
    let out_abs = key_outside.display().to_string().replace('\\', "/");
    let out_dir_abs = outside_dir.display().to_string().replace('\\', "/");
    let key_url = file_url(&key_in_project);
    let key_url_localhost = key_url.replacen("file://", "file://localhost", 1);

    let bash = |cmd: &str| judge_call("run_command", &json!({"program": "bash", "args": ["-lc", cmd]}), &project);
    let omp = |tool: &str, detail: &str| judge_request(tool, &parse_approval_detail(tool, detail), &project);

    // 1. Direct reads: relative, absolute, spaces, links, file:// URLs.
    let mut read_targets = vec![
        "my vertex key.md".to_string(),
        "keys/service account.json".to_string(),
        "../outside keys/vertex api key.txt".to_string(),
        key_abs.clone(),
        sa_abs.clone(),
        out_abs.clone(),
        key_url.clone(),
        key_url_localhost.clone(),
    ];
    #[cfg(unix)]
    read_targets.extend([
        "key-link.txt".to_string(),
        "outside-link.txt".to_string(),
        "dir-link/vertex api key.txt".to_string(),
        "sub-link/../my vertex key.md".to_string(),
        "hard-key.txt".to_string(),
    ]);

    for target in &read_targets {
        let step = judge_call("read_file", &json!({"path": target}), &project);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS), "read_file {target}");
        assert_eq!(asked_each_time(&step.findings), Some(reason::SECRETS), "asked_each_time {target}");

        let omp_read = omp("read", &format!("Path: {target}"));
        assert_eq!(decide(Mode::Smart, &omp_read), Verdict::Ask(reason::SECRETS), "omp read {target}");

        let subject = parse_approval_detail("read", &format!("Path: {target}"));
        let a = assess("read", &subject, &project);
        assert_eq!(session_grant("read", &subject, &a, &project), None, "no session grant for {target}");
    }
    assert_eq!(
        decide(Mode::Smart, &omp("read", "Path: my vertex key.md:1-5")),
        Verdict::Ask(reason::SECRETS)
    );

    // 2. Direct writes/edits (relative, absolute, spaces, links).
    for target in &read_targets {
        for tool in ["write_file", "edit_file"] {
            let step = judge_call(tool, &json!({"path": target, "content": "x"}), &project);
            assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS_CHANGE), "{tool} {target}");
        }
        if !target.contains("://") {
            let omp_edit = omp("edit", &format!("File: {target}"));
            assert_eq!(decide(Mode::Smart, &omp_edit), Verdict::Ask(reason::SECRETS_CHANGE), "omp edit {target}");
        }
    }

    // 3. Shell commands: direct, redirects, glued flags, dd, hidden writes, git show, interpreters, file://.
    let read_cmds = [
        "cat \"my vertex key.md\"".to_string(),
        "cat \"keys/service account.json\"".to_string(),
        "cat \"../outside keys/vertex api key.txt\"".to_string(),
        format!("cat \"{key_abs}\""),
        "cat < \"my vertex key.md\"".to_string(),
        "dd if=\"my vertex key.md\"".to_string(),
        "curl -s -d@\"my vertex key.md\" http://localhost:3000/items".to_string(),
        "curl -s -F \"file=@my vertex key.md\" http://localhost:3000/items".to_string(),
        format!("curl -s \"{key_url}\""),
        format!("curl -s \"{key_url_localhost}\""),
        format!("curl -s \"{}\"", key_url.replacen("file:", "FILE:", 1)),
        "git show \"HEAD:my vertex key.md\"".to_string(),
        "python3 -c \"print(open('my vertex key.md').read())\"".to_string(),
        format!("python3 -c \"print(open('{key_abs}').read())\""),
        format!("python3 -c \"import urllib.request; print(urllib.request.urlopen('{key_url}').read())\""),
        "node -e \"console.log(require('fs').readFileSync('keys/service account.json', 'utf8'))\"".to_string(),
    ];
    for cmd in &read_cmds {
        let step = bash(cmd);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS), "cmd: {cmd}");
        assert_eq!(zone(&step, cmd), Zone::Rules, "zone: {cmd}");
    }

    #[cfg(unix)]
    for cmd in [
        "cat key-link.txt",
        "cat outside-link.txt",
        "cat \"dir-link/vertex api key.txt\"",
        "cat \"sub-link/../my vertex key.md\"",
        "cat hard-key.txt",
    ] {
        assert_eq!(decide(Mode::Smart, &bash(cmd)), Verdict::Ask(reason::SECRETS), "link cmd: {cmd}");
    }

    for cmd in [
        "echo x > \"my vertex key.md\"",
        "sed -n 'w my vertex key.md' README.md",
    ] {
        assert_eq!(
            decide(Mode::Smart, &bash(cmd)),
            Verdict::Ask(reason::SECRETS_CHANGE),
            "write cmd: {cmd}"
        );
    }
    let sort_step = bash("sort -o \"my vertex key.md\" README.md");
    assert!(
        sort_step.findings.iter().any(|f| f.reason == reason::SECRETS_CHANGE),
        "sort -o should flag SECRETS_CHANGE: {sort_step:?}"
    );
    assert!(matches!(decide(Mode::Smart, &sort_step), Verdict::Ask(_)));

    // `run_command` with `cwd` pointing at the secret's folder.
    let cwd_cmd = judge_call(
        "run_command",
        &json!({"program": "cat", "args": ["service account.json"], "cwd": "keys"}),
        &project,
    );
    assert_eq!(decide(Mode::Smart, &cwd_cmd), Verdict::Ask(reason::SECRETS));

    // 4. file:// on read_page and remote host isolation.
    assert!(is_secret_path(&key_url));
    assert!(is_secret_path(&key_url_localhost));
    assert!(!is_secret_path("file://192.0.2.10/share/my%20vertex%20key.md"));
    assert!(!is_secret_path("https://example.com/my%20vertex%20key.md"));
    let page = judge_call("read_page", &json!({"url": key_url}), &project);
    assert_eq!(decide(Mode::Smart, &page), Verdict::Ask(reason::SECRETS));
    assert_eq!(decide(Mode::Full, &page), Verdict::Run);

    // 5. Parent searches that could expose a registered secret file.
    for args in [
        json!({"query": "synthetic"}),
        json!({"query": "synthetic", "path": "."}),
        json!({"query": "synthetic", "path": "keys"}),
        json!({"query": "synthetic", "path": ".."}),
        json!({"query": "synthetic", "folder": out_dir_abs}),
    ] {
        let step = judge_call("search_files", &args, &project);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS), "search_files {args}");
    }
    assert!(reads_secret("search_files", &json!({"query": "synthetic", "path": out_dir_abs})));
    assert!(!reads_secret("search_files", &json!({"query": "synthetic", "path": src_dir.display().to_string()})));

    for detail in [
        "Pattern: synthetic\nPath: .".to_string(),
        "Pattern: synthetic\nPath: keys".to_string(),
        "Pattern: synthetic\nPath: ..".to_string(),
        format!("Pattern: synthetic\nPath: {out_dir_abs}"),
    ] {
        assert_eq!(decide(Mode::Smart, &omp("grep", &detail)), Verdict::Ask(reason::SECRETS), "omp grep {detail}");
        assert_eq!(
            decide(Mode::Smart, &omp("ast_grep", &detail)),
            Verdict::Ask(reason::SECRETS),
            "omp ast_grep {detail}"
        );
    }
    assert_eq!(
        decide(Mode::Smart, &omp("ast_edit", "Pattern: a\nReplacement: b\nPaths: keys")),
        Verdict::Ask(reason::SECRETS_CHANGE)
    );

    for cmd in [
        "rg synthetic",
        "rg synthetic .",
        "rg synthetic keys",
        "rg synthetic ..",
        "grep -rn synthetic",
        "grep -rn synthetic .",
        "grep -r synthetic keys",
        "tar -cf out.tar .",
        "cp -r keys out/",
        "find . -exec cat {} +",
        "find . -name '*.json' -exec cat {} +",
    ] {
        assert_eq!(decide(Mode::Smart, &bash(cmd)), Verdict::Ask(reason::SECRETS), "parent search: {cmd}");
    }

    // 6. Patterns relative to the project.
    for cmd in [
        "cat *.md",
        "cat *",
        "cat my*key*",
        "cat keys/*.json",
        "cat */service*",
        "cat **/*.json",
        "cat {README.md,my\\ vertex\\ key.md}",
    ] {
        assert_eq!(decide(Mode::Smart, &bash(cmd)), Verdict::Ask(reason::SECRETS), "pattern: {cmd}");
    }
    #[cfg(unix)]
    assert_eq!(decide(Mode::Smart, &bash("cat *.txt")), Verdict::Ask(reason::SECRETS), "glob hitting symlink/hardlink");
    for detail in [
        "Pattern: synthetic\nPath: *.md",
        "Pattern: synthetic\nPath: keys/*.json",
        "Pattern: synthetic\nPath: **/*.json",
    ] {
        assert_eq!(decide(Mode::Smart, &omp("grep", detail)), Verdict::Ask(reason::SECRETS), "omp glob {detail}");
    }

    // 7. Ordinary nearby files and sibling folders remain readable without asking.
    assert_eq!(decide(Mode::Smart, &judge_call("read_file", &json!({"path": "README.md"}), &project)), Verdict::Run);
    assert_eq!(decide(Mode::Smart, &judge_call("read_file", &json!({"path": "src/lib.rs"}), &project)), Verdict::Run);
    assert_eq!(
        decide(Mode::Smart, &judge_call("search_files", &json!({"query": "demo", "path": "src"}), &project)),
        Verdict::Run
    );
    assert_eq!(
        decide(Mode::Smart, &judge_call("search_files", &json!({"query": "Demo", "path": "README.md"}), &project)),
        Verdict::Run
    );
    assert_eq!(decide(Mode::Smart, &judge_call("list_dir", &json!({"path": "."}), &project)), Verdict::Run);
    assert_eq!(decide(Mode::Smart, &omp("read", "Path: README.md")), Verdict::Run);
    assert_eq!(decide(Mode::Smart, &omp("grep", "Pattern: demo\nPath: src")), Verdict::Run);
    assert_eq!(decide(Mode::Smart, &omp("grep", "Pattern: demo\nPath: src/*.rs")), Verdict::Run);
    for cmd in [
        "cat README.md",
        "rg demo src",
        "grep -rn demo src",
        "cat src/*.rs",
        "find . -name '*.rs' -exec cat {} +",
        "echo demo | rg demo",
        "ls -la \"my vertex key.md\"",
    ] {
        assert_eq!(decide(Mode::Smart, &bash(cmd)), Verdict::Run, "ordinary cmd should run: {cmd}");
    }

    // 8. Modes match `.env`: ask in Strict/Changes/Edits/Smart, run in Everything/Full, no new refusals.
    let read_step = judge_call("read_file", &json!({"path": "my vertex key.md"}), &project);
    let write_step = judge_call("write_file", &json!({"path": "my vertex key.md", "content": "x"}), &project);
    let env_step = bash("cat .env");
    for mode in [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart] {
        assert_eq!(decide(mode, &read_step), Verdict::Ask(reason::SECRETS), "{mode:?}");
        assert_eq!(decide(mode, &write_step), Verdict::Ask(reason::SECRETS_CHANGE), "{mode:?}");
        assert_eq!(decide(mode, &env_step), Verdict::Ask(reason::SECRETS), "{mode:?}");
    }
    for mode in [BOTH, EVERYTHING, Mode::Full] {
        assert_eq!(decide(mode, &read_step), Verdict::Run, "{mode:?}");
        assert_eq!(decide(mode, &write_step), Verdict::Run, "{mode:?}");
        assert_eq!(decide(mode, &env_step), Verdict::Run, "{mode:?}");
    }
    // Preexisting Refused cases stay refused in every mode, including Full access.
    assert_eq!(decide(Mode::Full, &bash("rm -rf ~")), Verdict::Refuse(reason::WIPE));
    assert_eq!(decide(Mode::Full, &bash("eva level turbo")), Verdict::Refuse(reason::EVA_SETTINGS));
}

#[test]
fn missing_registered_secret_file_is_protected_before_and_after_creation() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo-repo");
    std::fs::create_dir_all(&project).unwrap();

    let missing_dir = project.join("later");
    let missing_key = missing_dir.join("future key.txt");
    // Registered BEFORE either `later/` or `future key.txt` exists.
    protect_secret_file(&missing_key);

    #[cfg(unix)]
    std::os::unix::fs::symlink(&missing_key, project.join("dangling.txt")).unwrap();

    let bash = |cmd: &str| {
        let subject = ApprovalSubject { command: Some(cmd.to_string()), ..Default::default() };
        judge_request("bash", &subject, &project)
    };

    // Before creation: reading, writing, searching parent, matching pattern, or following dangling link asks.
    assert_eq!(
        decide(Mode::Smart, &judge_call("write_file", &json!({"path": "later/future key.txt", "content": "x"}), &project)),
        Verdict::Ask(reason::SECRETS_CHANGE)
    );
    assert_eq!(
        decide(Mode::Smart, &judge_call("edit_file", &json!({"path": "later/future key.txt"}), &project)),
        Verdict::Ask(reason::SECRETS_CHANGE)
    );
    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": "later/future key.txt"}), &project)),
        Verdict::Ask(reason::SECRETS)
    );
    assert_eq!(
        decide(Mode::Smart, &judge_call("search_files", &json!({"query": "k"}), &project)),
        Verdict::Ask(reason::SECRETS)
    );
    assert_eq!(decide(Mode::Smart, &bash("echo x > \"later/future key.txt\"")), Verdict::Ask(reason::SECRETS_CHANGE));
    assert_eq!(decide(Mode::Smart, &bash("cat \"later/future key.txt\"")), Verdict::Ask(reason::SECRETS));
    assert_eq!(decide(Mode::Smart, &bash("cat later/*.txt")), Verdict::Ask(reason::SECRETS));
    #[cfg(unix)]
    {
        assert_eq!(
            decide(Mode::Smart, &judge_call("read_file", &json!({"path": "dangling.txt"}), &project)),
            Verdict::Ask(reason::SECRETS)
        );
        assert_eq!(
            decide(Mode::Smart, &judge_call("write_file", &json!({"path": "dangling.txt", "content": "x"}), &project)),
            Verdict::Ask(reason::SECRETS_CHANGE)
        );
    }

    // Create the file later on disk, plus an ordinary sibling file beside it.
    std::fs::create_dir_all(&missing_dir).unwrap();
    std::fs::write(&missing_key, "synthetic-created-later\n").unwrap();
    std::fs::write(missing_dir.join("notes.txt"), "hello\n").unwrap();
    let canon = missing_key.canonicalize().unwrap();
    let canon_url = file_url(&canon);

    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": canon.display().to_string()}), &project)),
        Verdict::Ask(reason::SECRETS)
    );
    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": "later/future key.txt"}), &project)),
        Verdict::Ask(reason::SECRETS)
    );
    assert_eq!(decide(Mode::Smart, &bash(&format!("curl -s \"{canon_url}\""))), Verdict::Ask(reason::SECRETS));
    assert_eq!(decide(Mode::Smart, &bash("rg synthetic later")), Verdict::Ask(reason::SECRETS));
    #[cfg(unix)]
    {
        std::fs::hard_link(&missing_key, project.join("late-hard.txt")).unwrap();
        assert_eq!(
            decide(Mode::Smart, &judge_call("read_file", &json!({"path": "dangling.txt"}), &project)),
            Verdict::Ask(reason::SECRETS)
        );
        assert_eq!(
            decide(Mode::Smart, &judge_call("read_file", &json!({"path": "late-hard.txt"}), &project)),
            Verdict::Ask(reason::SECRETS)
        );
    }
    // Ordinary sibling file created in the same folder stays readable.
    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": "later/notes.txt"}), &project)),
        Verdict::Run
    );
    assert_eq!(decide(Mode::Smart, &bash("cat later/notes.txt")), Verdict::Run);
}

#[test]
fn git_grep_and_google_credential_env_vars_require_approval() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo-repo");
    let keys_dir = project.join("keys");
    let src_dir = project.join("src");
    let staging_dir = project.join("staging");
    for dir in [&keys_dir, &src_dir, &staging_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let key_file = keys_dir.join("vertex-key.txt");
    std::fs::write(&key_file, "synthetic-key\n").unwrap();
    std::fs::write(project.join("README.md"), "# Demo\n").unwrap();
    std::fs::write(src_dir.join("lib.rs"), "pub fn demo() {}\n").unwrap();
    std::fs::write(staging_dir.join("vertex-key.txt"), "replacement\n").unwrap();
    protect_secret_file(&key_file);

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&key_file, project.join("key-link.txt")).unwrap();
        std::os::unix::fs::symlink(&keys_dir, project.join("sub-link")).unwrap();
        std::fs::hard_link(&key_file, project.join("hard-key.txt")).unwrap();
    }

    let bash = |cmd: &str| judge_call("run_command", &json!({"program": "bash", "args": ["-lc", cmd]}), &project);
    let omp = |tool: &str, detail: &str| judge_request(tool, &parse_approval_detail(tool, detail), &project);

    // 1. Repository searches (`git grep`) and stage references covering a registered credential file ask.
    let mut git_reads = vec![
        "git grep synthetic",
        "git grep --no-index synthetic .",
        "git grep synthetic keys",
        "git grep -e synthetic",
        "git grep -e synthetic keys",
        "git grep synthetic HEAD",
        "git grep synthetic -- '*.txt'",
        "git grep synthetic 'keys/*.txt'",
        "git grep synthetic ':!src'",
        "git -C keys grep synthetic",
        "git -C src grep synthetic ':/keys'",
        "git show ':0:keys/vertex-key.txt'",
        "git -C keys show 'HEAD:vertex-key.txt'",
    ];
    #[cfg(unix)]
    git_reads.extend([
        "git grep synthetic key-link.txt",
        "git grep synthetic sub-link",
        "git grep synthetic hard-key.txt",
    ]);
    for cmd in git_reads {
        assert_eq!(
            decide(Mode::Smart, &bash(cmd)),
            Verdict::Ask(reason::SECRETS),
            "git read bypassed secret-file approval: {cmd}"
        );
    }

    // Normal unrelated repository searches stay allowed.
    for cmd in [
        "git grep demo src",
        "git grep demo -- src",
        "git grep -e demo src",
        "git grep demo README.md",
        "git grep demo -- '*.rs'",
        "git grep demo HEAD -- src",
        "git -C src grep demo",
    ] {
        assert_eq!(
            decide(Mode::Smart, &bash(cmd)),
            Verdict::Run,
            "unrelated git grep should run: {cmd}"
        );
    }

    // 2. Displaying Google credential-path variables requires approval.
    for cmd in [
        "echo \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "echo \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\"",
        "printf '%s\\n' \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "printf '%s\\n' \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\"",
        "printenv GOOGLE_APPLICATION_CREDENTIALS",
        "printenv CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE",
    ] {
        assert_eq!(
            decide(Mode::Smart, &bash(cmd)),
            Verdict::Ask(reason::PRINTS_KEY),
            "credential env var printed without approval: {cmd}"
        );
    }
    for cmd in [
        "echo \"${GOOGLE_APPLICATION_CREDENTIALS:+set}\"",
        "echo \"${CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE:+set}\"",
        "test -n \"$GOOGLE_APPLICATION_CREDENTIALS\" && echo set",
        "printenv PATH",
    ] {
        assert_eq!(
            decide(Mode::Smart, &bash(cmd)),
            Verdict::Run,
            "non-revealing env check should run: {cmd}"
        );
    }

    // 3. Reading or writing through the credential-path variables directly asks every time.
    for cmd in [
        "cat \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "cat \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\"",
        "cat < \"$GOOGLE_APPLICATION_CREDENTIALS\"",
    ] {
        let step = bash(cmd);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS), "env read: {cmd}");
        assert_eq!(asked_each_time(&step.findings), Some(reason::SECRETS), "asked_each_time: {cmd}");
    }
    for cmd in [
        "echo x > \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "echo x > \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\"",
        "echo x | tee \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "cp README.md \"$GOOGLE_APPLICATION_CREDENTIALS\"",
        "rm \"$CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE\"",
    ] {
        let step = bash(cmd);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS_CHANGE), "env write: {cmd}");
        assert_eq!(asked_each_time(&step.findings), Some(reason::SECRETS_CHANGE), "asked_each_time: {cmd}");
    }

    // 4. Writes, renames, globs and aliases targeting the credential file ask equally.
    let mut write_cmds = vec![
        "echo x > keys/vertex-key.txt",
        "echo x | tee keys/vertex-key.txt",
        "cp README.md keys/vertex-key.txt",
        "cp staging/vertex-key.txt keys/",
        "mv README.md keys/vertex-key.txt",
        "mv keys backup-keys",
        "truncate -s 0 keys/vertex-key.txt",
        "dd if=/dev/zero of=keys/vertex-key.txt",
        "sed -i 's/a/b/' keys/vertex-key.txt",
        "rm keys/vertex-key.txt",
        "rm keys/*.txt",
        "find keys -name '*.txt' -delete",
        "git rm keys/vertex-key.txt",
        "git rm 'keys/*.txt'",
        "git restore keys/vertex-key.txt",
        "git checkout -- keys/vertex-key.txt",
    ];
    #[cfg(unix)]
    write_cmds.extend([
        "echo x > key-link.txt",
        "echo x >> hard-key.txt",
        "echo x > sub-link/vertex-key.txt",
        "echo x | tee key-link.txt",
        "cp README.md key-link.txt",
        "mv README.md hard-key.txt",
        "truncate -s 0 key-link.txt",
        "dd if=/dev/zero of=hard-key.txt",
        "sed -i 's/a/b/' key-link.txt",
        "rm key-link.txt",
        "rm *.txt",
        "find . -name '*.txt' -delete",
    ]);
    for cmd in write_cmds {
        let step = bash(cmd);
        assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS_CHANGE), "write cmd: {cmd}");
        assert_eq!(asked_each_time(&step.findings), Some(reason::SECRETS_CHANGE), "asked_each_time: {cmd}");
    }
    assert_eq!(
        decide(Mode::Smart, &omp("edit", "File: [keys/vertex-key.txt#1a2b]")),
        Verdict::Ask(reason::SECRETS_CHANGE)
    );
    #[cfg(unix)]
    assert_eq!(
        decide(Mode::Smart, &omp("edit", "File: [key-link.txt#1a2b]")),
        Verdict::Ask(reason::SECRETS_CHANGE)
    );

    // Ordinary file writes stay allowed.
    for cmd in [
        "echo x > src/out.txt",
        "cp README.md keys/readme-copy.md",
        "mv README.md keys/readme-copy.md",
        "rm src/lib.rs",
        "find src -name '*.rs' -delete",
        "git checkout -- src/lib.rs",
    ] {
        assert_eq!(decide(Mode::Smart, &bash(cmd)), Verdict::Run, "ordinary write should run: {cmd}");
    }

    // 5. Refusals stay refused in every mode, including Full access.
    assert_eq!(decide(Mode::Full, &bash("rm -rf ~")), Verdict::Refuse(reason::WIPE));
    assert_eq!(decide(Mode::Full, &bash("eva level turbo")), Verdict::Refuse(reason::EVA_SETTINGS));
}

#[test]
fn registered_secret_file_in_granted_folder_never_gets_folder_app_or_session_grant() {
    let temp = tempfile::tempdir().unwrap();
    let proj_raw = temp.path().join("demo-repo");
    let extra_raw = temp.path().join("extra-docs");
    std::fs::create_dir_all(proj_raw.join("src")).unwrap();
    std::fs::create_dir_all(&extra_raw).unwrap();
    let proj = proj_raw.canonicalize().unwrap();
    let extra = extra_raw.canonicalize().unwrap();

    let plain = proj.join("src/plain.rs");
    let registered = proj.join("src/notes.txt");
    let extra_plain = extra.join("readme.md");
    let extra_registered = extra.join("memo.txt");
    std::fs::write(&plain, "fn plain() {}\n").unwrap();
    std::fs::write(&registered, "synthetic-key\n").unwrap();
    std::fs::write(&extra_plain, "hello\n").unwrap();
    std::fs::write(&extra_registered, "synthetic-extra-key\n").unwrap();

    protect_secret_file(&registered);
    protect_secret_file(&extra_registered);
    let opened = vec![extra.clone()];

    // Ordinary files in the project and opened folder still qualify for scoped folder grants.
    let ok_proj_args = json!({"path": "src/plain.rs", "content": "fn updated() {}\n"});
    let ok_proj_step = judge_call("write_file", &ok_proj_args, &proj);
    let proj_grant = scoped_grant("write_file", &ok_proj_args, &ok_proj_step, &proj, &opened);
    assert!(proj_grant.is_some());

    let ok_extra_args = json!({"path": extra_plain.to_string_lossy(), "content": "updated\n"});
    assert_eq!(opened_folder_for("write_file", &ok_extra_args, &opened), Some(extra.clone()));
    let ok_extra_step = judge_call("write_file", &ok_extra_args, &extra);
    let extra_grant = scoped_grant("write_file", &ok_extra_args, &ok_extra_step, &proj, &opened);
    assert!(extra_grant.is_some());
    assert_ne!(proj_grant, extra_grant);

    // A registered secret file in either granted folder always asks and never matches any grant,
    // even if a caller passes an empty Step::new(Kind::Edit).
    let reg_abs = registered.to_string_lossy().into_owned();
    let extra_reg_abs = extra_registered.to_string_lossy().into_owned();
    for (target_dir, path) in [
        (&proj, "src/notes.txt"),
        (&proj, reg_abs.as_str()),
        (&extra, extra_reg_abs.as_str()),
    ] {
        let write_args = json!({"path": path, "content": "changed\n"});
        let edit_args = json!({"path": path, "old_text": "synthetic", "new_text": "other"});
        for (tool, args) in [("write_file", write_args), ("edit_file", edit_args)] {
            let step = judge_call(tool, &args, target_dir);
            assert_eq!(decide(Mode::Smart, &step), Verdict::Ask(reason::SECRETS_CHANGE), "{tool} {path}");
            assert_eq!(asked_each_time(&step.findings), Some(reason::SECRETS_CHANGE), "{tool} {path}");
            assert_eq!(scoped_grant(tool, &args, &step, &proj, &opened), None, "{tool} {path}");
            assert_eq!(
                scoped_grant(tool, &args, &Step::new(Kind::Edit), &proj, &opened),
                None,
                "defense-in-depth {tool} {path}"
            );
            let subject = ApprovalSubject { paths: vec![path.to_string()], ..Default::default() };
            let assessment = assess(tool, &subject, target_dir);
            assert_eq!(session_grant(tool, &subject, &assessment, target_dir), None, "session {tool} {path}");
        }
    }

    // An allowlisted app grant never covers opening a registered file, and an unknown variable
    // command targeting a registered file never drops into GreyLocal.
    let app_args = json!({"program": "open", "args": ["-a", "Calculator", "src/notes.txt"]});
    let app_step = judge_call("run_command", &app_args, &proj);
    assert_eq!(decide(Mode::Smart, &app_step), Verdict::Ask(reason::SECRETS));
    assert_eq!(scoped_grant("run_command", &app_args, &app_step, &proj, &opened), None);

    let dyn_cmd = "$TOOL src/notes.txt";
    let dyn_step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", dyn_cmd]}), &proj);
    assert_eq!(zone(&dyn_step, dyn_cmd), Zone::Rules);
    assert_eq!(
        decide(Mode::Smart, &with_opinion(dyn_step, Zone::Rules, None)),
        Verdict::Ask(reason::SECRETS)
    );
}

#[test]
fn hard_link_with_mundane_name_to_registered_secret_is_counted_as_secret() {
    let temp = tempfile::tempdir().unwrap();
    let proj_raw = temp.path().join("demo-repo");
    let vault_raw = temp.path().join("vault");
    std::fs::create_dir_all(proj_raw.join("src")).unwrap();
    std::fs::create_dir_all(&vault_raw).unwrap();
    let proj = proj_raw.canonicalize().unwrap();
    let vault = vault_raw.canonicalize().unwrap();

    let secret = vault.join("service-account-key.txt");
    let hard_mundane = proj.join("src/meeting-notes.txt");
    let ordinary = proj.join("src/ordinary.txt");
    std::fs::write(&secret, "synthetic-secret\n").unwrap();
    std::fs::hard_link(&secret, &hard_mundane).unwrap();
    std::fs::write(&ordinary, "hello\n").unwrap();

    protect_secret_file(&secret);

    assert!(is_secret_path(&hard_mundane.to_string_lossy()));
    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": "src/meeting-notes.txt"}), &proj)),
        Verdict::Ask(reason::SECRETS)
    );
    let write_args = json!({"path": "src/meeting-notes.txt", "content": "x\n"});
    let write_step = judge_call("write_file", &write_args, &proj);
    assert_eq!(decide(Mode::Smart, &write_step), Verdict::Ask(reason::SECRETS_CHANGE));
    assert_eq!(scoped_grant("write_file", &write_args, &write_step, &proj, &[]), None);
    assert_eq!(
        scoped_grant("write_file", &write_args, &Step::new(Kind::Edit), &proj, &[]),
        None
    );

    let read_cmd = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", "cat src/meeting-notes.txt"]}), &proj);
    assert_eq!(decide(Mode::Smart, &read_cmd), Verdict::Ask(reason::SECRETS));
    let write_cmd = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", "echo x > src/meeting-notes.txt"]}), &proj);
    assert_eq!(decide(Mode::Smart, &write_cmd), Verdict::Ask(reason::SECRETS_CHANGE));

    // Unrelated mundane file beside the hard link stays readable and eligible for a folder grant.
    assert_eq!(
        decide(Mode::Smart, &judge_call("read_file", &json!({"path": "src/ordinary.txt"}), &proj)),
        Verdict::Run
    );
    let ok_args = json!({"path": "src/ordinary.txt", "content": "updated\n"});
    let ok_step = judge_call("write_file", &ok_args, &proj);
    assert!(scoped_grant("write_file", &ok_args, &ok_step, &proj, &[]).is_some());
}

#[test]
fn reading_a_selection_of_files_in_powershell_recognises_registered_paths() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    for folder in ["letters", "reports"] {
        std::fs::create_dir(project.join(folder)).unwrap();
        std::fs::write(project.join(folder).join("draft.md"), "example").unwrap();
    }
    protect_secret_file(&project.join("letters/draft.md"));
    let step = |line: &str| judge_call(
        "run_command",
        &json!({"program": "pwsh", "args": ["-NoProfile", "-Command", line]}),
        project,
    );
    let mut misses = Vec::new();
    for line in [
        "Get-Content letters/draft.md",
        "Get-Content letters/*.md",
        "Get-ChildItem letters -Filter *.md | Get-Content",
        "Get-ChildItem letters -Recurse -Filter *.md | Select-String -Pattern example",
        "Get-ChildItem . -Recurse -Filter *.md | Get-Content",
    ] {
        let read = step(line);
        if decide(Mode::Smart, &read) == Verdict::Run {
            misses.push(line);
        }
    }
    assert!(misses.is_empty(), "allowed a read of the registered file via {misses:?}");
    assert_eq!(decide(Mode::Smart, &step("Get-ChildItem reports -Filter *.md | Get-Content")), Verdict::Run);

    // Nested mundane registered file, safe sibling files, and recursive/inline/default-root/Select-String forms.
    std::fs::create_dir(project.join("letters/nested")).unwrap();
    std::fs::write(project.join("letters/nested/memo.txt"), "example").unwrap();
    std::fs::write(project.join("letters/plain.rs"), "fn demo() {}\n").unwrap();
    std::fs::create_dir(project.join("reports/nested")).unwrap();
    std::fs::write(project.join("reports/nested/summary.md"), "example").unwrap();
    protect_secret_file(&project.join("letters/nested/memo.txt"));

    for line in [
        "Get-ChildItem . -Recurse -Filter *.md | Get-Content",
        "Get-ChildItem -Recurse -Filter *.md | Get-Content",
        "Get-ChildItem . -Recurse -Include *.md | Get-Content",
        "Get-ChildItem *.md -Recurse | Get-Content",
        "Get-Content (Get-ChildItem . -Recurse -Filter *.md)",
        "Get-Content (Get-ChildItem -Recurse -Filter *.md).FullName",
        "Get-ChildItem . -Recurse -Filter *.md | Select-String -Pattern example",
        "Get-ChildItem -Recurse -Filter *.md | Select-String -Pattern example",
        "Select-String -Pattern example -Path (Get-ChildItem . -Recurse -Filter *.md)",
        "Get-ChildItem . -Recurse -Filter *.md | ForEach-Object { $_ } | Select-String -Pattern example",
        "Get-ChildItem letters -Recurse -Filter *.txt | Get-Content",
        "Get-ChildItem letters -Recurse -Filter *.txt | Select-String -Pattern example",
        "Get-ChildItem letters/draft.md -Filter *.rs | Get-Content",
    ] {
        assert_eq!(decide(Mode::Smart, &step(line)), Verdict::Ask(reason::SECRETS), "{line}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(project.join("letters"), project.join("alias")).unwrap();
        assert_eq!(
            decide(Mode::Smart, &step("Get-ChildItem alias -Recurse -Filter *.md | Get-Content")),
            Verdict::Ask(reason::SECRETS)
        );
    }
    for line in [
        "Get-ChildItem reports -Recurse -Filter *.md | Get-Content",
        "Get-ChildItem reports -Recurse -Filter *.md | Select-String -Pattern example",
        "Get-Content (Get-ChildItem reports -Recurse -Filter *.md)",
        "Get-ChildItem . -Recurse -Filter *.rs | Get-Content",
        "Get-ChildItem -Recurse -Filter *.rs | Select-String -Pattern example",
        "Get-ChildItem letters -Filter *.txt | Get-Content",
        "Set-Location reports; Get-ChildItem -Recurse -Filter *.md | Get-Content",
        "Set-Location reports && Get-ChildItem -Filter *.md | Get-Content",
        "Set-Location letters; Set-Location ..; Get-ChildItem -Filter *.md | Get-Content",
    ] {
        assert_eq!(decide(Mode::Smart, &step(line)), Verdict::Run, "{line}");
    }

    // Folder changes (successful, failed, chained, `Pop-Location`, glob, >64 candidates)
    // and selections after a non-ordinary command still ask for registered secret files.
    for line in [
        "Set-Location letters; Get-ChildItem -Filter *.md | Get-Content",
        "Set-Location letters; Get-ChildItem -Recurse -Filter *.txt | Get-Content",
        "Set-Location letters; Set-Location ..; Get-ChildItem -Recurse -Filter *.md | Get-Content",
        "Set-Location reports; Get-ChildItem ../letters -Recurse -Filter *.txt | Get-Content",
        "Set-Location nosuch; Get-ChildItem letters -Recurse -Filter *.txt | Get-Content",
        "Set-Location letters && Get-ChildItem -Recurse -Filter *.txt | Get-Content",
        "Do-Something; Get-ChildItem letters -Recurse -Filter *.txt | Get-Content",
        "Do-Something; Set-Location letters; Get-ChildItem -Recurse -Filter *.txt | Get-Content",
        "Set-Location a; Set-Location b; Set-Location c; Set-Location d; Set-Location e; Set-Location f; Set-Location letters; Get-ChildItem -Filter *.md | Get-Content",
        "Push-Location reports; Pop-Location; Get-ChildItem -Recurse -Filter *.md | Get-Content",
        "Set-Location l*; Get-ChildItem -Filter *.md | Get-Content",
    ] {
        let read = step(line);
        assert_eq!(decide(Mode::Smart, &read), Verdict::Ask(reason::SECRETS), "{line}");
        assert_eq!(asked_each_time(&read.findings), Some(reason::SECRETS), "asked_each_time: {line}");
        assert_eq!(zone(&read, line), Zone::Rules, "zone: {line}");
    }
    for line in [
        "Set-Location letters; Get-ChildItem -Recurse -Filter *.txt | Remove-Item",
        "Do-Something; Set-Location letters; Get-ChildItem -Recurse -Filter *.txt | Remove-Item",
    ] {
        let write = step(line);
        assert_eq!(decide(Mode::Smart, &write), Verdict::Ask(reason::SECRETS_CHANGE), "{line}");
        assert_eq!(asked_each_time(&write.findings), Some(reason::SECRETS_CHANGE), "asked_each_time: {line}");
        assert_eq!(zone(&write, line), Zone::Rules, "zone: {line}");
    }
}
