//! Model-hub revision inspection (`hub_revision`, `same_file`, and failure sentences).

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::download::{percent_encode, DownloadError, DEFAULT_HUB};
use crate::http::{HttpClient, HttpError, HubToken, UreqHttpClient};
use crate::parse;

/// Read timeout for hub revision metadata requests (matches reference `timeout=(10, 30)`).
pub const HUB_REVISION_TIMEOUT: Duration = Duration::from_secs(30);

/// Metadata for one file listed in a hub repository revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubFileInfo {
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub blob: Option<String>,
}

/// Snapshot of one hub repository revision (or its head when no revision was requested).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubRevision {
    pub commit: String,
    pub files: BTreeMap<String, HubFileInfo>,
    pub licence: String,
}

/// Format a one-sentence refusal for a non-200 hub listing response.
pub(crate) fn hub_failure(status: u16, repo: &str, revision: Option<&str>) -> String {
    let where_str = match revision.filter(|r| !r.is_empty()) {
        Some(rev) => {
            let short: String = rev.chars().take(12).collect();
            format!("{repo} at revision {short}")
        }
        None => repo.to_string(),
    };
    if status == 401 || status == 403 {
        format!(
            "Hugging Face refused to list {where_str}; sign in with the Hugging Face CLI if the repository is gated, then check again."
        )
    } else if status == 404 {
        format!(
            "Hugging Face no longer lists {where_str}, so its catalog entries need a new source."
        )
    } else {
        format!(
            "Hugging Face answered with HTTP {status} for {where_str}; check again in a few minutes."
        )
    }
}

/// Fetch one revision of a model repository (its head when `revision` is `None`) using the
/// default `ureq` client and [`DEFAULT_HUB`].
pub fn hub_revision(
    repo: &str,
    revision: Option<&str>,
    token: Option<&HubToken>,
) -> Result<HubRevision, DownloadError> {
    let client = UreqHttpClient::new();
    hub_revision_with(repo, revision, token, DEFAULT_HUB, &client)
}

/// Fetch one revision of a model repository using an explicit hub base URL and [`HttpClient`].
pub fn hub_revision_with(
    repo: &str,
    revision: Option<&str>,
    token: Option<&HubToken>,
    hub_base: &str,
    client: &dyn HttpClient,
) -> Result<HubRevision, DownloadError> {
    let base = hub_base.trim_end_matches('/');
    let mut url = format!("{base}/api/models/{repo}");
    if let Some(rev) = revision.filter(|r| !r.is_empty()) {
        url.push_str("/revision/");
        url.push_str(&percent_encode(rev, false));
    }
    url.push_str("?blobs=true");

    let mut headers = Vec::new();
    if let Some(auth) = token.and_then(HubToken::authorization_header) {
        headers.push(auth);
    }

    let mut stream = match client.get(&url, &headers, HUB_REVISION_TIMEOUT) {
        Ok(stream) => stream,
        Err(HttpError::InsecureUrl { detail }) => {
            return Err(DownloadError::InsecureUrl { detail });
        }
        Err(_) => {
            return Err(DownloadError::HubFailure {
                message: format!(
                    "Hugging Face did not answer for {repo}; check your connection, then check again."
                ),
            });
        }
    };

    if stream.status != 200 {
        return Err(DownloadError::HubFailure {
            message: hub_failure(stream.status, repo, revision),
        });
    }

    let unreadable = || DownloadError::HubFailure {
        message: format!(
            "Hugging Face sent an answer for {repo} that Eva cannot read; check again later."
        ),
    };

    let mut body = String::new();
    stream
        .body
        .read_to_string(&mut body)
        .map_err(|_| unreadable())?;

    let data: Value = serde_json::from_str(&body).map_err(|_| unreadable())?;
    let Some(obj) = data.as_object() else {
        return Err(unreadable());
    };
    let Some(commit) = obj.get("sha").and_then(Value::as_str) else {
        return Err(unreadable());
    };
    if !parse::is_revision(commit) {
        return Err(unreadable());
    }
    let Some(siblings) = obj.get("siblings").and_then(Value::as_array) else {
        return Err(unreadable());
    };

    let mut files = BTreeMap::new();
    for sibling in siblings {
        let Some(entry) = sibling.as_object() else {
            return Err(unreadable());
        };
        let Some(name) = entry.get("rfilename").and_then(Value::as_str) else {
            return Err(unreadable());
        };
        let sha256 = entry
            .get("lfs")
            .and_then(Value::as_object)
            .and_then(|lfs| lfs.get("sha256"))
            .and_then(Value::as_str)
            .filter(|digest| !digest.is_empty())
            .map(|digest| digest.to_ascii_lowercase());
        let bytes = entry.get("size").and_then(Value::as_u64);
        let blob = entry
            .get("blobId")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        files.insert(name.to_string(), HubFileInfo { bytes, sha256, blob });
    }

    let licence = obj
        .get("cardData")
        .and_then(Value::as_object)
        .and_then(|card| card.get("license"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    Ok(HubRevision {
        commit: commit.to_string(),
        files,
        licence,
    })
}

/// Returns `true` when two hub file listings describe the same bytes and digest (or blob id).
pub fn same_file(old: &HubFileInfo, new: &HubFileInfo) -> bool {
    if old.bytes != new.bytes {
        return false;
    }
    if let (Some(a), Some(b)) = (&old.sha256, &new.sha256) {
        if !a.is_empty() && !b.is_empty() {
            return a == b;
        }
    }
    matches!((&old.blob, &new.blob), (Some(a), Some(b)) if !a.is_empty() && a == b)
}
