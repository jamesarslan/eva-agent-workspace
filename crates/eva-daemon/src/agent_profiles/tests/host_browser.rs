use super::*;
use tokio::time::{sleep, timeout};

// Runs as the installed tool in a scratch directory. The status command is
// the only source of account truth. No browser, account files or provider.
const CLI: &str = r#"
test -z "${EVA_HOME-}${OPENAI_API_KEY-}${ANTHROPIC_API_KEY-}${NODE_OPTIONS-}"
case "$1" in
    --profile)
        test "$2" = "$OMP_PROFILE"
        case "$2" in eva-*) ;; *) exit 8 ;; esac
        shift 2
        case "$*" in
            'login openai-codex') ;;
            'usage accounts --json --no-extensions')
                printf '{"accounts":[{"provider":"openai-codex","identityKey":"example-identity"}]}'
                exit 0 ;;
            *) exit 8 ;;
        esac ;;
    auth)
        test "$(pwd -P)" = "$(cd "$CLAUDE_CONFIG_DIR" && pwd -P)"
        case "$*" in
            'auth login') ;;
            'auth status --json')
                printf '{"loggedIn":true,"authMethod":"claude.ai","configDirectory":"%s","email":"example-identity"}' "$CLAUDE_CONFIG_DIR"
                exit 0 ;;
            *) exit 8 ;;
        esac ;;
    login|status)
        test "$(pwd -P)" = "$(cd "$FREEHAND_HOME" && pwd -P)"
        case "$*" in
            'login chatgpt --default') ;;
            'status')
                printf '%s\n' 'Signed in with ChatGPT as example-identity' 'Using ChatGPT plan · test' 'No API keys (none)' 'Provider of new sessions: openai-responses'
                exit 0 ;;
            *) exit 8 ;;
        esac ;;
    *) exit 8 ;;
esac
printf 'private login output' >&2
printf 'private login output'
printf '%s\n' "$PWD" >> "$0.calls"
"#;

async fn start(f: &Scratch, row: &Row, bin: &Path) -> Result<Value> {
    codex::begin_using(
        f.accounts.clone(),
        "owner",
        &row.id,
        "host_browser",
        Some(bin.to_owned()),
    )
    .await
}

