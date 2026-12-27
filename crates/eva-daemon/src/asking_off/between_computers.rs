//! The two yeses for work between two computers of one owner.
use super::tests::{ask, at, owner, state, BEARER};
use super::*;
use std::sync::Arc;

const GPU_BOX: &str = "demo@192.0.2.10";

struct Eva {
    st: AppState,
    /// Her own address.
    base: String,
    /// The port through which another computer opens her page.
    elsewhere: String,
    _dir: tempfile::TempDir,
}

async fn eva() -> Eva {
    let dir = tempfile::tempdir().unwrap();
    let mut st = state(dir.path(), None);
    let own = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = EvaConfig::clone(&st.cfg);
    cfg.server.bind = own.local_addr().unwrap().to_string();
    st.cfg = Arc::new(cfg);
    eva_machines::Machines::new(st.db.data_dir(), eva_machines::SystemHost::new()).save("gpu-box", GPU_BOX).unwrap();
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let [base, elsewhere] = [&own, &other].map(|l| format!("http://{}", l.local_addr().unwrap()));
    for listener in [own, other] {
        let app = crate::build_router(st.clone()).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    }
    Eva { st, base, elsewhere, _dir: dir }
}

impl Eva {
    fn is_on(&self, body: &Value) -> bool {
        let scope = if body["other_evas"] == true { Scope::OtherEvas } else { free::scope(&self.st.db, GPU_BOX) };
        self.st.db.asking_is_off(&scope)
    }
}

