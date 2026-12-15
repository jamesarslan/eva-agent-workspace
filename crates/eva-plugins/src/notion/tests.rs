use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;

const WORKSPACE: &str = "10000000-0000-4000-8000-000000000001";
const CONNECTION: &str = "20000000-0000-4000-8000-000000000002";
const PAGE: &str = "30000000-0000-4000-8000-000000000003";
const OTHER: &str = "40000000-0000-4000-8000-000000000004";

struct FakeNtn(Mutex<VecDeque<(Read<'static>, Value)>>);

impl Ntn for FakeNtn {
    fn get(&self, workspace: Option<&str>, read: Read<'_>, _: Instant) -> Option<Value> {
        assert_eq!(workspace, Some(WORKSPACE));
        let (expected, reply) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected CLI request");
        assert_eq!(read, expected);
        Some(reply)
    }
}

fn server(replies: Vec<(Read<'static>, Value)>) -> Page {
    Page {
        ntn: Box::new(FakeNtn(Mutex::new(replies.into()))),
        workspace: WORKSPACE.into(),
        connection: CONNECTION.into(),
        page: PAGE.into(),
    }
}

fn login() -> (Read<'static>, Value) {
    (
        Read::Identity,
        json!({"object":"user","id":CONNECTION,"type":"bot","bot":{"workspace_id":WORKSPACE,"workspace_name":"Demo"}}),
    )
}

fn metadata() -> (Read<'static>, Value) {
    (
        Read::Page(PAGE),
        json!({"object":"page","id":PAGE,"last_edited_time":"2026-03-11T00:00:00Z","properties":{
            "Title":{"type":"title","title":[{"type":"text","plain_text":"Demo"}]},
            "Other":{"type":"url","url":"https://example.com/hidden?signature=never"}
        }}),
    )
}

fn blocks(rows: Value) -> (Read<'static>, Value) {
    (
        Read::Children(PAGE),
        json!({"object":"list","results":rows,"has_more":true}),
    )
}

#[test]
fn notion_cli_rejects_mismatched_workspace_connection_or_redirected_page() {
    for bad in [
        json!({"object":"user","type":"bot","id":CONNECTION,"bot":{"workspace_id":OTHER}}),
        json!({"object":"user","type":"bot","id":OTHER,"bot":{"workspace_id":WORKSPACE}}),
        json!({"object":"user","type":"bot","id":CONNECTION}),
        json!({"object":"error","message":"secret diagnostic"}),
    ] {
        let changed = (Read::Identity, bad);
        assert_eq!(server(vec![changed.clone()]).verify(), Err(VERIFY));
        assert_eq!(
            server(vec![login(), metadata(), changed]).verify(),
            Err(VERIFY)
        );
    }
    let mut redirect = metadata();
    redirect.1["id"] = json!(OTHER);
    assert_eq!(server(vec![login(), redirect]).verify(), Err(SCOPE));
    let wrong = blocks(
        json!([{"object":"block","type":"paragraph","parent":{"type":"page_id","page_id":OTHER}}]),
    );
    assert_eq!(
        server(vec![login(), metadata(), wrong]).read(EXCERPT, &json!({})),
        Err(SCOPE)
    );
}

#[test]
fn notion_cli_accepts_no_arguments_and_omits_signed_urls_mentions_and_children() {
    let empty = server(vec![]);
    for args in [
        json!({"page_id":PAGE}),
        json!({"path":"v1/search"}),
        json!(null),
        json!([]),
    ] {
        assert_eq!(empty.read(EXCERPT, &args), Err(INVALID));
    }
    assert_eq!(empty.read("search", &json!({})), Err(INVALID));
    let summary = server(vec![login(), metadata(), login()])
        .read(SUMMARY, &json!({}))
        .unwrap();
    assert_eq!(
        summary,
        json!({"title":"Demo","last_edited_time":"2026-03-11T00:00:00+00:00"})
    );
    let row = |kind: &str, text: Value| json!({"object":"block","type":kind,"parent":{"type":"page_id","page_id":PAGE},kind:{"rich_text":text}});
    let rows = blocks(json!([
        row(
            "paragraph",
            json!([{"type":"text","plain_text":"A short note"}])
        ),
        row(
            "paragraph",
            json!([{"type":"text","plain_text":"hidden","href":"https://example.com/hidden?signature=never"}])
        ),
        row(
            "paragraph",
            json!([{"type":"text","plain_text":"https://example.com/hidden?X-Amz-Signature=never"}])
        ),
        row(
            "heading_1",
            json!([{"type":"text","plain_text":"nt"},{"type":"text","plain_text":"n_hidden"}])
        ),
        row(
            "paragraph",
            json!([{"type":"mention","plain_text":"hidden"}])
        ),
        row("child_page", json!([{"type":"text","plain_text":"hidden"}])),
        row("file", json!([{"type":"text","plain_text":"hidden"}])),
        row(
            "quote",
            json!([{"type":"text","plain_text":"x".repeat(900)}])
        ),
    ]));
    let page = server(vec![login(), metadata(), rows, login()]);
    assert_eq!(
        page.read(EXCERPT, &json!({})).unwrap(),
        json!({"excerpt":["A short note","x".repeat(240)],"has_more":true})
    );
}