async fn completed(f: &Scratch, id: &str) -> Result<Value> {
    timeout(Duration::from_secs(60), async {
        loop {
            let reply = codex::progress(&f.accounts, "owner", id, false)?;
            if reply["state"] != "pending" {
                return Ok(reply);
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn browser_login_is_per_profile_and_requires_the_agent_to_confirm() {
    let f = Scratch::new();
    let bin = f.script("agent", CLI);
    let db = &f.accounts.db;
    for agent in ["omp", "claude", "freehand"] {
        for n in 1..=2 {
            let row = f.add(agent, &format!("Account {agent} {n}"));
            let result = start(&f, &row, &bin).await.unwrap();
            let id = result["request_id"].as_str().unwrap();
            assert_eq!(
                result,
                json!({"method":"host_browser","expires_in":600,"request_id":id})
            );
            assert_eq!(
                codex::progress(&f.accounts, "other", id, false),
                Err(EXPIRED)
            );
            let reply = completed(&f, id).await.unwrap();
            assert_eq!(reply["profile"]["id"], row.id);
            assert_eq!(reply["state"], "complete");
            let saved = lookup(db, &row.id).unwrap();
            assert!(saved.fingerprint.is_some() && saved.state == "ready");
            assert_eq!(saved.omp_chatgpt, agent == "omp");
            assert!(!reply.to_string().contains("private login output"));
            assert!(!reply.to_string().contains("example-identity"));
            assert_eq!(start(&f, &row, &bin).await, Err(INVALID));
        }
        let linked = register(db, agent.into(), format!("Host {agent}"), None, true).unwrap();
        assert_eq!(start(&f, &linked, &bin).await, Err(INVALID));
    }
    let calls = std::fs::read_to_string(bin.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().count(), 6);
    assert_eq!(
        calls
            .lines()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        6
    );
    for agent in ["codex", "pi"] {
        let row = f.add(agent, agent);
        assert_eq!(start(&f, &row, &bin).await, Err(INVALID));
    }
}

#[tokio::test]
async fn browser_login_rejects_mismatched_provider_unchecked_success_and_cancellation() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let row = f.add("omp", "Studio");
    let bad = f.script(
        "other",
        &CLI.replace("\"provider\":\"openai-codex\"", "\"provider\":\"other\""),
    );
    let id = start(&f, &row, &bad).await.unwrap();
    assert_eq!(
        completed(&f, id["request_id"].as_str().unwrap()).await,
        Err(OMP_UNVERIFIED)
    );
    assert!(lookup(db, &row.id).unwrap().fingerprint.is_none());
    assert_eq!(start(&f, &row, &bad).await, Err(INVALID));

    let no_status = f.script("empty", "exit 0");
    let row = f.add("claude", "No status");
    let id = start(&f, &row, &no_status).await.unwrap();
    assert_eq!(
        completed(&f, id["request_id"].as_str().unwrap()).await,
        Err(SIGN_IN)
    );

    let slow = f.script("waiting", "exec sleep 30");
    for expire in [false, true] {
        let row = f.add("omp", if expire { "Expiry" } else { "Cancel" });
        let result = start(&f, &row, &slow).await.unwrap();
        let id = result["request_id"].as_str().unwrap();
        assert_eq!(
            codex::progress(&f.accounts, "owner", id, false).unwrap()["state"],
            "pending"
        );
        assert_eq!(
            codex::progress(&f.accounts, "other", id, true),
            Err(EXPIRED)
        );
        assert_eq!(start(&f, &row, &slow).await, Err(BUSY));
        if expire {
            codex::expire(&f.accounts, id);
            assert_eq!(
                codex::progress(&f.accounts, "owner", id, false),
                Err(EXPIRED)
            );
        } else {
            assert_eq!(
                codex::progress(&f.accounts, "owner", id, true).unwrap()["state"],
                "cancelled"
            );
        }
        timeout(Duration::from_secs(60), async {
            while in_use(db, &row.id) {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(lookup(db, &row.id).unwrap().fingerprint.is_none());
        assert_eq!(
            codex::progress(&f.accounts, "owner", id, false),
            Err(EXPIRED)
        );
    }
}

const CLAUDE_LINK: &str = concat!(
    "https://claude.com/cai/oauth/authorize?code=true&client_id=sample-client&response_type=code",
    "&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback",
    "&scope=user%3Aprofile+user%3Ainference&code_challenge=sample-challenge",
    "&code_challenge_method=S256&state=sample-state",
);

fn manual_cli(link: &str) -> String {
    CLI.replace(
        "'auth login') ;;",
        &format!(
            r#"'auth login')
        test "$BROWSER" = true
        test "$CLAUDE_CODE_FULL_SIGN_IN_LINK" = 1
        test -z "${{DISPLAY-}}${{WAYLAND_DISPLAY-}}"
        echo 'private output'
        echo "If the browser didn't open, visit: {link}" >&2
        printf 'Paste code here if prompted > ' >&2
        IFS= read -r answer
        test "$answer" = 'sample-answer#sample-state'
        echo "$answer"
        ;;"#
        ),
    )
}

async fn manual(f: &Scratch, row: &Row, bin: &Path) -> Result<Value> {
    codex::begin_using(
        f.accounts.clone(),
        "owner",
        &row.id,
        "claude_code",
        Some(bin.to_owned()),
    )
    .await
}

#[tokio::test]
async fn claude_manual_sign_in_accepts_one_answer_from_the_owner_and_checks_the_profile() {
    let f = Scratch::new();
    let bin = f.script("agent", &manual_cli(CLAUDE_LINK));
    let a = &f.accounts;
    let row = f.add("claude", "Remote");
    let started = manual(&f, &row, &bin).await.unwrap();
    let id = started["request_id"].as_str().unwrap();
    assert_eq!(
        started,
        json!({"method":"claude_code","url":CLAUDE_LINK,"expires_in":600,"request_id":id})
    );
    assert_eq!(manual(&f, &row, &bin).await, Err(BUSY));
    let submit = |who: &str, code: &str| codex::submit_claude_code(a, who, id, code.into());
    let code = "sample-answer#sample-state";
    assert_eq!(submit("other", code), Err(EXPIRED));
    for bad in [
        "sample-answer#other-state",
        "value\nanother",
        "sk-example-key",
        "https://example.com",
        &"x".repeat(513),
    ] {
        assert_eq!(submit("owner", bad), Err(INVALID));
    }
    let report = a.describe().await.unwrap().to_string();
    assert_eq!(
        codex::progress(a, "owner", id, false),
        Ok(json!({"state":"pending"}))
    );
    let body = json!({"action":"submit_claude_code", "request_id":id, "code":code});
    let action = serde_json::from_value(body).unwrap();
    assert_eq!(
        change(a.clone(), "owner".into(), action).await,
        Ok(json!({"state":"pending"}))
    );
    assert_eq!(submit("owner", code), Err(EXPIRED));
    let result = completed(&f, id).await.unwrap();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["profile"]["id"], row.id);
    assert_eq!(lookup(&a.db, &row.id).unwrap().state, "ready");
    for text in [
        report,
        result.to_string(),
        a.describe().await.unwrap().to_string(),
    ] {
        for secret in [
            id,
            "sample-state",
            "sample-answer",
            "example-identity",
            "private output",
            "private login output",
        ] {
            assert!(!text.contains(secret));
        }
    }
    assert_eq!(manual(&f, &row, &bin).await, Err(INVALID));

    // Reconnecting a signed-out profile must never switch identities.
    let signed_out = state(&a.db, &row, "sign_in", None).unwrap();
    assert!(signed_out.fingerprint.is_some());
    let other = f.script(
        "other",
        &manual_cli(CLAUDE_LINK).replace("example-identity", "another-identity"),
    );
    let retry = manual(&f, &signed_out, &other).await.unwrap();
    let id = retry["request_id"].as_str().unwrap();
    codex::submit_claude_code(a, "owner", id, code.into()).unwrap();
    assert_eq!(completed(&f, id).await, Err(CHANGED));
    let changed = lookup(&a.db, &row.id).unwrap();
    assert_eq!(changed.state, "changed");
    assert_eq!(changed.fingerprint, signed_out.fingerprint);
}

#[tokio::test]
async fn claude_manual_sign_in_rejects_untrusted_links_wrong_profiles_and_expired_answers() {
    let f = Scratch::new();
    let row = f.add("claude", "Remote");
    let a = &f.accounts;
    for link in [
        CLAUDE_LINK.replace("claude.com/cai", "claude.com.example.com/cai"),
        CLAUDE_LINK.replace("platform.claude.com", "example.com"),
        CLAUDE_LINK.replace("code=true", "code=private"),
        format!("{CLAUDE_LINK}&access_token=sample"),
        format!("{CLAUDE_LINK}&state=second-state"),
        format!("{CLAUDE_LINK}#fragment"),
    ] {
        let bin = f.script("invalid", &manual_cli(&link));
        assert_eq!(manual(&f, &row, &bin).await, Err(LOGIN_FAILED));
    }
    let bin = f.script("agent", &manual_cli(CLAUDE_LINK));
    assert_eq!(
        manual(&f, &f.add("codex", "Other"), &bin).await,
        Err(INVALID)
    );
    let host = register(&a.db, "claude".into(), "Host".into(), None, true).unwrap();
    assert_eq!(manual(&f, &host, &bin).await, Err(INVALID));
    for expired in [true, false] {
        let started = manual(&f, &row, &bin).await.unwrap();
        let id = started["request_id"].as_str().unwrap();
        if expired {
            codex::expire(a, id);
        } else {
            assert_eq!(
                codex::progress(a, "owner", id, true),
                Ok(json!({"state":"cancelled"}))
            );
        }
        assert_eq!(
            codex::submit_claude_code(a, "owner", id, "sample-answer".into()),
            Err(EXPIRED)
        );
        assert_eq!(codex::progress(a, "owner", id, false), Err(EXPIRED));
        timeout(Duration::from_secs(10), async {
            while in_use(&a.db, &row.id) {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(lookup(&a.db, &row.id).unwrap().fingerprint.is_none());
    }
    let bad = f.script(
        "wrong",
        &manual_cli(CLAUDE_LINK).replace("claude.ai", "api_key"),
    );
    let started = manual(&f, &row, &bad).await.unwrap();
    let id = started["request_id"].as_str().unwrap();
    codex::submit_claude_code(a, "owner", id, "sample-answer#sample-state".into()).unwrap();
    assert_eq!(completed(&f, id).await, Err(SIGN_IN));
    assert!(lookup(&a.db, &row.id).unwrap().fingerprint.is_none());
}
