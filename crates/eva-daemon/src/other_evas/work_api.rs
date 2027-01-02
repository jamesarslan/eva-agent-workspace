//! The web page starts work on another computer and steers it.
use super::*;
use crate::asking_off::owner_here;
use eva_machines::other_eva::work::Work;

pub(super) async fn work(
    State(f): State<Fleet>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<Work>, JsonRejection>,
) -> Response {
    let actor = match f.owner(&headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(Json(mut ask)) = body else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(e) => return e.into_response(),
    };
    // Keep the wire format relative to home, even when the owner pastes
    // Windows separators into the folder field. Work::ok still rejects a
    // drive, a share, an empty component or a traversal before anything goes out.
    if m.os == Some(eva_machines::RemoteOs::Windows) {
        if let Work::WorkOptions { below: Some(path) } | Work::SessionStart { folder: Some(path), .. } = &mut ask {
            let slash = path.replace('\\', "/");
            *path = slash.strip_prefix("~/").unwrap_or(&slash).trim_end_matches('/').into();
        }
    }
    // As in a chat, it counts for what the owner does at this computer, and not on a phone.
    let free = !f.computer && owner_here(&f.st.cfg, peer, &headers, &actor) && free::for_computer(&f.st.db, &m.target).is_some();
    let freely = if free { Freely::Yes { asked: true } } else { Freely::No };
    let computers = Computers { freely, ..f.computers };
    let done = computers.work(&m, &ask, &actor).await;
    // A session that was started belongs on the page, also when it is opened again a moment later.
    if done.is_ok() && matches!(ask, Work::SessionStart { .. } | Work::SessionContinue { .. }) {
        computers.look_again_soon(&m.target);
    }
    done.map_or_else(Refused::into_response, |done| fresh(json!(done)))
}
