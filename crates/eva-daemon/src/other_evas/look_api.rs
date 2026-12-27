//! The web page and the terminal look at the sessions of another computer.
use super::*;
use eva_machines::other_eva::look::Look;

pub(super) async fn look(
    State(f): State<Fleet>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<Look>, JsonRejection>,
) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let Ok(Json(ask)) = body else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let m = match f.computers.saved(&name) {
        Ok(m) => m,
        Err(e) => return e.into_response(),
    };
    f.computers.look(&m, &ask).await.map_or_else(Refused::into_response, |found| fresh(json!(found)))
}
