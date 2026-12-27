use super::*;
use crate::host::{CommandOutput, SystemHost};
use crate::tests::FakeHost;
use serde_json::json;

const HOST: &str = "user@192.0.2.10";
const WAIT: Duration = Duration::from_secs(5);

fn sample() -> Overview {
    Overview {
        format: OVERVIEW_FORMAT.into(),
        version: "0.24.1".into(),
        web_address: Some("https://eva.example.com".into()),
        made_at: "2026-12-04T08:00:00Z".into(),
        agents: vec![AgentLine {
            id: "eva".into(),
            name: "Eva".into(),
            engine: "harness".into(),
            model: String::new(),
            last_used: None,
        }],
        routines: vec![RoutineLine {
            id: "5a0c".into(),
            name: "Morning brief".into(),
            schedule: "Daily at 08:00".into(),
            on: true,
            next_run: Some("2026-12-05T08:00:00+01:00".into()),
            last_result: Some(RunResult::Done),
        }],
        sessions: vec![SessionLine {
            id: "ws_0123abcdef".into(),
            agent: "Eva".into(),
            project: "demo-repo".into(),
            state: SessionState::NeedsYou,
            title: "Fix the login".into(),
        }],
        needs_you: Some(2),
        left_out: LeftOut::default(),
        can: vec!["look".into()],
        level: Some("balanced".into()),
        free_work: false,
        tools: vec!["OMP".into()],
        others: vec![OtherLine {
            id: "0123456789abcdef".into(),
            program: "Claude Code".into(),
            project: "demo-repo".into(),
            session: Some("review".into()),
            title: "Look at the tests".into(),
            last_wrote: Some("2026-12-04T07:58:00.000Z".into()),
            service: false,
            screen: true,
        }],
    }
}

/// What an Eva says that was made before `eva-overview-2`.
fn older() -> Value {
    let mut answer = json!(sample());
    let fields = answer.as_object_mut().unwrap();
    for new in ["can", "level", "free_work", "tools", "others"] {
        fields.remove(new);
    }
    answer["left_out"].as_object_mut().unwrap().remove("others");
    answer["format"] = json!("eva-overview-1");
    answer
}

fn answers(exit_code: i32, stdout: &str, stderr: &str) -> Machines<FakeHost> {
    let host = FakeHost::new();
    host.push_run(Ok(CommandOutput {
        exit_code,
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
    }));
    Machines::new("/eva-home", host)
}

#[test]
fn the_overview_is_read_after_shell_noise_and_only_fixed_words_reach_ssh() {
    let text = format!("Welcome to demo-box\n{}\n\n", json!(sample()));
    let machines = answers(0, &text, "");
    assert_eq!(machines.eva_overview(HOST, WAIT).unwrap(), sample());
    let sent = &machines.host.commands()[0];
    for option in ["BatchMode=yes", "StrictHostKeyChecking=yes", "ClearAllForwardings=yes", "-T", "-a", "-x"] {
        assert!(sent.argv.iter().any(|a| a == option), "{option}");
    }
    let tail = &sent.argv[sent.argv.len() - 3..];
    assert_eq!((tail[0].as_str(), tail[1].as_str()), ("--", HOST));
    assert!(tail[2].starts_with("sh -c 'PATH=") && tail[2].ends_with("exec eva overview --json'"));
    assert!(sent.stdin.is_none());
}

#[test]
fn a_request_travels_on_standard_input_and_never_in_the_command() {
    let machines = answers(0, "{\"ok\":true}", "");
    let request = json!({"do":"routine_run","id":"x'; touch /tmp/never; '"});
    assert_eq!(machines.eva_request(HOST, &request, WAIT).unwrap(), json!({"ok":true}));
    let sent = &machines.host.commands()[0];
    assert!(sent.argv.last().unwrap().ends_with("exec eva other-eva'"));
    assert!(!sent.argv.join(" ").contains("never"));
    assert_eq!(sent.stdin.as_deref(), Some(request.to_string().as_bytes()));
}

