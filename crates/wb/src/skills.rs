//! Curated coding-run skills bundled directly in `wb` (offline, zero external network).

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CuratedSkill {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub guidance: &'static str,
}

pub const CURATED_SKILLS: &[CuratedSkill] = &[
    CuratedSkill {
        id: "bug-fix",
        title: "Bug Fix",
        summary: "Reproduce first with a failing test, fix the minimal root cause, and prove the regression test passes.",
        guidance: "1. Reproduce the failure first with a focused, deterministic test before editing production code.\n\
2. Isolate and fix the minimal root cause rather than adding broad workarounds or suppressing errors.\n\
3. Re-run the regression test and existing related tests to prove the bug is fixed without side effects.",
    },
    CuratedSkill {
        id: "add-tests",
        title: "Add Tests",
        summary: "Add deterministic unit and integration tests covering edge cases and failure paths without weakening assertions.",
        guidance: "1. Target real consumer-visible behavior, boundary conditions, and error paths.\n\
2. Keep every test deterministic, isolated to temporary folders, and safe for parallel execution.\n\
3. Never weaken, skip, or delete existing assertions to make a test suite pass.",
    },
    CuratedSkill {
        id: "security-audit",
        title: "Security Audit",
        summary: "Check auth boundaries, input validation, path traversal, secret handling, and dependency hygiene.",
        guidance: "1. Verify authentication, authorization, and trust boundaries on every entry point.\n\
2. Check untrusted inputs for path traversal, command injection, and unsafe deserialization.\n\
3. Confirm secrets are never written to logs, argv, or committed files, and review dependency hygiene.",
    },
    CuratedSkill {
        id: "refactor-safe",
        title: "Refactor Safe",
        summary: "Preserve public contracts and behavior with characterization tests before and after refactoring.",
        guidance: "1. Confirm existing public APIs, CLI flags, and output formats are covered by characterization tests first.\n\
2. Apply small, behavior-preserving structural changes without mixing unrelated feature work.\n\
3. Re-run characterization and caller tests after each structural step to prove zero behavior drift.",
    },
    CuratedSkill {
        id: "docs-sync",
        title: "Docs Sync",
        summary: "Align README, docs, and CLI help text with real implemented behavior and commands.",
        guidance: "1. Compare documented commands, flags, defaults, and examples against the actual implementation.\n\
2. Update stale or inaccurate descriptions using plain words and neutral examples.\n\
3. Remove references to deleted flags or unimplemented behavior so docs match reality.",
    },
];

pub fn list_skills() -> &'static [CuratedSkill] {
    CURATED_SKILLS
}

pub fn find_skill(name: &str) -> Option<&'static CuratedSkill> {
    let needle = name.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    CURATED_SKILLS.iter().find(|s| s.id == needle)
}

pub fn resolve_skills(names: &[String]) -> Result<Vec<&'static CuratedSkill>, String> {
    let mut out: Vec<&'static CuratedSkill> = Vec::new();
    for raw in names {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(skill) = find_skill(trimmed) else {
            let valid: Vec<&str> = CURATED_SKILLS.iter().map(|s| s.id).collect();
            return Err(format!(
                "unknown skill `{trimmed}`; available skills: {}",
                valid.join(", ")
            ));
        };
        if !out.iter().any(|existing| existing.id == skill.id) {
            out.push(skill);
        }
    }
    Ok(out)
}

pub fn format_skills_prompt(skills: &[&CuratedSkill]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Curated Run Skills\nFollow the selected skill guidance below:\n");
    for s in skills {
        out.push_str(&format!("\n### Skill: {} ({})\n{}\n", s.id, s.title, s.guidance));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_all_five_curated_skills() {
        let ids: Vec<&str> = list_skills().iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            vec!["bug-fix", "add-tests", "security-audit", "refactor-safe", "docs-sync"]
        );
    }

    #[test]
    fn resolves_deduplicates_and_rejects_unknown_skill() {
        let resolved = resolve_skills(&[
            "bug-fix".into(),
            "BUG-FIX".into(),
            "security-audit".into(),
        ])
        .unwrap();
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].id, "bug-fix");
        assert_eq!(resolved[1].id, "security-audit");

        let prompt = format_skills_prompt(&resolved);
        assert!(prompt.contains("## Curated Run Skills"));
        assert!(prompt.contains("Skill: bug-fix"));
        assert!(prompt.contains("Skill: security-audit"));

        let err = resolve_skills(&["does-not-exist".into()]).unwrap_err();
        assert!(err.contains("unknown skill `does-not-exist`"));
        assert!(err.contains("bug-fix"));
    }
}
