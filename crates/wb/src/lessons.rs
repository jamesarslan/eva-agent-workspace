//! Lesson & Friction Ledger — persists verified repair/guard lessons per repo in JSONL.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::registry_db::now_utc_iso;
use crate::security::{redact_secrets, scan_text};
use crate::vault::home_dir;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonRecord {
    pub id: String,
    pub timestamp: String,
    pub repo_key: String,
    pub run_id: String,
    pub category: String, // "repair" | "gate_failure" | "guard_block" | "manual"
    pub summary: String,
    pub lesson: String,
}

pub fn lessons_path() -> PathBuf {
    home_dir().join(".workbench-cli").join("lessons.jsonl")
}

pub fn repo_key(repo: &Path) -> String {
    let resolved = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let mut s = resolved.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

fn sanitize_field(raw: &str, max_chars: usize) -> String {
    let redacted = redact_secrets(raw);
    let compact = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = compact.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn record_lesson(
    repo: &Path,
    run_id: &str,
    category: &str,
    summary: &str,
    lesson: &str,
) -> Result<Option<LessonRecord>, String> {
    record_lesson_at(&lessons_path(), &repo_key(repo), run_id, category, summary, lesson)
}

pub fn record_lesson_at(
    path: &Path,
    repo_key_str: &str,
    run_id: &str,
    category: &str,
    summary: &str,
    lesson: &str,
) -> Result<Option<LessonRecord>, String> {
    let cat = match category {
        "repair" | "gate_failure" | "guard_block" | "manual" => category.to_string(),
        _ => "manual".to_string(),
    };
    let clean_summary = sanitize_field(summary, 240);
    let clean_lesson = sanitize_field(lesson, 600);
    if clean_summary.is_empty() || clean_lesson.is_empty() {
        return Ok(None);
    }

    let record = LessonRecord {
        id: format!("les-{}", &Uuid::new_v4().simple().to_string()[..10]),
        timestamp: now_utc_iso(),
        repo_key: redact_secrets(repo_key_str),
        run_id: redact_secrets(run_id),
        category: cat,
        summary: clean_summary,
        lesson: clean_lesson,
    };

    let line = serde_json::to_string(&record).map_err(|e| format!("Failed serializing lesson: {e}"))?;
    if !scan_text("lessons.jsonl", &line).is_empty() {
        return Ok(None);
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating lessons dir: {e}"))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("Failed opening lessons ledger: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("Failed writing lesson: {e}"))?;
    Ok(Some(record))
}

pub fn list_lessons(repo_filter: Option<&Path>) -> Result<Vec<LessonRecord>, String> {
    let filter_key = repo_filter.map(repo_key);
    list_lessons_at(&lessons_path(), filter_key.as_deref())
}

pub fn list_lessons_at(path: &Path, repo_filter: Option<&str>) -> Result<Vec<LessonRecord>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("Failed reading lessons ledger: {e}"))?;
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<LessonRecord>(trimmed) {
            if let Some(key) = repo_filter {
                if rec.repo_key != key {
                    continue;
                }
            }
            out.push(rec);
        }
    }
    Ok(out)
}

pub fn recent_for_repo(repo: &Path, limit: usize) -> Vec<LessonRecord> {
    recent_for_repo_at(&lessons_path(), &repo_key(repo), limit)
}

pub fn recent_for_repo_at(path: &Path, repo_key_str: &str, limit: usize) -> Vec<LessonRecord> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(mut all) = list_lessons_at(path, Some(repo_key_str)) else {
        return Vec::new();
    };
    if all.len() > limit {
        all = all.split_off(all.len() - limit);
    }
    all.reverse();
    all
}

pub fn format_lessons_prompt(lessons: &[LessonRecord]) -> String {
    if lessons.is_empty() {
        return String::new();
    }
    let mut out = String::from("--- REPO LESSONS (from prior runs; apply where relevant) ---\n");
    for (idx, l) in lessons.iter().enumerate() {
        out.push_str(&format!(
            "{}. [{}] {} — {}\n",
            idx + 1,
            l.category,
            l.summary,
            l.lesson
        ));
    }
    out
}