#[test]
fn each_failure_has_its_own_plain_result() {
    let cases = [
        (255, "", "ssh: connect to host 192.0.2.10 port 22: Connection refused", Problem::NotReachable),
        (255, "", "Host key verification failed.", Problem::HostKey),
        (255, "", "user@192.0.2.10: Permission denied (publickey).", Problem::NotSignedIn),
        (127, "", "sh: line 1: exec: eva: not found", Problem::NoEva),
        (1, "", "'eva' is not recognized as an internal or external command", Problem::NoEva),
        (2, "", "error: unrecognized subcommand 'overview'", Problem::TooOld),
        (1, "{\"problem\":\"not_running\"}", "", Problem::NotRunning),
        (1, "{\"problem\":\"too_old\"}", "", Problem::NotRestarted),
        (1, "{\"problem\":\"refused\"}", "", Problem::Refused),
        (1, "{\"problem\":\"started_by_an_agent\"}", "", Problem::Refused),
        (1, "{\"problem\":\"unanswered\"}", "", Problem::NotReachable),
        (1, "{\"problem\":\"delete everything\"}", "", Problem::Unreadable),
        (0, "{\"format\":\"eva-overview-3\",\"more\":1}", "", Problem::TooNew),
        (0, "nothing here", "", Problem::Unreadable),
        (0, "[1,2]", "", Problem::Unreadable),
    ];
    for (code, out, err, expected) in cases {
        let machines = answers(code, out, err);
        looked_at(&machines);
        assert_eq!(machines.eva_overview(HOST, WAIT).unwrap_err(), expected, "{out}{err}");
    }
    let machines = Machines::new("/eva-home", FakeHost::new());
    machines.host.push_run(Err(CommandError::NotFound));
    machines.host.push_run(Err(CommandError::Timeout));
    assert_eq!(machines.eva_overview(HOST, WAIT).unwrap_err(), Problem::NoSsh);
    assert_eq!(machines.eva_overview(HOST, WAIT).unwrap_err(), Problem::NotReachable);
}

#[test]
fn an_eva_without_the_overview_still_tells_its_version() {
    // Printed over several lines, after a greeting of the shell.
    let told = "Welcome {friend}\n{\n  \"name\": \"eva\",\n  \"version\": \"0.24.1\",\n  \"home\": \"/home/user/.eva\",\n  \"daemon_running\": true\n}\n";
    let basics = answers(0, told, "").eva_basics(HOST, WAIT).unwrap();
    assert_eq!(basics, Basics { version: "0.24.1".into(), running: Some(true) });

    let old = answers(2, "", "error: unexpected argument '--json'");
    old.host.push_run(Ok(CommandOutput { exit_code: 0, stdout: b"eva 0.9.4\n".to_vec(), stderr: vec![] }));
    assert_eq!(old.eva_basics(HOST, WAIT).unwrap(), Basics { version: "0.9.4".into(), running: None });

    let none = answers(127, "", "sh: 1: exec: eva: not found");
    looked_at(&none);
    none.host.push_run(Ok(CommandOutput { exit_code: 127, stdout: vec![], stderr: vec![] }));
    assert_eq!(none.eva_basics(HOST, WAIT).unwrap_err(), Problem::NoEva);
    for odd in ["1.0; rm", "", "v1", "1..2", "\u{1b}[2J"] {
        assert_eq!(version_ok(odd), None, "{odd}");
    }
}

/// A check has found out that it is no Windows.
fn looked_at(machines: &Machines<FakeHost>) {
    machines.mutate_system(HOST, true, |rec| rec.os = Some(RemoteOs::Posix)).unwrap();
}