fn yes(target: Value) -> Value {
    let mut body = target;
    body["understood"] = json!(true);
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn each_yes_is_given_by_the_owner_at_its_own_computer() {
    let eva = eva().await;
    let (base, elsewhere) = (eva.base.as_str(), eva.elsewhere.as_str());
    for (target, query, warning, not_here) in [
        (json!({"computer": "gpu-box"}), "?computer=gpu-box", THERE, NOT_AT_THIS),
        (json!({"other_evas": true}), "?other_evas=true", FOR_OTHERS, NOT_AT_IT),
    ] {
        let with = |name: &'static str, value: &str| [owner(base), vec![(name, value.to_string())]].concat();
        let without = |name: &str| owner(base).into_iter().filter(|(n, _)| *n != name).collect::<Vec<_>>();
        for (at, headers, status) in [
            (base, without("Authorization"), 401),
            (base, without("Origin"), 403),
            (base, without("X-Eva-Agent"), 403),
            (base, with("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)"), 403),
            (base, with("X-Eva-Client", "telegram"), 403),
            (base, with("X-Eva-Client", "ios"), 403),
            (base, with("X-Forwarded-For", "192.0.2.10"), 403),
            (base, with("CF-Access-Authenticated-User-Email", "someone@example.com"), 403),
            // The whole page of this Eva, opened on another computer through a port there.
            (elsewhere, owner(elsewhere), 403),
        ] {
            let (got, body) = ask("POST", at, "", headers.clone(), Some(yes(target.clone()))).await;
            assert_eq!(got, status, "{headers:?} {body}");
            assert!(got == 401 || body["error"] == not_here, "{body}");
            assert!(!eva.is_on(&target), "{headers:?}");
        }
        let (_, seen) = ask("GET", elsewhere, query, owner(elsewhere), None).await;
        assert_eq!((&seen["offered"], &seen["reason"]), (&json!(false), &json!(not_here)), "{seen}");
        let (status, body) = ask("POST", base, "", owner(base), Some(target.clone())).await;
        assert_eq!((status, &body["code"], &body["error"]), (400, &json!("confirm_first"), &json!(warning)));
        assert!(!eva.is_on(&target));

        at_level(&eva, WorkLevel::Safe);
        let (status, _) = ask("POST", base, "", owner(base), Some(yes(target.clone()))).await;
        assert!(status == 409 && !eva.is_on(&target), "Safe asks before everything");
        at_level(&eva, WorkLevel::Balanced);

        let mut choice = yes(target.clone());
        choice["deletes"] = json!(false);
        let (status, body) = ask("POST", base, "", owner(base), Some(choice)).await;
        assert_eq!((status, &body["asking_off"], &body["warning"], &body["never"]), (200, &json!(true), &json!(warning), &json!(NEVER)), "{body}");
        assert_eq!([&body["boxes"][0]["ticked"], &body["boxes"][1]["ticked"]], [&json!(true), &json!(false)]);
        assert!(eva.is_on(&target));

        // Every signed-in window of the owner may turn it off, wherever it is open.
        let phone = vec![("Authorization", format!("Bearer {BEARER}")), ("X-Eva-Client", "ios".to_string())];
        let (status, body) = ask("DELETE", elsewhere, query, phone, None).await;
        assert_eq!((status, &body["asking_off"]), (200, &json!(false)), "{body}");
        assert!(!eva.is_on(&target));
    }
    let audit = eva.st.db.list_audit(80).unwrap();
    for action in ["asking_off", "asking_off_refused", "asking_on"] {
        for what in ["computer=gpu-box", "other-evas"] {
            assert!(audit.iter().any(|entry| entry.action == action && entry.detail.starts_with(what)), "{action} {what}");
        }
    }
    assert!(audit.iter().all(|entry| !entry.detail.contains("192.0.2.10")), "{audit:?}");
    // One that was saved without a name.
    let saved = eva_machines::Machines::new(eva.st.db.data_dir(), eva_machines::SystemHost::new());
    saved.save("demo@192.0.2.11", "demo@192.0.2.11").unwrap();
    let scope = free::scope_for_yes(&eva.st.db, "demo@192.0.2.11").unwrap();
    eva.st.db.stop_asking(&scope, "local-owner", Boxes::default()).unwrap();
    let last = eva.st.db.list_audit(1).unwrap().remove(0);
    assert!(last.detail.starts_with("computer=without-a-name "), "{}", last.detail);
}

fn at_level(eva: &Eva, level: WorkLevel) {
    at(&eva.st.db, level);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_yes_names_one_thing_that_exists() {
    let eva = eva().await;
    for (body, status) in [
        (json!({"computer": "laptop"}), 404),
        (json!({"computer": "all"}), 404),
        (json!({"computer": "local"}), 404),
        (json!({"computer": " "}), 400),
        (json!({"computer": "gpu-box", "other_evas": true}), 400),
        (json!({"computer": "gpu-box", "session_id": "one"}), 400),
        (json!({"computer": "gpu-box", "thread_id": "one"}), 400),
        (json!({"other_evas": true, "dot_id": "eva"}), 400),
        (json!({"other_evas": false}), 400),
    ] {
        let (got, answer) = ask("POST", &eva.base, "", owner(&eva.base), Some(yes(body.clone()))).await;
        assert_eq!(got, status, "{body} {answer}");
    }
    assert!(!eva.is_on(&json!({"other_evas": true})) && !eva.is_on(&json!({"computer": "gpu-box"})));
}

#[tokio::test(flavor = "multi_thread")]
async fn work_of_other_evas_follows_their_one_switch() {
    let eva = eva().await;
    let db = &eva.st.db;
    let (one, two, mine) = (Scope::Work("one".into()), Scope::Work("two".into()), Scope::Work("mine".into()));
    let switch = |method: &'static str, deletes: bool| {
        let body = (method == "POST").then(|| json!({"other_evas": true, "understood": true, "deletes": deletes}));
        let query = if method == "DELETE" { "?other_evas=true" } else { "" };
        ask(method, &eva.base, query, owner(&eva.base), body)
    };
    assert_eq!(switch("POST", true).await.0, 200);
    let boxes = free::here(db).unwrap();
    db.stop_asking(&one, free::ANOTHER_EVA, boxes).unwrap();
    db.stop_asking(&mine, "local-owner", boxes).unwrap();
    assert!(db.asking_is_off(&one));
    switch("POST", false).await;
    assert_eq!(db.everything(&one).unwrap().boxes, Boxes { in_my_name: true, deletes: false }, "a changed group counts in what runs");
    assert_eq!(db.everything(&mine).unwrap().boxes, Boxes::default());

    assert_eq!(switch("DELETE", false).await.0, 200);
    assert!(!db.asking_is_off(&one) && db.asking_is_off(&mine), "what the owner allowed in a session of theirs stays");
    // One that was just starting when the owner turned it off.
    db.stop_asking(&two, free::ANOTHER_EVA, boxes).unwrap();
    assert!(!db.asking_is_off(&two));
    assert_eq!(db.asking_state(&two).unwrap()["asking_off"], false);
    switch("POST", true).await;
    assert!(!db.asking_is_off(&one), "a session that asks again goes on asking");
}
