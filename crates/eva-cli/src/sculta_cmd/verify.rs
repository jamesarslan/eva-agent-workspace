//! JSON parsing, artifact verification, dimension checks, and bounded text clipping for Sculta v0.5.1.

use super::fs_guard::check_regular_single_link;
use super::runner::RunOutput;
use serde::Serialize;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) const MAX_SHOWN_ITEMS: usize = 8;
pub(crate) const MAX_ITEM_CHARS: usize = 160;
pub(crate) const MAX_ERROR_CHARS: usize = 600;
pub(crate) const MAX_SPEC_CHARS: usize = 12 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const DIM_ABS_TOL: f64 = 1e-3;
const DIM_REL_TOL: f64 = 1e-3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LintSummary {
    pub(crate) clean: bool,
    pub(crate) finding_count: usize,
    pub(crate) warning_count: usize,
    pub(crate) boolean_approximate: bool,
    pub(crate) findings: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EvalSummary {
    pub(crate) part_count: usize,
    pub(crate) all_watertight: Option<bool>,
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InspectSummary {
    pub(crate) tris: u64,
    pub(crate) watertight: Option<bool>,
    pub(crate) size: [f64; 3],
    pub(crate) part_count: Option<usize>,
    pub(crate) unit: String,
}

/// Strip terminal escape/control sequences, collapse whitespace to single spaces, and clip.
pub(crate) fn sanitize_single_line(text: &str, max_chars: usize) -> String {
    let cleaned = eva_tui::clean(text);
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    clip_chars(&collapsed, max_chars)
}

/// Clean terminal escape/control sequences for multiline text (`sculta spec`) and clip safely.
pub(crate) fn clip_multiline(text: &str, max_chars: usize) -> (String, bool) {
    let cleaned = eva_tui::clean(text).replace("\r\n", "\n");
    let trimmed = cleaned.trim_end();
    if trimmed.chars().count() <= max_chars {
        return (trimmed.to_string(), false);
    }
    let mut clipped: String = trimmed.chars().take(max_chars).collect();
    if let Some(pos) = clipped.rfind('\n') {
        if pos >= max_chars / 2 {
            clipped.truncate(pos);
        }
    }
    (clipped.trim_end().to_string(), true)
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}

/// Extract a bounded, actionable, terminal-safe error message from a failed Sculta process.
pub(crate) fn extract_error_detail(output: &RunOutput) -> String {
    if output.timed_out {
        return "command timed out".into();
    }
    let stderr = sanitize_single_line(&String::from_utf8_lossy(&output.stderr), MAX_ERROR_CHARS);
    if !stderr.is_empty() {
        return if output.stderr_truncated && !stderr.ends_with("...") {
            format!("{stderr}...")
        } else {
            stderr
        };
    }
    if let Ok(val) = serde_json::from_slice::<Value>(&output.stdout) {
        for key in ["error", "message", "detail", "reason"] {
            if let Some(msg) = val.get(key).and_then(Value::as_str) {
                let s = sanitize_single_line(msg, MAX_ERROR_CHARS);
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    let stdout = sanitize_single_line(&String::from_utf8_lossy(&output.stdout), 240);
    if !stdout.is_empty() {
        return stdout;
    }
    match output.exit_code {
        Some(code) => format!("exited with status {code}"),
        None => "terminated by signal".into(),
    }
}

/// Parse `sculta lint --no-fs --scene --json scene.sculta`.
///
/// Syntax/fatal errors fail the build; non-clean visual issues produce a bounded advice summary
/// that never declares the scene clean.
pub(crate) fn parse_lint(output: &RunOutput) -> Result<LintSummary, String> {
    if output.timed_out {
        return Err("Sculta lint timed out.".into());
    }
    if output.stdout_truncated {
        return Err("Sculta lint output exceeded the safety limit.".into());
    }

    let val: Value = match serde_json::from_slice(&output.stdout) {
        Ok(val) => val,
        Err(_) if output.exit_code != Some(0) => {
            return Err(format!("Sculta lint failed: {}", extract_error_detail(output)));
        }
        Err(_) => return Err("Sculta lint returned invalid JSON.".into()),
    };

    if val.get("ok").and_then(Value::as_bool) == Some(false)
        || val
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    {
        return Err(format!("Sculta lint failed: {}", extract_error_detail(output)));
    }

    let Some(raw_clean) = val.get("clean").and_then(Value::as_bool) else {
        return if output.exit_code != Some(0) {
            Err(format!("Sculta lint failed: {}", extract_error_detail(output)))
        } else {
            Err("Sculta lint JSON is missing the 'clean' field.".into())
        };
    };

    let raw_findings = val
        .get("findings")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let raw_warnings = val
        .get("warnings")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let boolean_approximate = val
        .get("boolean_approximate")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let findings = raw_findings
        .iter()
        .take(MAX_SHOWN_ITEMS)
        .map(summarize_advice_item)
        .collect::<Vec<_>>();
    let warnings = raw_warnings
        .iter()
        .take(MAX_SHOWN_ITEMS)
        .map(summarize_advice_item)
        .collect::<Vec<_>>();

    // Never declare clean if Sculta reported non-clean, any findings/warnings, or approximate booleans.
    let clean =
        raw_clean && raw_findings.is_empty() && raw_warnings.is_empty() && !boolean_approximate;

    Ok(LintSummary {
        clean,
        finding_count: raw_findings.len(),
        warning_count: raw_warnings.len(),
        boolean_approximate,
        findings,
        warnings,
    })
}

/// Parse `sculta eval --no-fs --scene --json ... scene.sculta`.
pub(crate) fn parse_eval(output: &RunOutput) -> Result<EvalSummary, String> {
    if output.timed_out {
        return Err("Sculta build timed out.".into());
    }
    if output.stdout_truncated {
        return Err("Sculta build output exceeded the safety limit.".into());
    }

    let val: Value = match serde_json::from_slice(&output.stdout) {
        Ok(val) => val,
        Err(_) if output.exit_code != Some(0) => {
            return Err(format!("Sculta build failed: {}", extract_error_detail(output)));
        }
        Err(_) => return Err("Sculta build returned invalid JSON.".into()),
    };

    if output.exit_code != Some(0) || val.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("Sculta build failed: {}", extract_error_detail(output)));
    }

    let (part_count, all_watertight) = match val.get("parts") {
        Some(Value::Object(map)) => {
            let mut saw_watertight = false;
            let mut all_wt = true;
            for part in map.values() {
                if let Some(wt) = part.get("watertight").and_then(Value::as_bool) {
                    saw_watertight = true;
                    if !wt {
                        all_wt = false;
                    }
                }
            }
            (map.len(), saw_watertight.then_some(all_wt))
        }
        Some(Value::Array(arr)) => {
            let mut saw_watertight = false;
            let mut all_wt = true;
            for part in arr {
                if let Some(wt) = part.get("watertight").and_then(Value::as_bool) {
                    saw_watertight = true;
                    if !wt {
                        all_wt = false;
                    }
                }
            }
            (arr.len(), saw_watertight.then_some(all_wt))
        }
        _ => (0, None),
    };

    let warnings = val
        .get("warnings")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(MAX_SHOWN_ITEMS)
                .map(summarize_advice_item)
                .collect()
        })
        .unwrap_or_default();

    Ok(EvalSummary {
        part_count,
        all_watertight,
        warnings,
    })
}

/// Parse `sculta inspect --json scene.{glb,obj}`.
pub(crate) fn parse_inspect(kind: &str, output: &RunOutput) -> Result<InspectSummary, String> {
    if output.timed_out {
        return Err(format!("Sculta {kind} inspection timed out."));
    }
    if output.stdout_truncated {
        return Err(format!(
            "Sculta {kind} inspection output exceeded the safety limit."
        ));
    }

    let val: Value = match serde_json::from_slice(&output.stdout) {
        Ok(val) => val,
        Err(_) if output.exit_code != Some(0) => {
            return Err(format!(
                "Sculta {kind} inspection failed: {}",
                extract_error_detail(output)
            ));
        }
        Err(_) => return Err(format!("Sculta {kind} inspection returned invalid JSON.")),
    };

    if output.exit_code != Some(0) || val.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "Sculta {kind} inspection failed: {}",
            extract_error_detail(output)
        ));
    }

    let inv = val
        .get("invariants")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("Sculta {kind} inspection is missing 'invariants'."))?;

    let tris = inv
        .get("tris")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("Sculta {kind} inspection is missing triangle count."))?;
    if tris == 0 {
        return Err(format!("Generated {kind} has zero triangles."));
    }

    let size_arr = inv
        .get("size")
        .and_then(Value::as_array)
        .filter(|arr| arr.len() == 3)
        .ok_or_else(|| format!("Sculta {kind} inspection is missing 3D dimensions."))?;
    let mut size = [0.0f64; 3];
    for (idx, item) in size_arr.iter().enumerate() {
        let Some(v) = item.as_f64() else {
            return Err(format!("Sculta {kind} inspection returned a non-numeric dimension."));
        };
        if !v.is_finite() || v < 0.0 {
            return Err(format!("Sculta {kind} inspection returned an invalid dimension."));
        }
        size[idx] = v;
    }
    if size[0] <= 0.0 && size[1] <= 0.0 && size[2] <= 0.0 {
        return Err(format!("Generated {kind} has zero size on every axis."));
    }

    let watertight = inv.get("watertight").and_then(Value::as_bool);
    let part_count = match val.get("parts") {
        Some(Value::Array(arr)) => Some(arr.len()),
        Some(Value::Object(map)) => Some(map.len()),
        _ => None,
    };
    let unit = val
        .get("unit")
        .and_then(Value::as_str)
        .map(|u| sanitize_single_line(u, 16))
        .unwrap_or_default();

    Ok(InspectSummary {
        tris,
        watertight,
        size,
        part_count,
        unit,
    })
}