#[test]
fn a_saved_windows_computer_that_was_never_checked_has_an_eva_too() {
    let machines = answers(1, "", "'sh' is not recognized as an internal or external command");
    let says = |text: String| machines.host.push_run(Ok(CommandOutput { exit_code: 0, stdout: text.into_bytes(), stderr: vec![] }));
    says("Windows_NT $env:OS\r\n".into());
    says(json!(sample()).to_string());
    assert_eq!(machines.eva_overview(HOST, WAIT).unwrap(), sample());
    let ran: Vec<String> = machines.host.commands().iter().map(|c| c.argv.last().unwrap().clone()).collect();
    assert!(ran[0].starts_with("sh -c "), "{ran:?}");
    assert_eq!(ran[1..], [crate::WIN_DETECT, "eva overview --json"]);
    // From now on she is asked in the words of Windows at once.
    says(json!(sample()).to_string());
    machines.eva_overview(HOST, WAIT).unwrap();
    assert_eq!(machines.host.commands().len(), 4);
}

#[test]
fn on_windows_eva_is_also_found_in_the_folder_of_its_installer() {
    let machines = answers(1, "", "Der Befehl \"eva\" ist entweder falsch geschrieben oder konnte nicht gefunden werden.");
    machines.mutate_system(HOST, true, |rec| rec.os = Some(crate::RemoteOs::Windows)).unwrap();
    machines.host.push_run(Ok(CommandOutput {
        exit_code: 0, stdout: json!(sample()).to_string().into_bytes(), stderr: vec![],
    }));
    assert_eq!(machines.eva_overview(HOST, WAIT).unwrap(), sample());
    let commands = machines.host.commands();
    assert_eq!(commands[0].argv.last().unwrap(), "eva overview --json");
    assert_eq!(commands[1].argv.last().unwrap(),
        r#"cmd /c "set PATH=%PATH%;%LOCALAPPDATA%\Programs\Eva&& (where /q eva || exit 127) && eva overview --json""#);
}

#[test]
fn an_answer_with_hidden_text_bad_ids_or_extra_fields_is_refused_whole() {
    assert!(Overview::read(json!(sample())).is_ok());
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 15] = [
        ("escape code", |v| v["agents"][0]["name"] = json!("\u{1b}[2Jgone")),
        ("two lines", |v| v["routines"][0]["name"] = json!("one\ntwo")),
        ("reversed text", |v| v["sessions"][0]["project"] = json!("\u{202e}oper")),
        ("option as id", |v| v["routines"][0]["id"] = json!("--all")),
        ("capital id", |v| v["sessions"][0]["id"] = json!("WS;1")),
        ("long name", |v| v["agents"][0]["name"] = json!("x".repeat(121))),
        ("extra field", |v| v["agents"][0]["run"] = json!("ls")),
        ("unknown state", |v| v["sessions"][0]["state"] = json!("<b>")),
        ("script address", |v| v["web_address"] = json!("javascript:alert(1)")),
        ("too many", |v| v["agents"] = json!(vec![v["agents"][0].clone(); MAX_AGENTS + 1])),
        ("odd ability", |v| v["can"][0] = json!("--look")),
        ("hidden program", |v| v["tools"][0] = json!("OMP\u{200b}")),
        ("two lines in a title", |v| v["others"][0]["title"] = json!("one\ntwo")),
        ("odd time", |v| v["others"][0]["last_wrote"] = json!("yesterday, 8 o'clock")),
        ("too many others", |v| v["others"] = json!(vec![v["others"][0].clone(); MAX_OTHERS + 1])),
    ];
    for (what, change) in changes {
        let mut answer = json!(sample());
        change(&mut answer);
        assert_eq!(Overview::read(answer).unwrap_err(), Problem::Unreadable, "{what}");
    }
}

