//! Requests of Eva Native to Anthropic and OpenAI through the services' own interfaces. As with every
//! other request the relay adds the key, and lets nothing of the service's own words through but the
//! answer of the model.
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use eva_model_api::relay::{event, pass, refusal, Event, Passed};
use eva_model_api::Service;
use tokio::sync::mpsc;

use super::relay::{Route, RESPONSE};
use super::{
    limits, native, send_once, server_error, timed_out, transport_io, ChatFailure, ChatResult, Provider, Result, Revision, MISSING,
    SERVER_AWAY, SERVER_SILENT, SERVER_TIMEOUT,
};

/// The last event of OpenAI repeats the whole answer.
const MAX_LINE: u64 = 16 * 1024 * 1024;
const MAX_REPLY: u64 = 64 * 1024 * 1024;

/// PDFs and pictures go along as text, which makes them a third larger.
pub(super) fn limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(64 * 1024 * 1024)
}

pub(super) struct OwnCall {
    pub service: Service,
    passed: Passed,
}

impl OwnCall {
    /// `None` when the account is not at this service, or the request is not one of Eva Native.
    pub(super) fn of(service: Service, revision: &Revision, raw: &[u8]) -> Option<Self> {
        let saved = revision.shared.as_ref().filter(|saved| saved.provider == "openai_compat" && !saved.keyless)?;
        (Service::at(&saved.api_base()) == Some(service)).then_some(())?;
        Some(Self { service, passed: pass(service, &saved.model, raw)? })
    }

    pub(super) fn send(self, revision: &Revision, provider: &dyn Provider, key: &str) -> ChatResult {
        let saved = revision.shared.as_ref().filter(|saved| saved.supported()).ok_or(MISSING)?;
        let headers = self.service.headers(key, self.passed.binds);
        let post = provider.own_address(saved, self.service)
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream");
        let post = headers.iter().fold(post, |post, (name, value)| post.set(name, value));
        accept(self.service, eva_harness::sent(|| send_once(post, self.passed.body)))
    }
}

/// The request to a service itself, without its headers. This address comes from the saved account,
/// and only the two that [`Service::at`] knows can get here.
pub(super) fn address(saved: &crate::local::SharedProviderRecord, service: Service) -> ureq::Request {
    limits::streaming(limits::silence(saved, 0))
        .try_proxy_from_env(false)
        .https_only(true)
        .build()
        .post(&format!("{}{}", saved.api_base(), service.path()))
}

fn accept(service: Service, reply: std::result::Result<ureq::Response, ureq::Error>) -> ChatResult {
    let (code, response) = match reply {
        Ok(response) if response.status() == 200 => return Ok(response),
        Err(ureq::Error::Status(code, response)) => (code, response),
        Err(ureq::Error::Transport(t)) if transport_io(&t).is_some_and(timed_out) => return Err(SERVER_TIMEOUT.into()),
        Err(ureq::Error::Transport(t)) if matches!(t.kind(), ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Dns) => {
            return Err(ChatFailure { retry: Some(StatusCode::BAD_GATEWAY), ..SERVER_AWAY.into() });
        }
        _ => return Err(SERVER_SILENT.into()),
    };
    // The client waits as long as the service asks for, or tells the person at once.
    let wait = eva_harness::model::asked_wait(&response);
    let mut body = Vec::new();
    let _ = response.into_reader().take(65536).read_to_end(&mut body);
    let body = String::from_utf8_lossy(&body);
    // 413 is about the bytes of its files, and not about the window of the model.
    if code != 413 && native::too_long(code, &body) {
        return Err(ChatFailure { retry: Some(StatusCode::BAD_REQUEST), ..native::TOO_LONG.into() });
    }
    if let Some((message, helps)) = refusal(service, code, &body) {
        return Err(ChatFailure { retry: helps.then_some(StatusCode::BAD_REQUEST), ..message.into() });
    }
    let busy = matches!(code, 408 | 429 | 500 | 502..=504 | 529);
    Err(ChatFailure { message: server_error(code), retry: StatusCode::from_u16(code).ok().filter(|_| busy), wait })
}

/// Passes the answer on. One that breaks off just ends here: the client sees that it is not complete,
/// and knows whether it may ask again.
pub(super) fn forward(route: &Route, epoch: u64, service: Service, r: ureq::Response, tx: &mpsc::Sender<std::io::Result<Bytes>>) -> Result<()> {
    if r.content_type() != "text/event-stream" {
        return Err(RESPONSE);
    }
    let mut reader = BufReader::new(r.into_reader().take(MAX_REPLY));
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line);
        route.check(epoch)?;
        if tx.is_closed() {
            return Ok(());
        }
        let broken = match &read {
            Err(e) if timed_out(e.kind()) => Some(SERVER_TIMEOUT),
            Err(_) => Some(RESPONSE),
            Ok(0) => Some(RESPONSE),
            Ok(_) if line.last() != Some(&b'\n') => Some(RESPONSE),
            Ok(_) => None,
        };
        if let Some(message) = broken {
            route.unwell(epoch, message);
            return Ok(());
        }
        let text = std::str::from_utf8(&line).map_err(|_| RESPONSE)?.trim();
        let Some(data) = text.strip_prefix("data:").map(str::trim).filter(|data| !data.is_empty()) else {
            // A comment is a sign of life while the model thinks. Its text stays here.
            if text.starts_with(':') && tx.blocking_send(Ok(Bytes::from_static(b":\n\n"))).is_err() {
                return Ok(());
            }
            continue;
        };
        let event = event(service, data).ok_or(RESPONSE)?;
        let data = match &event {
            Event::Broken { told, .. } => told,
            _ => data,
        };
        match event {
            Event::Broken { account: Some(message), .. } => {
                route.fail(epoch, message);
            }
            Event::Broken { status, .. } => route.unwell(epoch, status.map_or(RESPONSE, server_error)),
            Event::Last => route.answered(),
            Event::GoesOn => {}
        }
        let ends = !matches!(event, Event::GoesOn);
        if tx.blocking_send(Ok(Bytes::from(format!("data: {data}\n\n")))).is_err() || ends {
            return Ok(());
        }
    }
}

/// `Retry-After` for a client of the relay, in whole seconds.
pub(super) fn seconds(wait: Duration) -> String {
    wait.as_millis().div_ceil(1_000).to_string()
}