/// Compare GLB and OBJ bounding-box dimensions on all three axes within tolerance.
pub(crate) fn compare_dimensions(glb: [f64; 3], obj: [f64; 3]) -> Result<(), String> {
    for (axis, (g, o)) in ["X", "Y", "Z"].into_iter().zip(glb.into_iter().zip(obj)) {
        let tol = DIM_ABS_TOL.max(DIM_REL_TOL * g.abs().max(o.abs()));
        if (g - o).abs() > tol {
            return Err(format!(
                "Reopened GLB and OBJ dimensions disagree on {axis} ({g:.4} vs {o:.4})."
            ));
        }
    }
    Ok(())
}

/// Validate a staged glTF 2.0 binary (`.glb`) container header and chunk framing.
pub(crate) fn validate_glb(path: &Path) -> Result<u64, String> {
    let len = check_staged_file(path, "GLB")?;
    if len < 20 {
        return Err("Generated GLB file is too short to be valid.".into());
    }
    let mut file = File::open(path).map_err(|e| format!("Could not read generated GLB: {e}"))?;
    let mut head = [0u8; 20];
    file.read_exact(&mut head)
        .map_err(|e| format!("Could not read generated GLB header: {e}"))?;

    if &head[0..4] != b"glTF" {
        return Err("Generated GLB file is missing the glTF magic header.".into());
    }
    let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    if version != 2 {
        return Err(format!("Generated GLB has unsupported version {version}."));
    }
    let declared_len = u64::from(u32::from_le_bytes([head[8], head[9], head[10], head[11]]));
    if declared_len != len {
        return Err("Generated GLB file length does not match its header.".into());
    }
    let json_chunk_len = u64::from(u32::from_le_bytes([head[12], head[13], head[14], head[15]]));
    if &head[16..20] != b"JSON" || json_chunk_len == 0 || 20u64.saturating_add(json_chunk_len) > len {
        return Err("Generated GLB file has an invalid JSON chunk.".into());
    }
    Ok(len)
}

