//! GitHub release lookup (`pick`, `newest_assets`) and `updates.json` persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

use crate::assets::{Asset, LLAMA_REPO, STRATA_REPO};
use crate::error::EngineError;
use crate::host::{Backend, EngineHost, System};

const RELEASE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Return `true` when `s` is non-empty and contains only `[A-Za-z0-9._-]`.
pub fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_llama_prerelease_tag(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix('b') else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

fn is_sha256_digest(s: &str) -> bool {
    let Some(hex) = s.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Pick the matching asset filename(s) from a GitHub release asset list.
pub fn pick(
    repo: &str,
    tag: &str,
    backend: Backend,
    system: System,
    names: &[&str],
) -> Vec<String> {
    let set: BTreeSet<&str> = names.iter().copied().collect();

    if repo == STRATA_REPO {
        if backend != Backend::Cuda || system == System::Macos {
            return Vec::new();
        }
        let tail = format!("{}-x86_64-cuda-cuda13.tar.gz", system.as_str());
        return set
            .iter()
            .copied()
            .filter(|n| n.starts_with("strata-inkling-") && n.ends_with(&tail))
            .take(1)
            .map(String::from)
            .collect();
    }

    if backend == Backend::Cuda && matches!(system, System::Windows | System::Linux) {
        let (head, tail) = match system {
            System::Windows => (format!("llama-{tag}-bin-win-cuda-13."), "-x64.zip"),
            System::Linux => (format!("llama-{tag}-bin-ubuntu-cuda-13."), "-x64.tar.gz"),
            System::Macos => unreachable!(),
        };

        let best = set
            .iter()
            .copied()
            .filter_map(|n| {
                let rest = n.strip_prefix(&head)?.strip_suffix(tail)?;
                if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let minor: u64 = rest.parse().ok()?;
                Some((minor, rest, n))
            })
            .max_by_key(|(minor, _, _)| *minor);

        let Some((_, minor_str, engine_name)) = best else {
            return Vec::new();
        };

        let cudart_name = match system {
            System::Windows => format!("cudart-llama-bin-win-cuda-13.{minor_str}-x64.zip"),
            System::Linux => {
                format!("cudart-llama-{tag}-bin-ubuntu-cuda-13.{minor_str}-x64.tar.gz")
            }
            System::Macos => unreachable!(),
        };

        if set.contains(engine_name) && set.contains(cudart_name.as_str()) {
            return vec![engine_name.to_string(), cudart_name];
        }
        return Vec::new();
    }

    let single = match (system, backend) {
        (System::Macos, Backend::Metal) => format!("llama-{tag}-bin-macos-arm64.tar.gz"),
        (System::Windows, Backend::Vulkan) => format!("llama-{tag}-bin-win-vulkan-x64.zip"),
        (System::Windows, Backend::Cpu) => format!("llama-{tag}-bin-win-cpu-x64.zip"),
        (System::Linux, Backend::Vulkan) => format!("llama-{tag}-bin-ubuntu-vulkan-x64.tar.gz"),
        (System::Linux, Backend::Cpu) => format!("llama-{tag}-bin-ubuntu-x64.tar.gz"),
        _ => return Vec::new(),
    };

    if set.contains(single.as_str()) {
        vec![single]
    } else {
        Vec::new()
    }
}

/// Query GitHub releases for the newest compatible mainline `llama.cpp` (and optional Strata)
/// assets, validating release metadata, digests, and integer sizes.
pub fn newest_assets(
    host: &dyn EngineHost,
    backend: Backend,
    system: System,
    strata: bool,
) -> Result<(Vec<Asset>, BTreeMap<String, String>), EngineError> {
    let mut repos = vec![LLAMA_REPO];
    if strata {
        repos.push(STRATA_REPO);
    }

    let mut assets = Vec::new();
    let mut tags = BTreeMap::new();
    let client = host.http_client();

    for repo in repos {
        let lookup_err = || {
            EngineError::Network(format!(
                "Could not look up {repo} releases on GitHub; check your connection and try Update again, or keep the Tested engine."
            ))
        };

        let url = format!("https://api.github.com/repos/{repo}/releases?per_page=15");
        let mut stream = client
            .get(&url, &[], RELEASE_LOOKUP_TIMEOUT)
            .map_err(|_| lookup_err())?;

        if stream.status == 403 || stream.status == 429 {
            return Err(EngineError::RateLimited);
        }
        if !(200..300).contains(&stream.status) {
            return Err(lookup_err());
        }

        let mut body = String::new();
        stream
            .body
            .read_to_string(&mut body)
            .map_err(|_| lookup_err())?;
        let parsed: Value = serde_json::from_str(&body).map_err(|_| lookup_err())?;

        let llama = repo == LLAMA_REPO;
        if let Some(releases) = parsed.as_array() {
            for release in releases {
                let Some(obj) = release.as_object() else {
                    continue;
                };
                let Some(tag) = obj.get("tag_name").and_then(Value::as_str) else {
                    continue;
                };
                let is_draft = obj.get("draft").and_then(Value::as_bool).unwrap_or(false);
                let is_prerelease = obj
                    .get("prerelease")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !is_safe_name(tag)
                    || is_draft
                    || (is_prerelease && !(llama && is_llama_prerelease_tag(tag)))
                {
                    continue;
                }

                let mut rows: BTreeMap<&str, &Map<String, Value>> = BTreeMap::new();
                if let Some(listed) = obj.get("assets").and_then(Value::as_array) {
                    for row in listed {
                        if let Some(map) = row.as_object() {
                            if let Some(name) = map.get("name").and_then(Value::as_str) {
                                rows.insert(name, map);
                            }
                        }
                    }
                }

                let names: Vec<&str> = rows.keys().copied().collect();
                let picked = pick(repo, tag, backend, system, &names);
                if picked.is_empty() {
                    continue;
                }

                for item in picked {
                    let row = rows[item.as_str()];
                    let digest = row.get("digest").and_then(Value::as_str);
                    let size = row.get("size").and_then(Value::as_u64);
                    let valid = is_safe_name(&item)
                        && digest.is_some_and(is_sha256_digest)
                        && size.is_some();
                    if !valid {
                        return Err(EngineError::Integrity(format!(
                            "GitHub did not publish a digest for {item}, so the update was not installed."
                        )));
                    }
                    let target = format!("{}{tag}", if llama { "llama-" } else { "strata-" });
                    assets.push(Asset::new(
                        repo,
                        tag,
                        item,
                        target,
                        &digest.unwrap()[7..],
                        size.unwrap(),
                    ));
                }
                tags.insert(repo.to_string(), tag.to_string());
                break;
            }
        }

        if !tags.contains_key(repo) {
            return Err(EngineError::NoCompatibleRelease {
                repo: repo.to_string(),
            });
        }
    }

    Ok((assets, tags))
}

/// Merge and atomically persist updated engine paths, tags, backend, and Strata source info
/// into `<data_dir>/updates.json`.
pub fn record_update(
    data_dir: &Path,
    assets: &[Asset],
    tags: &BTreeMap<String, String>,
    destination: &Path,
    backend: Backend,
    checkout: Option<&Path>,
    rev: &str,
) -> Result<(), EngineError> {
    let path = data_dir.join("updates.json");
    let mut meta: Map<String, Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let mut engines_map = meta
        .get("engines")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for asset in assets {
        engines_map.insert(
            asset.repo.clone(),
            Value::String(destination.join(&asset.target).to_string_lossy().into_owned()),
        );
    }
    meta.insert("engines".to_string(), Value::Object(engines_map));

    let mut tags_map = meta
        .get("tags")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (repo, tag) in tags {
        tags_map.insert(repo.clone(), Value::String(tag.clone()));
    }
    meta.insert("tags".to_string(), Value::Object(tags_map));

    meta.insert(
        "backend".to_string(),
        Value::String(backend.as_str().to_string()),
    );
    if let Some(src) = checkout {
        meta.insert(
            "source".to_string(),
            Value::String(src.to_string_lossy().into_owned()),
        );
        meta.insert("revision".to_string(), Value::String(rev.to_string()));
    }

    let serialized = serde_json::to_string_pretty(&Value::Object(meta)).map_err(|e| {
        EngineError::Filesystem(format!("Could not serialize updates.json: {e}"))
    })?;
    let tmp = data_dir.join("updates.json.tmp");
    fs::write(&tmp, serialized).map_err(|_| {
        EngineError::Filesystem(format!("Could not write {}.", path.display()))
    })?;
    fs::rename(&tmp, &path).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        EngineError::Filesystem(format!("Could not save {}.", path.display()))
    })?;
    Ok(())
}
