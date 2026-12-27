//! The network and the clock, each behind a small trait so that tests need neither.

use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::Trouble;

const LONGEST_ANSWER: u64 = 4 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(20);

/// What a service said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub status: u16,
    /// Null when it was not JSON.
    pub body: Value,
}

pub trait Wire: Send + Sync {
    /// Sends a form. The error is only for a service that did not answer.
    fn post(&self, address: &str, form: &[(&str, &str)]) -> Result<Said, Trouble>;
    fn get(&self, address: &str, token: Option<&str>) -> Result<Said, Trouble>;
}

pub trait Clock: Send + Sync {
    /// Seconds since 1970.
    fn now(&self) -> u64;
    fn sleep(&self, time: Duration);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The real network.
pub struct Web(ureq::Agent);

impl Default for Web {
    fn default() -> Self {
        // A token goes to the address that was asked and never to one that this names.
        Self(ureq::AgentBuilder::new().redirects(0).timeout(WAIT).build())
    }
}

impl Wire for Web {
    fn post(&self, address: &str, form: &[(&str, &str)]) -> Result<Said, Trouble> {
        said(self.0.post(address).set("Accept", "application/json").send_form(form))
    }

    fn get(&self, address: &str, token: Option<&str>) -> Result<Said, Trouble> {
        let ask = self.0.get(address).set("Accept", "application/json");
        said(match token {
            Some(token) => ask.set("Authorization", &format!("Bearer {token}")),
            None => ask,
        }
        .call())
    }
}

fn said(answer: Result<ureq::Response, ureq::Error>) -> Result<Said, Trouble> {
    let answer = match answer {
        Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer,
        Err(ureq::Error::Transport(_)) => return Err(Trouble::Away),
    };
    let status = answer.status();
    let mut body = Vec::new();
    answer.into_reader().take(LONGEST_ANSWER).read_to_end(&mut body).map_err(|_| Trouble::Away)?;
    Ok(Said { status, body: serde_json::from_slice(&body).unwrap_or_default() })
}
