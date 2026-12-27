//! `eva route`: who does the work for new runs, and Eva's first pick; plus the connection to the
//! running Eva that `eva route` and `eva lanes order|use|skip|unskip` share.
//!
//! ```text
//! eva route                          show who does the work for new runs, and the agents installed
//! eva route default | agy-only       change it
//! eva route --first-pick <agent>     Eva's first pick when she chooses
//! eva route --first-pick file        go back to the file's value
//! ```
//!
//! The commands themselves live in `eva-control` (shared with `wb route` and `wb order`). They ask
//! the running daemon over the owner-only local socket when it is there, else over HTTP with this
//! install's token; the token is never printed.

use std::cell::OnceCell;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use eva_control::{Api, CallError, Io, OrderCommand, Prog, RouteArgs};
use serde_json::Value;

use crate::by_window::ByWindow;
use crate::daemon_client::{DaemonClient, DaemonError};
use crate::project_cmd::{local_socket_path, socket_request};

/// Local socket when it answers, else HTTP with this install's token.
pub(crate) struct EvaApi {
    socket: Option<PathBuf>,
    client: OnceCell<Result<DaemonClient, DaemonError>>,
}

impl EvaApi {
    pub(crate) fn connect() -> Self {
        Self {
            socket: local_socket_path(),
            client: OnceCell::new(),
        }
    }
}

fn call_error(e: &DaemonError) -> CallError {
    match e {
        DaemonError::NotRunning(msg) => CallError::NotRunning(msg.clone()),
        other => CallError::Failed(other.user_message()),
    }
}

impl Api for EvaApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), CallError> {
        if let Some(sock) = &self.socket {
            if let Ok((status, text)) = socket_request(sock, method, path, body) {
                return Ok((status, serde_json::from_str(text.trim()).unwrap_or(Value::Null)));
            }
        }
        let client = match self.client.get_or_init(DaemonClient::connect_local) {
            Ok(c) => c,
            Err(e) => return Err(call_error(e)),
        };
        client
            .request_value(method, path, body)
            .map_err(|e| call_error(&e))
    }
}

/// What new chats start with, as the running Eva says it. Nothing without a running Eva or a model.
pub(crate) fn what_answers() -> Option<String> {
    let (status, order) = EvaApi::connect().call("GET", eva_control::ORDER_PATH, None).ok()?;
    (status == 200).then(|| eva_control::chats_line(&order)).flatten()
}

fn finish(code: io::Result<u8>, out: &mut dyn Write) -> io::Result<ExitCode> {
    let code = code?;
    out.flush()?;
    Ok(ExitCode::from(code))
}

/// `eva route ...`. `started_by_eva`: started by Eva or one of its workers (may look, not change).
pub(crate) fn run_route(args: RouteArgs, json: bool, started_by_eva: bool) -> io::Result<ExitCode> {
    let api = EvaApi::connect();
    let mut out = ByWindow::new(io::stdout().lock());
    let mut err = io::stderr();
    let code = eva_control::run_route(
        &api,
        args,
        Prog::Eva,
        started_by_eva,
        &mut Io {
            out: &mut out,
            err: &mut err,
            json,
        },
    );
    finish(code, &mut out)
}

/// `eva lanes order|use|skip|unskip`: the order the running Eva uses (no restart).
pub(crate) fn run_order(cmd: OrderCommand, json: bool) -> io::Result<ExitCode> {
    let api = EvaApi::connect();
    let mut out = ByWindow::new(io::stdout().lock());
    let mut err = io::stderr();
    let code = eva_control::run_order(
        &api,
        cmd,
        Prog::Eva,
        &mut Io {
            out: &mut out,
            err: &mut err,
            json,
        },
    );
    finish(code, &mut out)
}
