//! How long to wait for a server: for its first word, and before it is asked again.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::service::Service;

/// How long a service that does not show that its model thinks gets for its first word.
const UNSEEN_THINKING: Duration = Duration::from_secs(eva_router::DEFAULT_SILENCE_TIMEOUT_SECS);

/// How long the service at `url` may send nothing before its first word, when `usual` is the time
/// limit for each silent stretch. A model that thinks hard needs several minutes.
pub fn first_word_wait(url: &str, usual: Duration) -> Duration {
    if Service::of(url).thinks_unseen() { usual.max(UNSEEN_THINKING) } else { usual }
}

/// The extra time a server nearby gets to read a long request before its first word: one second for
/// each 128 bytes after the first 8 KiB, and as much for each of the other `readers` that it can be
/// reading for at the same time. Never more than 43 minutes, or a server that hangs would hold an
/// agent for hours. Saved connections in `eva-daemon` (`model_connections/limits.rs`) give the same.
pub fn reading_time(bytes: usize, readers: u32) -> Duration {
    let alone = (bytes.saturating_sub(8192) / 128) as u64;
    Duration::from_secs(alone.saturating_mul(readers.into()).min(43 * 60))
}

/// How long the server asked to be left alone, from the headers of its error.
pub fn asked_wait(response: &ureq::Response) -> Option<Duration> {
    let milliseconds = response.header("retry-after-ms").and_then(|value| value.trim().parse::<u64>().ok());
    if let Some(milliseconds) = milliseconds {
        return Some(Duration::from_millis(milliseconds));
    }
    retry_after(response.header("retry-after")?, SystemTime::now())
}

/// Reads a `Retry-After` value: seconds, or the time from which to try again.
fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<f64>() {
        return Duration::try_from_secs_f64(seconds).ok();
    }
    let at = UNIX_EPOCH + Duration::from_secs(http_date(value)?);
    Some(at.duration_since(now).unwrap_or_default())
}

/// Seconds since 1970 for a date such as `Wed, 21 Oct 2015 07:28:00 GMT`.
fn http_date(value: &str) -> Option<u64> {
    let (_, date) = value.split_once(", ")?;
    let [day, month, year, time, "GMT"] = date.split(' ').collect::<Vec<_>>()[..] else { return None };
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = months.iter().position(|name| *name == month)? as u64 + 1;
    let (day, year): (u64, u64) = (day.parse().ok()?, year.parse().ok()?);
    if !(1..=31).contains(&day) || !(1970..=9999).contains(&year) {
        return None;
    }
    let mut clock = time.split(':').map(|part| part.parse::<u64>().ok().filter(|n| *n < 61));
    let (hours, minutes, seconds) = (clock.next()??, clock.next()??, clock.next()??);
    // Count the years from March, so that a leap day is the last day of its year.
    let (year, month) = if month < 3 { (year - 1, month + 9) } else { (year, month - 3) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    let days = days.checked_sub(719_468)?;
    Some(days * 86_400 + hours * 3600 + minutes * 60 + seconds)
}

/// The wait that a server names in the body of its error and not in a header.
pub(super) fn wait_in_body(body: &str) -> Option<Duration> {
    let value: Value = serde_json::from_str(body).ok()?;
    let value = value.get(0).unwrap_or(&value);
    wait_in_error(&value["error"]).or_else(|| wait_in_error(value))
}

/// The same for an error that is read already.
pub(super) fn wait_in_error(error: &Value) -> Option<Duration> {
    let seconds = [&error["metadata"], error].into_iter().find_map(|at| {
        ["retry_after_seconds", "retry_after"].iter().find_map(|name| at[*name].as_f64())
    });
    seconds.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()).or_else(|| retry_delay(error))
}

/// The wait in the body of a Google error, such as `"retryDelay": "34s"`.
pub fn google_retry_delay(body: &str) -> Option<Duration> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error").or_else(|| value.get(0)?.get("error"))?;
    retry_delay(error)
}

fn retry_delay(error: &Value) -> Option<Duration> {
    let delay = error["details"].as_array()?.iter().find_map(|detail| detail["retryDelay"].as_str())?;
    Duration::try_from_secs_f64(delay.strip_suffix('s')?.parse().ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_request_gets_a_bounded_reading_time() {
        assert_eq!(reading_time(8192, 1), Duration::ZERO);
        assert_eq!(reading_time(8192 + 1280, 1), Duration::from_secs(10));
        assert_eq!(reading_time(8192 + 1280, 4), Duration::from_secs(40), "it reads for three others too");
        for readers in [1, 8] {
            assert_eq!(reading_time(usize::MAX, readers), Duration::from_secs(43 * 60), "{readers}");
        }
    }

    #[test]
    fn retry_after_is_read_as_seconds_or_as_a_date() {
        let now = UNIX_EPOCH + Duration::from_secs(1_445_412_470);
        for (value, wait) in [
            ("7", Some(7.0)),
            (" 1.5 ", Some(1.5)),
            ("Wed, 21 Oct 2015 07:28:00 GMT", Some(10.0)),
            ("Wed, 21 Oct 2015 07:27:00 GMT", Some(0.0)),
            ("Thu, 29 Feb 2024 12:00:00 GMT", Some(1_709_208_000.0 - 1_445_412_470.0)),
            ("-1", None),
            ("NaN", None),
            ("soon", None),
            ("", None),
        ] {
            assert_eq!(retry_after(value, now), wait.map(Duration::from_secs_f64), "{value:?}");
        }
    }

    #[test]
    fn some_servers_state_the_wait_only_in_the_body() {
        let wait = |body: &str| wait_in_body(body).map(|wait| wait.as_secs_f64());
        assert_eq!(wait(r#"{"error":{"message":"slow down","metadata":{"retry_after_seconds":3}}}"#), Some(3.0));
        assert_eq!(wait(r#"{"error":{"retry_after":1.5}}"#), Some(1.5));
        assert_eq!(wait(r#"{"retry_after":2}"#), Some(2.0));
        assert_eq!(wait(r#"{"error":{"details":[{"retryDelay":"34s"}]}}"#), Some(34.0));
        assert_eq!([r#"{"error":{"retry_after":-1}}"#, r#"{"error":"busy"}"#, "busy"].map(wait), [None; 3]);
    }

    #[test]
    fn google_states_its_wait_in_the_error() {
        let error = r#"{"error":{"code":429,"details":[{"reason":"demo"},{"retryDelay":"34.5s"}]}}"#;
        assert_eq!(google_retry_delay(error), Some(Duration::from_secs_f64(34.5)));
        assert_eq!(google_retry_delay(&format!("[{error}]")), Some(Duration::from_secs_f64(34.5)));
        assert_eq!(google_retry_delay(r#"{"error":{"code":429}}"#), None);
        assert_eq!(google_retry_delay("busy"), None);
    }
}
