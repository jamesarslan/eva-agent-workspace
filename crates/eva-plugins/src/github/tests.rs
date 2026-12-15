use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;

const LOGIN: &str = "demo-user";
const REPO: &str = "demo-org/demo-repo";

struct FakeGh(Mutex<VecDeque<Value>>);

impl Gh for FakeGh {
    fn json(&self, args: &[&str], _deadline: Instant) -> Option<Value> {
        let reply = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected gh call");
        if reply.is_array() {
            assert_eq!(
                args,
                [
                    "auth",
                    "status",
                    "--hostname",
                    "github.com",
                    "--active",
                    "--json",
                    "hosts",
                    "--jq",
                    r#"[.hosts["github.com"][] | {login,active,state}]"#
                ]
            );
        } else {
            assert_eq!(
                &args[..5],
                ["api", "--hostname", "github.com", "graphql", "-f"]
            );
            assert!(args[5].starts_with("query=query("));
            assert!(args[5].contains("viewer{login}") && args[5].contains("followRenames:false"));
            assert!(!args[5].contains("mutation") && !args[5].contains("body"));
            assert_eq!(&args[6..], ["-f", "owner=demo-org", "-f", "name=demo-repo"]);
        }
        Some(reply)
    }
}

fn server(replies: Vec<Value>) -> Repository {
    Repository {
        login: LOGIN.into(),
        repository: REPO.into(),
        gh: Box::new(FakeGh(Mutex::new(replies.into()))),
    }
}

fn status() -> Value {
    json!([{"active":true,"login":LOGIN,"state":"success"}])
}

fn result(mut fields: Value) -> Value {
    fields["nameWithOwner"] = json!(REPO);
    json!({"data":{"viewer":{"login":LOGIN},"repository":fields}})
}

#[test]
fn github_cli_checks_active_login_and_same_response_repository_on_every_call() {
    for unavailable in [
        json!([]),
        json!([{"active":false,"login":LOGIN,"state":"success"}]),
        json!([{"active":true,"login":"someone-else","state":"success"}]),
        json!([{"active":true,"login":LOGIN,"state":"failed"}]),
        json!([status()[0], status()[0]]),
    ] {
        let repo = server(vec![status(), result(json!({})), unavailable]);
        repo.verify().unwrap();
        assert_eq!(repo.read(SUMMARY, &json!({})), Err(VERIFY));
    }
    for bad in [
        json!({"data":{"viewer":{"login":"other"},"repository":{"nameWithOwner":REPO}}}),
        json!({"data":{"viewer":{"login":LOGIN},"repository":{"nameWithOwner":"demo-org/renamed"}}}),
        json!({"data":{"viewer":{"login":LOGIN},"repository":null}}),
        json!({"errors":[{"message":"private diagnostic"}],"data":{"viewer":{"login":LOGIN},"repository":{"nameWithOwner":REPO}}}),
    ] {
        assert_eq!(server(vec![status(), bad]).verify(), Err(SCOPE));
    }
}

#[test]
fn github_cli_rejects_all_tool_arguments_and_unknown_operations_before_launch() {
    let repo = server(vec![]);
    for args in [
        json!({"repository":REPO}),
        json!({"owner":"other"}),
        json!({"query":"other"}),
        json!({"limit":1}),
        json!(null),
        json!([]),
    ] {
        for name in [SUMMARY, RELEASES, COMMITS] {
            assert_eq!(repo.read(name, &args), Err(INVALID));
        }
    }
    assert_eq!(repo.read("other", &json!({})), Err(INVALID));
}

#[test]
fn github_cli_only_returns_bounded_repository_metadata_and_clean_subjects() {
    let stamp = "2026-01-02T03:04:05Z";
    let commit = json!({"oid":"a".repeat(40),"messageHeadline":"Read this","committedDate":stamp,"body":"do not return"});
    let mut commits = vec![commit; 8];
    commits[0]["messageHeadline"] = json!("one\nline\u{202e}");
    commits[1]["messageHeadline"] = json!("x".repeat(1024));
    commits[2]["messageHeadline"] = json!("Authorization: private diagnostic");
    commits[3]["messageHeadline"] = json!("gh\u{202e}p_private diagnostic");
    let repo = server(vec![
        status(),
        result(
            json!({"isPrivate":true,"isArchived":false,"defaultBranchRef":{"name":"main"},"pushedAt":stamp,"description":"do not return"}),
        ),
        status(),
        result(json!({"defaultBranchRef":{"name":"main","target":{"history":{"nodes":commits}}}})),
        status(),
        result(json!({"releases":{"nodes":[
            {"isDraft":true,"name":"do not return","publishedAt":stamp},
            {"isDraft":false,"tagName":"v1","name":"One","publishedAt":stamp,"isPrerelease":false,"body":"do not return"}
        ]}})),
        status(),
        result(json!({"defaultBranchRef":null})),
    ]);
    let summary = repo.read(SUMMARY, &json!({})).unwrap();
    assert_eq!(summary["private"], true);
    assert_eq!(summary["repository"], REPO);
    let recent = repo.read(COMMITS, &json!({})).unwrap();
    let entries = recent["commits"].as_array().unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[0]["commit"], "aaaaaaaaaaaa");
    assert_eq!(entries[0]["subject"], "oneline");
    assert_eq!(entries[1]["subject"].as_str().unwrap().len(), 160);
    assert_eq!(entries[2]["subject"], "[redacted]");
    assert_eq!(entries[3]["subject"], "[redacted]");
    let releases = repo.read(RELEASES, &json!({})).unwrap();
    assert_eq!(releases["releases"].as_array().unwrap().len(), 1);
    assert_eq!(releases["releases"][0]["tag"], "v1");
    assert_eq!(
        repo.read(COMMITS, &json!({})).unwrap()["commits"],
        json!([])
    );
    let text = json!([summary, recent, releases]).to_string();
    assert!(!text.contains("do not return") && !text.contains("private diagnostic"));
}

#[cfg(unix)]
#[test]
fn github_cli_bounds_fake_process_output_time_and_diagnostics() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("gh");
    fs::write(
        &path,
        r#"#!/bin/sh
echo "private diagnostic" >&2
case "$1" in
  ok) printf '{"fine":true}' ;;
  big) printf '"'; head -c 40000 /dev/zero | tr '\000' x; printf '"' ;;
  wait) exec /bin/sleep 5 ;;
  *) printf '{"private":true}'; exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let gh = SystemGh(path);
    let command = gh.command(&["ok"]);
    assert_eq!(command.get_current_dir(), Some(home.path()));
    for (name, _) in command.get_envs() {
        assert!(!matches!(
            name.to_str(),
            Some(
                "GH_TOKEN"
                    | "GITHUB_TOKEN"
                    | "GH_CONFIG_DIR"
                    | "GH_HOST"
                    | "GH_REPO"
                    | "GH_DEBUG"
                    | "GIT_CONFIG_GLOBAL"
            )
        ));
    }
    let deadline = || Instant::now() + Duration::from_secs(2);
    assert_eq!(gh.json(&["ok"], deadline()), Some(json!({"fine":true})));
    assert_eq!(gh.json(&["big"], deadline()), None);
    assert_eq!(gh.json(&["failure"], deadline()), None);
    let started = Instant::now();
    assert_eq!(
        gh.json(&["wait"], started + Duration::from_millis(100)),
        None
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}
