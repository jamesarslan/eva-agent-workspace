//! Work on another computer, as a session with Eva Native asks about it. Nothing runs here.
use super::asking::{ask_for, waiting};
use super::*;
use crate::other_evas::free;
use eva_harness::ApprovalDecision;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_on_a_computer_that_is_free_goes_on_whatever_the_mode_of_the_session_is() {
    let home = TestHome::new("other-computers");
    let (mgr, db, id) = native_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let computers = eva_machines::Machines::new(db.data_dir(), eva_machines::SystemHost::new());
    computers.save("gpu-box", "demo@192.0.2.10").unwrap();
    let live = mgr.get_live(&mgr.create_session("owner", native_request(&id)).await.unwrap().id).unwrap();
    let work = |computer: &str| {
        ask_for(&live, "work_on_computer", "", json!({"computer": computer, "do": "run", "command": "echo hi"}))
    };

    let turn = work("gpu-box");
    wait_until("the question", || waiting(&live).is_some()).await;
    let shown = waiting(&live).unwrap();
    assert_eq!(shown.title, "Work on gpu-box");
    assert!(shown.command.as_deref().is_some_and(|text| text.contains("echo hi")) && shown.session_allow_key.is_none());
    mgr.decide_approval("owner", &live.id, &shown.request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);

    free::tests::allow(&db, "demo@192.0.2.10", Default::default());
    assert_eq!(work("gpu-box").await.unwrap(), ApprovalDecision::Allow);
    let kept = db.asking_state(&live.scope()).unwrap();
    assert_eq!(kept["allowed_count"], 1, "{kept}");

    // Work that another Eva started here never goes on from here to a third computer, also not
    // after the owner took it over. Neither does a session with words from a phone.
    let theirs = mgr.create_session(free::ANOTHER_EVA, native_request(&id)).await.unwrap().id;
    let phone = mgr.create_session("owner", native_request(&id)).await.unwrap().id;
    mgr.written_elsewhere("owner", &phone);
    // Nor does one of the owner into which another Eva wrote.
    let shared = mgr.create_session("owner", native_request(&id)).await.unwrap().id;
    let live_shared = mgr.get_live(&shared).unwrap();
    live_shared.wrote(&mut live_shared.inner.lock().unwrap(), free::ANOTHER_EVA);
    for other in [theirs, phone, shared] {
        let live = mgr.get_live(&other).unwrap();
        live.inner.lock().unwrap().grant_owner = Some("owner".into());
        let step = json!({"computer": "gpu-box", "do": "run", "command": "echo hi"});
        let turn = ask_for(&live, "work_on_computer", "", step);
        wait_until("the question", || waiting(&live).is_some()).await;
        mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
        assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
        mgr.end_session("owner", &live.id).await.unwrap();
    }

    // Another person writes here too, so nothing goes on by itself.
    live.wrote(&mut live.inner.lock().unwrap(), "someone@example.com");
    let turn = work("gpu-box");
    wait_until("the question", || waiting(&live).is_some()).await;
    mgr.decide_approval("owner", &live.id, &waiting(&live).unwrap().request_id, "deny").await.unwrap();
    assert_ne!(turn.await.unwrap(), ApprovalDecision::Allow);
    mgr.end_session("owner", &live.id).await.unwrap();
}