/// Validate a staged Wavefront `.obj` file (valid UTF-8 text with at least one vertex and face).
pub(crate) fn validate_obj(path: &Path) -> Result<u64, String> {
    let len = check_staged_file(path, "OBJ")?;
    let file = File::open(path).map_err(|e| format!("Could not read generated OBJ: {e}"))?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut has_vertex = false;
    let mut has_face = false;
    loop {
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("Could not read generated OBJ: {e}"))?;
        if read == 0 {
            break;
        }
        if line.contains(&0) {
            return Err("Generated OBJ contains binary NUL bytes.".into());
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| "Generated OBJ is not valid UTF-8 text.".to_string())?;
        let trimmed = text.trim_start();
        if trimmed.starts_with("v ") || trimmed.starts_with("v\t") {
            has_vertex = true;
        } else if trimmed.starts_with("f ") || trimmed.starts_with("f\t") {
            has_face = true;
        }
    }
    if !has_vertex || !has_face {
        return Err("Generated OBJ is missing vertex or face geometry.".into());
    }
    Ok(len)
}

/// Validate a staged `.png` preview (signature, IHDR dimensions > 0, and IEND trailer).
pub(crate) fn validate_png(path: &Path) -> Result<(u32, u32, u64), String> {
    let len = check_staged_file(path, "PNG")?;
    if len < 33 {
        return Err("Generated PNG preview is too short to be valid.".into());
    }
    let mut file = File::open(path).map_err(|e| format!("Could not read generated PNG: {e}"))?;
    let mut head = [0u8; 24];
    file.read_exact(&mut head)
        .map_err(|e| format!("Could not read generated PNG header: {e}"))?;

    if &head[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("Generated PNG preview has an invalid PNG signature.".into());
    }
    let ihdr_len = u32::from_be_bytes([head[8], head[9], head[10], head[11]]);
    if ihdr_len != 13 || &head[12..16] != b"IHDR" {
        return Err("Generated PNG preview is missing a valid IHDR chunk.".into());
    }
    let width = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
    let height = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
    if width == 0 || height == 0 {
        return Err("Generated PNG preview has zero image dimensions.".into());
    }

    let tail_window = len.min(64 * 1024);
    file.seek(SeekFrom::Start(len - tail_window))
        .map_err(|e| format!("Could not verify PNG trailer: {e}"))?;
    let mut tail = Vec::with_capacity(tail_window as usize);
    file.read_to_end(&mut tail)
        .map_err(|e| format!("Could not read PNG trailer: {e}"))?;
    if !tail.windows(4).any(|w| w == b"IEND") {
        return Err("Generated PNG preview is truncated (missing IEND chunk).".into());
    }
    Ok((width, height, len))
}

