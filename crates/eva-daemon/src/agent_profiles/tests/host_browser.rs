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
            'auth login --claudeai') ;;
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
    timeout(Duration::from_secs(5), async {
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
        timeout(Duration::from_secs(3), async {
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