#[test]
fn the_older_format_is_still_read_and_a_higher_number_is_a_newer_eva() {
    let seen = Overview::read(older()).unwrap();
    assert_eq!((seen.agents.len(), seen.left_out.others, seen.level.as_deref()), (1, 0, None));
    assert!(seen.can.is_empty() && !seen.can(look::CAN) && !seen.free_work && seen.tools.is_empty() && seen.others.is_empty());

    for (format, problem) in [
        ("eva-overview-3", Problem::TooNew),
        // Numbers, not letters: 10 comes after 2.
        ("eva-overview-10", Problem::TooNew),
        ("eva-overview-0", Problem::Unreadable),
        ("eva-overview-", Problem::Unreadable),
        ("eva-overview-two", Problem::Unreadable),
        ("another-overview-2", Problem::Unreadable),
    ] {
        let mut answer = json!(sample());
        answer["format"] = json!(format);
        assert_eq!(Overview::read(answer).unwrap_err(), problem, "{format}");
    }
    assert!(Problem::TooNew.text("gpu-box").contains("is newer than this one"));
    assert!(Overview::read(json!(sample())).unwrap().can(look::CAN));
}

#[test]
fn an_overview_with_every_list_full_and_every_name_long_is_still_read() {
    // Four bytes for each character.
    let long = "\u{1f980}".repeat(400);
    let mut mine = sample();
    mine.agents[0].name.clone_from(&long);
    mine.agents[0].model.clone_from(&long);
    mine.routines[0].name.clone_from(&long);
    mine.routines[0].schedule.clone_from(&long);
    mine.sessions[0].agent.clone_from(&long);
    mine.sessions[0].project.clone_from(&long);
    let other = &mut mine.others[0];
    other.session = Some(long.clone());
    for text in [&mut other.program, &mut other.project, &mut other.title] {
        text.clone_from(&long);
    }
    mine.level = Some(long.clone());
    mine.tools = vec![long; MAX_TOOLS + 1];
    mine.can = vec!["look".into(), "Not a word".into()];
    mine.agents = vec![mine.agents[0].clone(); MAX_AGENTS + 1];
    mine.routines = vec![mine.routines[0].clone(); MAX_ROUTINES + 1];
    mine.sessions = vec![mine.sessions[0].clone(); MAX_SESSIONS + 1];
    mine.others = vec![mine.others[0].clone(); MAX_OTHERS + 1];
    let mine = mine.fit();
    assert_eq!(mine.left_out, LeftOut { agents: 1, routines: 1, sessions: 1, others: 1 });
    assert_eq!((mine.can.len(), mine.tools.len()), (1, MAX_TOOLS));
    let text = json!(mine).to_string();
    assert!(text.len() < MAX_OVERVIEW, "{}", text.len());
    assert_eq!(answers(0, &text, "").eva_overview(HOST, WAIT).unwrap(), mine);
}

#[test]
fn what_an_eva_said_about_itself_stays_saved_until_she_is_forgotten() {
    let machines = answers(0, "", "");
    machines.set_eva_seen(HOST, true).unwrap();
    assert_eq!(machines.eva_told(HOST), None);
    machines.set_eva_told(HOST, Told::from(&sample())).unwrap();
    let told = machines.eva_told(HOST).unwrap();
    assert_eq!((told.can, told.free_work, told.tools), (vec!["look".to_string()], false, vec!["OMP".to_string()]));
    machines.set_eva_seen(HOST, true).unwrap();
    assert!(machines.eva_told(HOST).is_some(), "an answer that came again");
    machines.set_eva_seen(HOST, false).unwrap();
    assert_eq!(machines.eva_told(HOST), None);
}

#[test]
fn an_answer_over_the_limit_is_refused_before_it_is_read() {
    let long = format!("{{\"pad\":\"{}\"}}", "x".repeat(MAX_OVERVIEW));
    assert_eq!(answers(0, &long, "").eva_overview(HOST, WAIT).unwrap_err(), Problem::Unreadable);
}