fn check_staged_file(path: &Path, label: &str) -> Result<u64, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| format!("Sculta did not produce a {label} file."))?;
    if let Err(why) = check_regular_single_link(&meta) {
        return Err(format!("Generated {label} file was rejected: {why}."));
    }
    let len = meta.len();
    if len == 0 {
        return Err(format!("Generated {label} file is empty."));
    }
    if len > MAX_ARTIFACT_BYTES {
        return Err(format!("Generated {label} file exceeds the safety size limit."));
    }
    Ok(len)
}

fn summarize_advice_item(val: &Value) -> String {
    match val {
        Value::String(s) => sanitize_single_line(s, MAX_ITEM_CHARS),
        Value::Object(map) => {
            let mut bits = Vec::new();
            for key in ["severity", "code", "kind"] {
                if let Some(s) = map.get(key).and_then(Value::as_str) {
                    let clean = sanitize_single_line(s, 32);
                    if !clean.is_empty() && !bits.contains(&clean) {
                        bits.push(clean);
                    }
                }
            }
            if let Some(part) = map.get("part").and_then(Value::as_str) {
                let clean = sanitize_single_line(part, 40);
                if !clean.is_empty() {
                    bits.push(clean);
                }
            } else if let Some(parts) = map.get("parts").and_then(Value::as_array) {
                let names: Vec<String> = parts
                    .iter()
                    .take(3)
                    .filter_map(Value::as_str)
                    .map(|p| sanitize_single_line(p, 24))
                    .filter(|p| !p.is_empty())
                    .collect();
                if !names.is_empty() {
                    bits.push(names.join(", "));
                }
            }
            let message = ["message", "detail", "reason", "description", "summary"]
                .into_iter()
                .find_map(|key| map.get(key).and_then(Value::as_str))
                .map(|s| sanitize_single_line(s, MAX_ITEM_CHARS))
                .filter(|s| !s.is_empty());
            match (bits.is_empty(), message) {
                (false, Some(msg)) => sanitize_single_line(&format!("{}: {msg}", bits.join(" ")), MAX_ITEM_CHARS),
                (true, Some(msg)) => msg,
                (false, None) => sanitize_single_line(&bits.join(" "), MAX_ITEM_CHARS),
                (true, None) => sanitize_single_line(&val.to_string(), MAX_ITEM_CHARS),
            }
        }
        other => sanitize_single_line(&other.to_string(), MAX_ITEM_CHARS),
    }
}
