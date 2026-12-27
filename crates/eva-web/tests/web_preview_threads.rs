#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewHandle, PreviewServer};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const LIST: &str = "/api/dots/eva/threads";
const MAIN: &str = "/api/dots/eva/threads/th-main";
const WEB: &str = "/api/local/projects/p_web";
const BOX_KIT: &str = include_str!("fixtures/message-box-common.js");

fn preview() -> PreviewHandle {
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).unwrap();
    handle
}

fn request(addr: SocketAddr, method: &str, path: &str, body: &str, status: u16) -> Value {
    let mut socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(socket, "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut raw = String::new();
    socket.read_to_string(&mut raw).unwrap();
    let (headers, text) = raw.split_once("\r\n\r\n").unwrap();
    let result: Value = serde_json::from_str(text).unwrap();
    assert_eq!(
        headers
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap(),
        status,
        "{method} {path}: {result}"
    );
    result
}

#[test]
fn preview_moves_and_renames_keep_identity_history_order_and_counts() {
    let server = preview();
    let addr = server.addr();
    let get = |path: &str| request(addr, "GET", path, "", 200);
    let history = "/api/dots/eva/messages?thread_id=th-morning";
    let before = get(LIST);
    let messages = get(history);
    assert!(!messages["messages"].as_array().unwrap().is_empty());
    assert_eq!(get(&format!("{LIST}?limit=1"))["has_more"], true);
    let title = "ä".repeat(90);
    let change = json!({"title":format!("  Notes\n{title}  "), "project_id":" p_web "});
    let reply = request(
        addr,
        "PATCH",
        "/api/dots/eva/threads/th-morning",
        &change.to_string(),
        200,
    );
    assert_eq!(reply["title"], format!("Notes {}", "ä".repeat(74)));
    assert_eq!(reply["project_id"], "p_web");
    assert_eq!(reply["thread"], get(LIST)["threads"][1]);
    assert_eq!(reply["updated_at"], before["threads"][1]["updated_at"]);
    assert_eq!(reply["created_at"], before["threads"][1]["created_at"]);
    assert_eq!(get(history), messages);
    let project = &get(WEB)["project"];
    assert_eq!(project["chats"], 1);
    assert_eq!(project["last_chat_at"], reply["updated_at"]);
    let list = get("/api/local/projects");
    assert_eq!(&list["projects"][0], project);
    let updated = request(
        addr,
        "PATCH",
        WEB,
        r#"{"name":"  New\nsite  ","shown":false,"sandbox_enabled":true}"#,
        200,
    );
    assert_eq!(updated, get(WEB));
    assert_eq!(updated["project"]["name"], "New site");
    assert_eq!(updated["project"]["sandbox_enabled"], true);
    assert_eq!(updated["project"]["chats"], 1);
    assert_eq!(
        get("/api/local/projects")["projects"]
            .as_array()
            .unwrap()
            .last(),
        Some(&updated["project"])
    );

    let detached = request(
        addr,
        "PATCH",
        "/api/dots/eva/threads/th-morning",
        r#"{"title":null,"project_id":" "}"#,
        200,
    );
    assert!(detached["project_id"].is_null());
    assert_eq!(detached["title"], reply["title"]);
    assert_eq!(get(WEB)["project"]["chats"], 0);
    let created = request(
        addr,
        "POST",
        LIST,
        r#"{"title":"Another","project_id":"p_web"}"#,
        200,
    );
    let moved = request(addr, "PATCH", MAIN, r#"{"project_id":"p_web"}"#, 200);
    assert_eq!(moved["title"], before["threads"][0]["title"]);
    assert_eq!(get(WEB)["project"]["chats"], 2);
    let deleted = request(addr, "DELETE", WEB, "", 200);
    assert_eq!(deleted, json!({"removed":true,"chats_kept":2}));
    let after = get(LIST);
    let rows = after["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|t| t["project_id"].is_null()));
    assert_eq!(rows[0]["id"], created["thread"]["id"]);
    assert_eq!(get(history), messages);
}

#[test]
fn preview_rejects_bad_edits_without_partial_changes() {
    let server = preview();
    let addr = server.addr();
    let list = request(addr, "GET", LIST, "", 200);
    let project = request(addr, "GET", WEB, "", 200);
    for (path, body, status, code) in [
        (MAIN, "{", 400, "bad_request"),
        (MAIN, "[]", 400, "bad_request"),
        (MAIN, "{}", 400, "bad_request"),
        (MAIN, r#"{"title":null}"#, 400, "bad_request"),
        (
            MAIN,
            r#"{"title":" \n  ","project_id":"p_web"}"#,
            400,
            "empty_title",
        ),
        (
            MAIN,
            r#"{"title":1,"project_id":"p_web"}"#,
            400,
            "bad_request",
        ),
        (
            MAIN,
            r#"{"title":"Oops","project_id":false}"#,
            400,
            "bad_request",
        ),
        (
            MAIN,
            r#"{"title":"Oops","project_id":"p_unknown"}"#,
            404,
            "no_such_project",
        ),
        (
            "/api/dots/scout/threads/th-main",
            r#"{"title":"Oops"}"#,
            404,
            "no_such_thread",
        ),
        (
            "/api/dots/eva/threads/nope",
            r#"{"project_id":"p_web"}"#,
            404,
            "no_such_thread",
        ),
        (
            WEB,
            r#"{"name":"Oops","shown":false,"sandbox_enabled":1}"#,
            400,
            "bad_request",
        ),
        (WEB, r#"{"name":"  ","shown":false}"#, 400, "empty_name"),
        (
            WEB,
            r#"{"shown":"no","sandbox_enabled":true}"#,
            400,
            "bad_request",
        ),
    ] {
        let reply = request(addr, "PATCH", path, body, status);
        assert_eq!(reply["code"], code);
        assert_eq!(request(addr, "GET", LIST, "", 200), list);
        assert_eq!(request(addr, "GET", WEB, "", 200), project);
    }
    for (body, status) in [
        (r#"{"project_id":"missing"}"#, 404),
        (r#"{"project_id":12}"#, 400),
    ] {
        request(addr, "POST", LIST, body, status);
    }
    let projects = "/api/local/projects";
    let initial = request(addr, "GET", projects, "", 200);
    for (body, code) in [
        (
            r#"{"folder":"/home/user/notes","machine":"gpu-box"}"#,
            "paired_folder",
        ),
        (r#"{"folder":"gpu-box:/home/user/notes"}"#, "paired_folder"),
        (
            r#"{"folder":"/home/user/notes","sandbox_enabled":"false"}"#,
            "bad_request",
        ),
        (
            r#"{"folder":"/home/user/notes","create_child":false}"#,
            "bad_request",
        ),
    ] {
        assert_eq!(request(addr, "POST", projects, body, 400)["code"], code);
        assert_eq!(request(addr, "GET", projects, "", 200), initial);
    }
    assert_eq!(request(addr, "GET", LIST, "", 200), list);
}

#[test]
fn preview_existing_chat_moves_renames_cancels_and_survives_reload() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping preview chat edits. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = preview();
        let addr = handle.addr();
        let url = format!("http://{addr}/#/");
        let new = request(
            addr,
            "POST",
            "/api/local/projects",
            r#"{"folder":"/home/user/dev/api-service","name":"API sample"}"#,
            201,
        );
        assert_eq!(new["project"]["id"], "p_new1");
        session.open_and_wait(&url,width,height,dark,
            "!!document.querySelector('#chat-actions-btn') && !!document.querySelector('#chat-composer-project:enabled')",
            "existing preview chat",DEFAULT_STATE_WAIT_TIMEOUT).unwrap();

        let edits = session.eval_promise(&format!("{BOX_KIT}\n{}", r##"(async()=>{
            const q = s=>document.querySelector(s);
            const wait = async (probe,why)=>{
                const until=performance.now()+8000;
                while(!probe()){
                    if(performance.now()>until)throw new Error(why);
                    await new Promise(resolve=>requestAnimationFrame(resolve));
                }
            };
            const input=(field,value,event="input")=>{
                field.value=value;
                field.dispatchEvent(new Event(event,{bubbles:true}));
            };
            const send=window.fetch.bind(window);
            const edits=[], errors=[];
            window.fetch=async (target,init={})=>{
                const url=new URL(target.url||target,location.href);
                const method=init.method||target.method||"GET";
                if(url.origin!==location.origin)throw Error("unexpected external request");
                if(method==="PATCH" && url.pathname==="/api/dots/eva/threads/th-main"){
                    edits.push(JSON.parse(init.body));
                }else if(!["GET","HEAD"].includes(method)){
                    errors.push(method+" "+url.pathname);
                    return Response.json({error:"Unexpected write"},{status:409});
                }
                const res=await send(target,init);
                if(!res.ok)errors.push([url.pathname,res.status]);
                return res;
            };
            const actions=async()=>{q("#chat-actions-btn").click();
                [...document.querySelectorAll(".menu-item")].find(b=>b.textContent.trim()==="Rename…").click();
                await wait(()=>q("#project-dialog[open] #chat-rename"),"options of the chat");};
            input(q("#chat-input"),"Unsent draft");
            await actions();
            input(q("#chat-rename"),"Cancelled edit");
            input(q("#chat-move"),"p_web","change");
            q('#project-dialog [aria-label="Close"]').click();
            if(boxKit.value("chat-composer-project")||edits.length)throw Error("Cancel changed the thread");
            await boxKit.pick("chat-composer-project","p_new1");
            await wait(()=>boxKit.text("chat-composer-project")==="API sample","composer move");
            const opener=q("#chat-actions-btn");
            await actions();
            if(q("#chat-rename").value!=="General"||q("#chat-move").value!=="p_new1")throw Error("wrong chat");
            input(q("#chat-rename"),"Demo review");
            q("#chat-rename").form.requestSubmit();
            await wait(()=>!q("#project-dialog[open]")&&!opener.isConnected,"rename readback");
            await actions();
            if(q("#chat-rename").value!=="Demo review")throw Error("name not saved");
            input(q("#chat-move"),"p_web","change");
            q("#chat-move").form.requestSubmit();
            await wait(()=>boxKit.text("chat-composer-project")==="web-app","dialog move");
            return {edits,errors,draft:q("#chat-input").value};
        })()"##),deadline,"edit existing preview chat").unwrap();
        assert_eq!(
            edits,
            json!({"edits":[{"project_id":"p_new1"},{"title":"Demo review"},{"project_id":"p_web"}],
            "errors":[], "draft":"Unsent draft"}),
            "{width} x {height}"
        );
        let after = request(addr, "GET", LIST, "", 200);
        assert_eq!(after["threads"].as_array().unwrap().len(), 2);
        assert_eq!(after["threads"][0]["id"], "th-main");
        assert_eq!(after["threads"][0]["title"], "Demo review");
        assert_eq!(after["threads"][0]["project_id"], "p_web");

        session.open_and_wait(&url,width,height,dark,
            "document.querySelector('#chat-composer-project')?.dataset.value==='p_web' && document.querySelector('#chat-composer-project').textContent.trim()==='web-app'",
            "moved chat after clearing browser storage",DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let reloaded=session.eval_promise(&format!("{BOX_KIT}\n{}", r##"(async()=>{
            await boxKit.open("chat-composer-project");
            const folder=boxKit.row("chat-composer-project","p_web").textContent.replace("web-app","").trim();
            await boxKit.close("chat-composer-project");
            document.querySelector("#chat-actions-btn").click();
            [...document.querySelectorAll(".menu-item")].find(b=>b.textContent.trim()==="Rename…").click();
            while (!document.querySelector("#project-dialog[open] #chat-rename")) await new Promise(requestAnimationFrame);
            return [document.querySelector("#chat-rename").value,folder];
        })()"##),deadline,"saved preview thread name and folder").unwrap();
        assert_eq!(reloaded, json!(["Demo review", "/home/user/dev/web-app"]));
    }
}
