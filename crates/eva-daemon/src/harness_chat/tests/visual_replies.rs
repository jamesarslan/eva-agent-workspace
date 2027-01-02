use super::*;
use crate::artifacts_api::{artifact_url_for_path, snapshot_artifact_images};

const CHART: &str = r#"{"kind":"chart","title":"Hours","labels":["Mon","Tue"],"values":[8,6]}"#;
const PDF: &str = r#"{"kind":"pdf","title":"Plan","text":"Monday and Tuesday."}"#;

struct Desk {
    home: tempfile::TempDir,
    db: EvaDb,
    thread: String,
}

impl Desk {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(home.path().join("data/eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        db.direct_chat = true;
        let folder = home.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let thread = chat_in_project(&db, "eva", &folder.canonicalize().unwrap());
        Self { home, db, thread }
    }

    fn turn(&self, scripted: Vec<String>, cap: &str) -> (ChatMessage, Vec<Value>) {
        let (url, requests) = spawn_scripted_openai(scripted);
        let folder = self.home.path().join("project");
        let mut cfg = make_test_cfg(&url, &folder, &self.home.path().join("unused"), &folder);
        cfg.chat.approval_wait_secs = 5;
        let decline = |stage: &str, _: &str, id: Option<&str>| {
            if stage == "approval" {
                let who = crate::approvals_exec::Decider {
                    actor: "local-owner".into(),
                    via: "test".into(),
                };
                crate::approvals_exec::decide(&cfg, &self.db, id.unwrap(), false, None, &who, None)
                    .unwrap();
            }
        };
        let (answer, _) = run_harness_turn_with_env(
            &cfg,
            &self.db,
            &dot_with_cap("eva", cap),
            "eva",
            &self.thread,
            &uuid::Uuid::new_v4().simple().to_string(),
            "local-owner",
            "Show me the plan.",
            &decline,
            &no_delta,
            &AtomicBool::new(false),
            None,
            &BinEnv::default(),
        )
        .unwrap();
        let recorded = requests.lock().unwrap().clone();
        (answer, recorded)
    }
}

#[test]
fn native_chat_formats_visual_replies_without_project_changes_or_approval() {
    let mut desk = Desk::new();
    desk.db.direct_chat = false;
    desk.db.hub_chat = true;
    let db = &desk.db;
    let before = snapshot_artifact_images(&db.data_dir());
    let (answer, requests) = desk.turn(
        vec![
            sse_tool_call("a", visuals::NAME, CHART),
            sse_tool_call("b", visuals::NAME, PDF),
            sse_tool_call("again", visuals::NAME, PDF),
            sse_text("Your plan."),
        ],
        "read_only",
    );
    let tools = tool_names_in_request(&requests[0]);
    assert!(
        tools.contains(visuals::NAME)
            && !tools.contains("send_file")
            && !tools.contains("write_file")
    );
    assert!(system_prompt_in_request(&requests[0]).contains(visuals::PROMPT.trim()));
    assert_eq!(
        answer.content.matches("/api/files/artifact?path=").count(),
        2,
        "{answer:?}"
    );
    assert!(answer.content.contains("![Hours](") && answer.content.contains("[Plan]("));
    let saved = db
        .list_messages_for_thread("eva", &desk.thread, 10)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(saved.content, answer.content);
    for folder in std::fs::read_dir(db.data_dir().join("artifacts")).unwrap() {
        let entries = std::fs::read_dir(folder.unwrap().path()).unwrap();
        for file in entries {
            let path = file.unwrap().path().canonicalize().unwrap();
            assert!(answer.content.contains(&artifact_url_for_path(&path)));
            let bytes = std::fs::read(path).unwrap();
            assert!(
                eva_files::is_pdf(&bytes) || eva_files::image_type(&bytes) == Some("image/png")
            );
        }
    }
    assert!(db.list_approvals(20).unwrap().is_empty());
    assert_eq!(
        std::fs::read_dir(desk.home.path().join("project"))
            .unwrap()
            .count(),
        0
    );
    // A concurrent chat sees neither of these private attachments.
    assert_eq!(snapshot_artifact_images(&db.data_dir()), before);
}

#[test]
fn visual_replies_refuse_secrets_paths_and_read_only_backup_lanes() {
    let desk = Desk::new();
    let store = Arc::default();
    let backup = Arc::new(AtomicBool::new(false));
    let tool = visuals::tool(&desk.db, &store, &backup, true);
    let workspace = Workspace::new(desk.home.path().join("project")).unwrap();
    let stop = AtomicBool::new(false);
    let ctx = ToolContext::new(&workspace, &stop);
    let secret = ["ghp_", "0123456789abcdefghijABCDEFGHIJ012345"].concat();
    let leak = json!({"kind":"pdf","title":"Notes","text":secret});
    assert!(tool.run(leak, &ctx).content.contains("secret"));
    let path = json!({"kind":"pdf","title":"Notes","text":"Body","path":"../other.pdf"});
    assert!(tool.run(path, &ctx).is_error);
    backup.store(true, Ordering::Relaxed);
    assert!(tool.run(serde_json::from_str(PDF).unwrap(), &ctx).is_error);
    assert!(!desk.db.data_dir().join("artifacts").exists());
}

#[cfg(unix)]
#[test]
fn a_visual_sent_to_whatsapp_still_requires_its_own_review_with_full_access() {
    let desk = Desk::new();
    let db = &desk.db;
    db.whatsapp.fake_contact_for_test();
    at_balanced(db);
    let scope = crate::asking_off::Scope::chat("eva", &desk.thread);
    db.stop_asking(&scope, "local-owner", Default::default())
        .unwrap();
    let (answer, requests) = desk.turn(
        vec![
            sse_tool_call("a", visuals::NAME, CHART),
            sse_text("Your chart."),
        ],
        "orchestrator",
    );
    assert!(answer.content.contains("![Hours]("), "{answer:?}");
    let result = last_tool_result_in_request(&requests[1]);
    let path = result.split('"').nth(1).unwrap();
    assert!(path.starts_with("visual-") && path.ends_with(".png"));
    assert!(db.list_approvals(20).unwrap().is_empty());
    let deliver = json!({"path":path,"whatsapp":["Peer"],"caption":"Hours"});
    let retry = json!({"path":path,"whatsapp":["Peer"],"caption":"Study hours"});
    let (_, requests) = desk.turn(
        vec![
            sse_tool_call("b", "send_file", &deliver.to_string()),
            sse_tool_call("retry", "send_file", &retry.to_string()),
            sse_text("Nothing sent."),
        ],
        "orchestrator",
    );
    assert!(
        last_tool_result_in_request(&requests[1]).contains("not approved"),
        "{requests:?}"
    );
    let cards = db.list_approvals(20).unwrap();
    assert_eq!(cards.len(), 1);
    assert!(cards[0].title.contains("Peer") && cards[0].title.contains(".png"));
    let payload: Value = serde_json::from_str(&cards[0].action_payload_json).unwrap();
    assert!(payload.get("session_allow_key").is_none());
    assert!(payload["detail"]
        .as_str()
        .unwrap()
        .contains("PNG fingerprint"));
    assert!(!db
        .list_audit(20)
        .unwrap()
        .iter()
        .any(|a| a.action.starts_with("whatsapp_png_")));
}
