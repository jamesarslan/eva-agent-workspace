use super::super::test_kit::*;
use super::*;

fn stop() -> Work {
    Work::SessionInterrupt { id: "ws_1".into() }
}

/// As the tool of an agent does it: with the database alone, on a runtime that ends with the tool.
async fn in_a_tool<T: Send + 'static>(db: &EvaDb, call: impl AsyncFnOnce(Computers) -> T + Send + 'static) -> T {
    let db = db.clone();
    let tool = move || tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(call(Computers::of(&db)));
    tokio::task::spawn_blocking(move || std::thread::spawn(tool).join().unwrap()).await.unwrap()
}

#[tokio::test]
async fn a_tool_with_only_the_database_reaches_the_sessions_of_this_computer() {
    let (_dir, st) = eva();
    let sessions = Arc::clone(st.work_sessions.as_ref().unwrap());
    let home = Handle::current().id();
    in_a_tool(&st.db, async move |computers| {
        let (here, runtime) = computers.here(true).unwrap();
        assert!(Arc::ptr_eq(&here.sessions, &sessions));
        assert_eq!(runtime.id(), home, "a session goes on after the tool");
        assert_eq!(computers.look_here(&Look::ScreenText { id: "s1".into() }).await.unwrap_err().code, "gone");
        assert_eq!(computers.work_here(&stop(), "demo").await.unwrap_err().code, "gone");
        assert_eq!(computers.work_here(&Work::SessionInterrupt { id: "../x".into() }, "demo").await.unwrap_err().code, "bad_request");
    })
    .await;
    let log = audit(&st);
    assert!(log.contains("demo other_eva_work do=session_interrupt session=ws_1 result=not done"), "{log}");
    assert!(!log.contains("another-eva"), "what an agent does here is not the work of another Eva: {log}");
}

#[tokio::test]
async fn sessions_that_are_gone_are_not_available_and_not_kept() {
    let (_dir, mut st) = eva();
    drop(st.work_sessions.take());
    let refused = Computers::of(&st.db).work_here(&stop(), "demo").await.unwrap_err();
    assert_eq!((refused.status.as_u16(), refused.code.as_str()), (503, Some("unavailable")));

    let dir = tempfile::tempdir().unwrap();
    let never = Computers::of(&EvaDb::open(dir.path().join("eva.db")).unwrap());
    assert_eq!(never.look_here(&Look::ScreenText { id: "s1".into() }).await.unwrap_err().code, "unavailable");
}