pub fn clear_lessons(repo_filter: Option<&Path>) -> Result<usize, String> {
    let filter_key = repo_filter.map(repo_key);
    clear_lessons_at(&lessons_path(), filter_key.as_deref())
}

pub fn clear_lessons_at(path: &Path, repo_filter: Option<&str>) -> Result<usize, String> {
    if !path.exists() {
        return Ok(0);
    }
    let all = list_lessons_at(path, None)?;
    match repo_filter {
        None => {
            let count = all.len();
            let _ = fs::remove_file(path);
            Ok(count)
        }
        Some(target_key) => {
            let mut kept = Vec::new();
            let mut removed = 0usize;
            for rec in all {
                if rec.repo_key == target_key {
                    removed += 1;
                } else {
                    kept.push(rec);
                }
            }
            if kept.is_empty() {
                let _ = fs::remove_file(path);
            } else {
                let mut buf = String::new();
                for rec in &kept {
                    if let Ok(line) = serde_json::to_string(rec) {
                        buf.push_str(&line);
                        buf.push('\n');
                    }
                }
                fs::write(path, buf).map_err(|e| format!("Failed updating lessons ledger: {e}"))?;
            }
            Ok(removed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ledger_path() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("wb-lessons-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let ledger = dir.join("lessons.jsonl");
        (dir, ledger)
    }

    #[test]
    fn records_redacts_secrets_and_filters_by_repo() {
        let (dir, ledger) = temp_ledger_path();
        let secret = format!("{}{}", "sk-or-v1-", "x".repeat(24));
        let rec = record_lesson_at(
            &ledger,
            "/tmp/demo-repo-a",
            "run-001",
            "repair",
            &format!("Fixed test failure leaking {secret}"),
            &format!("Use mock key instead of {secret} and run cargo test"),
        )
        .unwrap()
        .expect("lesson should be written after redaction");

        assert_eq!(rec.category, "repair");
        assert!(!rec.summary.contains("sk-or-v1-"));
        assert!(!rec.lesson.contains("sk-or-v1-"));
        assert!(rec.summary.contains("[REDACTED]"));

        record_lesson_at(
            &ledger,
            "/tmp/demo-repo-b",
            "run-002",
            "guard_block",
            "Blocked modifying gates/",
            "Never edit files under gates/ during a run",
        )
        .unwrap();

        let a_lessons = list_lessons_at(&ledger, Some("/tmp/demo-repo-a")).unwrap();
        assert_eq!(a_lessons.len(), 1);
        assert_eq!(a_lessons[0].run_id, "run-001");

        let all = list_lessons_at(&ledger, None).unwrap();
        assert_eq!(all.len(), 2);

        let raw_file = fs::read_to_string(&ledger).unwrap();
        assert!(scan_text("lessons.jsonl", &raw_file).is_empty());

        let removed = clear_lessons_at(&ledger, Some("/tmp/demo-repo-a")).unwrap();
        assert_eq!(removed, 1);
        let remaining = list_lessons_at(&ledger, None).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].repo_key, "/tmp/demo-repo-b");

        let removed_all = clear_lessons_at(&ledger, None).unwrap();
        assert_eq!(removed_all, 1);
        assert!(!ledger.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_for_repo_caps_at_limit_and_orders_newest_first() {
        let (dir, ledger) = temp_ledger_path();
        for i in 1..=7 {
            record_lesson_at(
                &ledger,
                "/tmp/demo-repo",
                &format!("run-{i}"),
                "repair",
                &format!("Summary {i}"),
                &format!("Lesson {i}"),
            )
            .unwrap();
        }
        let recent = recent_for_repo_at(&ledger, "/tmp/demo-repo", 5);
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0].run_id, "run-7");
        assert_eq!(recent[4].run_id, "run-3");

        let formatted = format_lessons_prompt(&recent);
        assert!(formatted.contains("REPO LESSONS"));
        assert!(formatted.contains("Summary 7"));
        assert!(!formatted.contains("Summary 1"));

        let _ = fs::remove_dir_all(&dir);
    }
}