#[test]
fn this_evas_own_answer_always_fits_what_the_other_side_accepts() {
    let mut mine = sample();
    mine.web_address = Some("http://192.0.2.10:4310".into());
    mine.agents[0].name = format!("A\u{202e}b\n{}", "long ".repeat(60));
    mine.agents.push(AgentLine { id: "Old Agent".into(), ..mine.agents[0].clone() });
    mine.routines = vec![mine.routines[0].clone(); MAX_ROUTINES + 3];
    let fitted = mine.fit();
    assert_eq!(fitted.left_out, LeftOut { agents: 1, routines: 3, sessions: 0, others: 0 });
    assert_eq!(fitted.web_address, None);
    assert!(fitted.agents[0].name.starts_with("A b long") && fitted.agents[0].name.ends_with('…'));
    assert!(Overview::read(json!(fitted)).is_ok());
}

/// Arabic text can hold the invisible mark U+061C. It is taken out here, and does not spoil the whole
/// answer of an Eva that still sends it.
#[test]
fn the_invisible_arabic_mark_is_taken_out_and_breaks_no_answer() {
    let title = "\u{61c}Plans\u{61c} of\u{61c} today";
    assert_eq!(tidy(title, 40), "Plans of today");
    assert_eq!(tidy_block("one\u{61c}\ntwo", 40), "one\ntwo");
    assert!(plain(title, 40) && block(title, 40));
}

#[test]
fn only_plain_https_addresses_become_links() {
    for good in ["https://eva.example.com", "https://eva.example.com:8443/app/"] {
        assert!(https_address(good), "{good}");
    }
    for bad in [
        "http://eva.example.com", "https://", "https://user:pw@example.com", "https://example.com/?a=\"b",
        "https://example.com:0", "https://exa mple.com", "https://[::1]/", "javascript:alert(1)",
    ] {
        assert!(!https_address(bad), "{bad}");
    }
}

#[test]
fn the_chat_command_is_one_quoted_ssh_line() {
    let machines = Machines::new("/eva-home", FakeHost::new());
    machines.set_port(HOST, Some(2222)).unwrap();
    machines.set_require_pq_kex(HOST, true).unwrap();
    let line = machines.eva_chat_command(HOST).unwrap();
    assert!(line.contains("KexAlgorithms=mlkem768x25519-sha256"), "a chat keeps the rule of this computer");
    assert!(line.starts_with("ssh ") && line.contains(" -p 2222 ") && line.contains(" -t -- user@192.0.2.10 "));
    assert!(line.contains("exec eva chat"));
    assert!(!line.contains("BatchMode"));
}

#[test]
fn whether_a_computer_has_an_eva_is_kept_and_old_records_still_load() {
    let machines = Machines::new("/eva-home", FakeHost::new());
    let old: crate::SystemRecord = serde_json::from_value(json!({"require_pq_kex":true,"port":2222})).unwrap();
    assert_eq!((old.eva_seen, old.port), (None, Some(2222)));
    machines.set_port(HOST, Some(2222)).unwrap();
    machines.set_eva_seen(HOST, true).unwrap();
    assert_eq!((machines.eva_seen(HOST), machines.port(HOST)), (Some(1_700_000_000), Some(2222)));
    machines.set_eva_seen(HOST, false).unwrap();
    assert_eq!((machines.eva_seen(HOST), machines.port(HOST)), (None, Some(2222)));
}

#[cfg(unix)]
#[test]
fn a_real_command_is_cut_at_the_limit_stopped_in_time_and_sees_no_other_settings() {
    let host = SystemHost::new();
    let sh = |script: &str| ["sh", "-c", script].map(String::from).to_vec();
    let out = host.run_capped(&sh("while :; do echo 0123456789; done"), None, WAIT, 1000).unwrap();
    assert_eq!(out.stdout.len(), 1001);
    let begun = std::time::Instant::now();
    let slow = host.run_capped(&sh("sleep 30 & sleep 30"), None, Duration::from_millis(200), 1000);
    assert_eq!(slow.unwrap_err(), CommandError::Timeout);
    assert!(begun.elapsed() < Duration::from_secs(5));
    // Cargo sets this for every test.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let out = host.run_capped(&sh("cat; echo \"[$CARGO_MANIFEST_DIR]\""), Some(b"in "), WAIT, 1000).unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "in []\n");
}
